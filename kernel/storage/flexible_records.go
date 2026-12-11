package storage

import (
	"context"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxFlexibleValuesBytes = 12 * 1024
const maxFlexibleDocumentBytes = 2 * maxFlexibleValuesBytes

type flexibleRecordDocument struct {
	Values  map[string]any `json:"values"`
	Patch   []string       `json:"patch,omitempty"`
	Replace bool           `json:"replace,omitempty"`
}

type flexibleRecoveryReceipt struct {
	Path      string `json:"path"`
	ObjectID  string `json:"objectId"`
	Hash      string `json:"hash"`
	Size      int64  `json:"size"`
	Created   int64  `json:"created"`
	Operation string `json:"operation"`
}

// A Hub snapshot can replace the current version. Retain just enough information
// to read the original receipt from the same immutable object as the recovery copy.
func (s *Session) flexibleRecordPrefix() string { return "records/" + s.owner + "/" }

func flexibleTypeKey(key string) bool { return contract.CollectionTypeKey(key) }

func (s *Session) flexibleTypePrefix(key string) string {
	return s.flexibleRecordPrefix() + "t-" + key + "/"
}

// The managed-file journal supplies CAS, original-request recovery and the existing
// Shared wire format. Only the host can bind the reserved platform namespace.
func (s *Session) flexibleRecordFiles() *Session {
	return &Session{root: s.root, owner: "platform", installation: s.installation, read: true, write: s.dataWrite, recordParent: s}
}

func flexibleRecordKey(key string) bool {
	return key != "" && len(key) <= 128 && utf8.ValidString(key) && !strings.ContainsRune(key, 0)
}

func flexibleRecordMetadata(key string) bool {
	switch key {
	case "entityId", "revision", "createdAt", "updatedAt", "deletedAt":
		return true
	}
	return false
}

func flexibleRecordValues(values map[string]any) error {
	if values == nil {
		return errors.New("invalid_argument")
	}
	for key := range values {
		if !flexibleRecordKey(key) || flexibleRecordMetadata(key) {
			return errors.New("invalid_argument")
		}
	}
	source, err := contract.CanonicalJSON(values)
	if err != nil {
		return errors.New("invalid_argument")
	}
	if len(source) > maxFlexibleValuesBytes {
		return ErrBodyTooLarge
	}
	return nil
}

func decodeFlexibleRecord(source []byte) (flexibleRecordDocument, error) {
	var doc flexibleRecordDocument
	if len(source) > maxFlexibleDocumentBytes || contract.Decode(source, &doc) != nil ||
		flexibleRecordValues(doc.Values) != nil || !slices.IsSorted(doc.Patch) {
		return doc, ErrIncompatible
	}
	for i, field := range doc.Patch {
		if _, ok := doc.Values[field]; !ok || i > 0 && doc.Patch[i-1] == field {
			return doc, ErrIncompatible
		}
	}
	return doc, nil
}

func (r *Root) flexibleRecordBytes(objectID, hash string, size int64) ([]byte, error) {
	if !contract.IsID(objectID) || !bareHashPattern.MatchString(hash) || size < 1 || size > maxFlexibleDocumentBytes {
		return nil, ErrIncompatible
	}
	source, err := r.read("files/"+objectRelativePath("platform", objectID), maxFlexibleDocumentBytes)
	if err != nil || int64(len(source)) != size || digest(source) != hash {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return source, nil
}

func flexibleRecordTime(ts int64) string { return time.Unix(ts, 0).UTC().Format(time.RFC3339) }

func flexibleRecordResult(values map[string]any, id string, revision, created, updated int64, deleted bool) map[string]any {
	result := maps.Clone(values)
	result["entityId"], result["revision"] = id, revision
	result["createdAt"], result["updatedAt"] = flexibleRecordTime(created), flexibleRecordTime(updated)
	result["deletedAt"] = nil
	if deleted {
		result["deletedAt"] = result["updatedAt"]
	}
	return result
}

func (s *Session) getFlexibleRecord(ctx context.Context, request RecordGetRequest) (map[string]any, error) {
	if !flexibleTypeKey(request.TypeKey) || !contract.IsID(request.EntityID) {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.DataReadAllowed() {
		return nil, ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	path := s.flexibleTypePrefix(request.TypeKey) + request.EntityID + ".json"
	record, err := s.flexibleRecordFiles().fileRecord(ctx, r.db["state"], "f.file_id=? AND f.logical_path=? AND v.revision=f.revision", request.EntityID, path)
	if errors.Is(err, ErrNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	c := record.control
	if c.ContentDeleted && !request.IncludeDeleted {
		return nil, nil
	}
	if err := r.requireConflictFile(ctx, r.db["state"], c.ModuleKey, c.FileID); err != nil {
		return nil, err
	}
	source, err := r.flexibleRecordBytes(c.ObjectID, c.ContentHash, c.Size)
	if err != nil {
		return nil, err
	}
	doc, err := decodeFlexibleRecord(source)
	if err != nil {
		return nil, err
	}
	var created int64
	if err := r.db["state"].QueryRowContext(ctx, "SELECT created_at FROM managed_files WHERE file_id=?", request.EntityID).Scan(&created); err != nil {
		return nil, err
	}
	if err := s.Current(); err != nil {
		return nil, err
	}
	return flexibleRecordResult(doc.Values, c.FileID, c.ExpectedRevision+1, created, record.created, c.ContentDeleted), nil
}

func validateFlexibleRecordWrite(operation string, request RecordWriteRequest) error {
	create, update := operation == "create", operation == "update"
	deleted, restore := operation == "delete", operation == "restore"
	if !flexibleTypeKey(request.TypeKey) || !contract.IsID(request.RequestID) || !contract.IsID(request.EntityID) ||
		request.ExpectedRevision < 0 || request.ExpectedRevision >= maxSafeInteger || create != (request.ExpectedRevision == 0) ||
		request.Replace && !update || (!create && !update && !deleted && !restore) {
		return errors.New("invalid_argument")
	}
	if create || update {
		if err := flexibleRecordValues(request.Values); err != nil {
			return err
		}
	} else if len(request.Values) != 0 {
		return errors.New("invalid_argument")
	}
	return nil
}

func (s *Session) flexibleRecordInput(ctx context.Context, operation string, request RecordWriteRequest) (PutRequest, *fileControl, error) {
	r := s.root
	files := s.flexibleRecordFiles()
	path := s.flexibleTypePrefix(request.TypeKey) + request.EntityID + ".json"
	create, deleted, restore := operation == "create", operation == "delete", operation == "restore"
	input := PutRequest{RequestID: request.RequestID, FileID: request.EntityID, ExpectedRevision: request.ExpectedRevision, RelativePath: &path, Extension: "json"}
	var reuse *fileControl
	doc := flexibleRecordDocument{Values: request.Values, Replace: request.Replace}
	if create {
		var collision bool
		err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM entity_ownerships WHERE entity_id=? AND NOT EXISTS (SELECT 1 FROM managed_files WHERE file_id=? AND module_key='platform' AND logical_path=?))", request.EntityID, request.EntityID, path).Scan(&collision)
		if err != nil {
			return PutRequest{}, nil, err
		}
		if collision {
			return PutRequest{}, nil, ErrConflict
		}
	} else {
		prior, err := files.fileRecord(ctx, r.db["state"], "f.file_id=? AND f.logical_path=? AND v.revision=?", request.EntityID, path, request.ExpectedRevision)
		if err != nil {
			return PutRequest{}, nil, err
		}
		c := prior.control
		if c.ContentDeleted != restore {
			return PutRequest{}, nil, ErrConflict
		}
		source, err := r.flexibleRecordBytes(c.ObjectID, c.ContentHash, c.Size)
		if err != nil {
			return PutRequest{}, nil, err
		}
		if deleted || restore {
			reuse, input.Content, input.MIME = &c, source, c.MIME
		} else {
			for key := range request.Values {
				doc.Patch = append(doc.Patch, key)
			}
			slices.Sort(doc.Patch)
			if !request.Replace {
				priorDoc, err := decodeFlexibleRecord(source)
				if err != nil {
					return PutRequest{}, nil, err
				}
				doc.Values = priorDoc.Values
				maps.Copy(doc.Values, request.Values)
			}
		}
	}
	if s.recordDeclaration != nil && !deleted {
		if schema := s.recordDeclaration.CollectionSchema(request.TypeKey); schema != nil {
			if restore {
				var err error
				doc, err = decodeFlexibleRecord(input.Content)
				if err != nil {
					return PutRequest{}, nil, err
				}
			}
			if !schema.Accepts(doc.Values) {
				return PutRequest{}, nil, errors.New("invalid_argument")
			}
		}
	}
	if reuse == nil {
		if err := flexibleRecordValues(doc.Values); err != nil {
			return PutRequest{}, nil, err
		}
		var err error
		input.Content, err = contract.MarshalJSON(doc)
		if err != nil {
			return PutRequest{}, nil, err
		}
		if len(input.Content) > maxFlexibleDocumentBytes {
			return PutRequest{}, nil, ErrBodyTooLarge
		}
	}
	return input, reuse, nil
}

func (s *Session) writeFlexibleRecord(ctx context.Context, operation string, request RecordWriteRequest) (any, bool, error) {
	if err := validateFlexibleRecordWrite(operation, request); err != nil {
		return nil, false, err
	}
	if contract.IsReadOnly(ctx) {
		return nil, false, ErrForbidden
	}
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return nil, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.DataWriteAllowed() {
		return nil, false, ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, false, err
	}
	if err := s.requireRecordIntentStore(ctx, request.RequestID, false); err != nil {
		return nil, false, err
	}
	files := s.flexibleRecordFiles()
	path := s.flexibleTypePrefix(request.TypeKey) + request.EntityID + ".json"
	var headRevision int64
	err := r.db["state"].QueryRowContext(ctx, "SELECT COALESCE((SELECT revision FROM managed_files WHERE file_id=? AND module_key='platform' AND logical_path=?),0)", request.EntityID, path).Scan(&headRevision)
	if err != nil {
		return nil, false, err
	}
	if headRevision != request.ExpectedRevision {
		// An original request can still be observed after later changes.
		admitted, err := files.protectedInput(ctx, request.RequestID)
		if err != nil && !errors.Is(err, ErrNotFound) {
			return nil, false, err
		}
		if admitted == nil {
			if _, err := files.fileRecord(ctx, r.db["state"], "v.request_id=?", request.RequestID); err != nil {
				if errors.Is(err, ErrNotFound) {
					return nil, false, ErrConflict
				}
				return nil, false, err
			}
		}
	}
	input, reuse, err := s.flexibleRecordInput(ctx, operation, request)
	if err != nil {
		return nil, false, err
	}
	result, changed, err := files.put(ctx, input, reuse, operation == "delete")
	if err != nil {
		return nil, changed, err
	}
	if result.Status != "committed" || result.Revision < 1 {
		return nil, false, ErrUnknown
	}
	return map[string]any{"entityId": request.EntityID, "revision": result.Revision}, changed, nil
}

func (s *Session) flexibleRecordOutcomeLocked(ctx context.Context, request string) (map[string]any, error) {
	if !contract.IsID(request) {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	if !s.DataWriteAllowed() {
		return nil, ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	batch, intent, err := s.readFlexibleBatch(ctx, request)
	if err != nil {
		return nil, err
	}
	if batch != nil {
		return s.flexibleBatchOutcome(ctx, batch, intent)
	}
	files := s.flexibleRecordFiles()
	var c fileControl
	var source []byte
	var created int64
	var operation, status string
	record, err := files.fileRecord(ctx, r.db["state"], "v.request_id=?", request)
	if errors.Is(err, ErrForbidden) {
		return nil, nil
	}
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	if record != nil {
		c, created = record.control, record.created
		source, err = r.flexibleRecordBytes(c.ObjectID, c.ContentHash, c.Size)
		if err != nil {
			return nil, err
		}
	} else {
		retained, err := files.protectedInput(ctx, request)
		if errors.Is(err, ErrNotFound) || retained == nil && err == nil {
			return nil, nil
		}
		if err != nil {
			return nil, err
		}
		c, source = retained.control, retained.body
		if err := r.db["runtime"].QueryRowContext(ctx, "SELECT created_at FROM plugin_file_write_intents WHERE request_id=? AND installation_id=?", request, s.installation).Scan(&created); err != nil {
			return nil, err
		}
	}
	kind, relative, ok := strings.Cut(strings.TrimPrefix(c.RelativePath, s.flexibleRecordPrefix()), "/")
	kind, validKind := strings.CutPrefix(kind, "t-")
	if !strings.HasPrefix(c.RelativePath, s.flexibleRecordPrefix()) || !ok || !validKind || !flexibleTypeKey(kind) || relative != c.FileID+".json" {
		return nil, ErrForbidden
	}
	values := map[string]any{}
	var replace bool
	if operation == "" {
		operation = "create"
		if c.ExpectedRevision > 0 {
			previous, err := files.fileRecord(ctx, r.db["state"], "f.file_id=? AND f.logical_path=? AND v.revision=?", c.FileID, c.RelativePath, c.ExpectedRevision)
			if err != nil {
				return nil, err
			}
			switch {
			case c.ContentDeleted:
				operation = "delete"
			case previous.control.ContentDeleted:
				operation = "restore"
			default:
				operation = "update"
			}
		}
	}
	if operation == "create" || operation == "update" {
		doc, err := decodeFlexibleRecord(source)
		if err != nil {
			return nil, err
		}
		if operation == "create" || doc.Replace {
			values = doc.Values
		} else {
			for _, key := range doc.Patch {
				values[key] = doc.Values[key]
			}
		}
		replace = doc.Replace
	}
	if status == "" {
		result, err := files.fileWriteOutcome(ctx, request)
		if err != nil {
			return nil, err
		}
		status, _ = result["status"].(string)
	}
	result := map[string]any{"requestId": request, "createdAt": flexibleRecordTime(created), "operation": operation,
		"typeKey": kind, "entityId": c.FileID, "expectedRevision": c.ExpectedRevision, "values": values,
		"outcome": "unknown", "result": nil, "error": nil}
	if replace {
		result["replace"] = true
	}
	switch status {
	case "committed":
		result["outcome"] = "confirmed"
		result["result"] = map[string]any{"entityId": c.FileID, "revision": c.ExpectedRevision + 1}
	case "superseded":
		result["outcome"], result["error"] = "rejected", "conflict"
	}
	encoded, err := contract.MarshalJSON(result)
	if err != nil || len(encoded) > maxRecordReplyBytes {
		return nil, ErrBodyTooLarge
	}
	return result, nil
}
