package storage

import (
	"bytes"
	"context"
	"errors"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// Batch inputs stay in the existing private file-intent store. Each record keeps
// its original managed-file representation and the batch has one signed receipt.
type flexibleBatchInput struct {
	Mutations []RecordMutation `json:"mutations"`
	Files     []*fileControl   `json:"files"`
	Created   int64            `json:"created"`
}

type flexibleBatchWrite struct {
	control fileControl
	body    []byte
	current *fileRecord
	reuse   bool
}

func (s *Session) flexibleBatchPath(request string) string {
	return s.flexibleRecordPrefix() + "batch/" + request + ".json"
}

func flexibleMutationRequest(request string, mutation RecordMutation) RecordWriteRequest {
	return RecordWriteRequest{RequestID: request, TypeKey: mutation.TypeKey, EntityID: mutation.EntityID,
		ExpectedRevision: mutation.ExpectedRevision, Values: mutation.Values, Replace: mutation.Replace}
}

func (s *Session) flexibleBatchIntent(request string, commands []RecordMutation, created int64) (*dataIntent, error) {
	if !contract.IsID(request) || len(commands) == 0 || len(commands) > 32 || created < 0 || created > maxSQLTime {
		return nil, errors.New("invalid_argument")
	}
	wire := struct {
		Mutations []RecordMutation `json:"mutations"`
	}{commands}
	body, err := contract.MarshalJSON(wire)
	if err != nil {
		return nil, errors.New("invalid_argument")
	}
	if len(body) > maxDataInputBytes {
		return nil, ErrBodyTooLarge
	}
	wire.Mutations = nil
	if err := contract.Decode(body, &wire); err != nil {
		return nil, errors.New("invalid_argument")
	}
	seen := map[string]bool{}
	for _, command := range wire.Mutations {
		id := strings.ToLower(command.EntityID)
		if seen[id] || command.Values == nil {
			return nil, errors.New("invalid_argument")
		}
		seen[id] = true
		if command.Operation == "check" {
			if !flexibleTypeKey(command.TypeKey) || !contract.IsID(command.EntityID) || command.ExpectedRevision < 1 ||
				command.ExpectedRevision > maxSafeInteger || len(command.Values) != 0 || command.Replace {
				return nil, errors.New("invalid_argument")
			}
			continue
		}
		if err := validateFlexibleRecordWrite(command.Operation, flexibleMutationRequest(request, command)); err != nil {
			return nil, err
		}
	}
	return &dataIntent{request: request, installation: s.installation, module: s.owner, body: body,
		created: created, commands: wire.Mutations, batch: true, outcome: "unknown"}, nil
}

func (s *Session) readFlexibleBatch(ctx context.Context, request string) (*flexibleBatchInput, *dataIntent, error) {
	stored, err := s.flexibleRecordFiles().protectedInput(ctx, request)
	if errors.Is(err, ErrNotFound) {
		return nil, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	if stored.control.RelativePath != s.flexibleBatchPath(request) {
		return nil, nil, nil
	}
	var batch flexibleBatchInput
	if err := contract.Decode(stored.body, &batch); err != nil || len(batch.Files) != len(batch.Mutations) {
		return nil, nil, ErrIncompatible
	}
	intent, err := s.flexibleBatchIntent(request, batch.Mutations, batch.Created)
	if err != nil {
		return nil, nil, errors.Join(ErrIncompatible, err)
	}
	seen := map[string]bool{request: true}
	for i, command := range intent.commands {
		control := batch.Files[i]
		if command.Operation == "check" {
			if control != nil {
				return nil, nil, ErrIncompatible
			}
			continue
		}
		path := s.flexibleTypePrefix(command.TypeKey) + command.EntityID + ".json"
		if control == nil || control.validate() != nil || control.ModuleKey != "platform" || control.Extension != "json" ||
			control.FileID != command.EntityID || control.RelativePath != path || control.ExpectedRevision != command.ExpectedRevision ||
			control.ExpectedState != nil || control.ContentDeleted != (command.Operation == "delete") || seen[control.RequestID] {
			return nil, nil, ErrIncompatible
		}
		seen[control.RequestID] = true
	}
	return &batch, intent, nil
}

func (s *Session) planFlexibleBatch(ctx context.Context, intent *dataIntent, batch *flexibleBatchInput, fresh bool) ([]flexibleBatchWrite, error) {
	r := s.root
	files := s.flexibleRecordFiles()
	writes := make([]flexibleBatchWrite, 0, len(intent.commands))
	for i, mutation := range intent.commands {
		path := s.flexibleTypePrefix(mutation.TypeKey) + mutation.EntityID + ".json"
		current, err := files.fileRecord(ctx, r.db["state"], "f.file_id=? AND f.logical_path=? AND v.revision=f.revision", mutation.EntityID, path)
		if err != nil && !errors.Is(err, ErrNotFound) {
			return nil, err
		}
		if err := r.requireConflictFile(ctx, r.db["state"], files.owner, mutation.EntityID); err != nil {
			return nil, err
		}
		revision := int64(0)
		if current != nil {
			revision = current.control.ExpectedRevision + 1
		}
		if revision != mutation.ExpectedRevision {
			return nil, ErrConflict
		}
		if mutation.Operation == "check" {
			continue
		}

		part := batch.Files[i]
		requestID := ""
		if fresh {
			requestID, err = contract.NewID()
			if err != nil {
				return nil, err
			}
		} else {
			requestID = part.RequestID
		}
		input, reuse, err := s.flexibleRecordInput(ctx, mutation.Operation, flexibleMutationRequest(requestID, mutation))
		if err != nil {
			return nil, err
		}
		deleted := mutation.Operation == "delete"
		if fresh {
			control, err := files.newFileControl(ctx, input, reuse, deleted)
			if err != nil {
				return nil, err
			}
			part = &control
			batch.Files[i] = part
		} else if !sameFileInput(*part, input, deleted) || reuse != nil && part.ObjectID != reuse.ObjectID {
			return nil, ErrIncompatible
		}

		location, err := r.presentedPath(ctx, part)
		if err != nil {
			return nil, err
		}
		var before *fileControl
		if current != nil {
			before = &current.control
		}
		visible, err := r.originalPresentationMatches(location, before)
		if err != nil {
			return nil, err
		}
		if !visible {
			return nil, ErrExternal
		}
		writes = append(writes, flexibleBatchWrite{*part, input.Content, current, reuse != nil})
	}
	return writes, nil
}

func (s *Session) protectFlexibleBatch(ctx context.Context, intent *dataIntent, batch *flexibleBatchInput, writes []flexibleBatchWrite) error {
	files := s.flexibleRecordFiles()
	body, err := contract.MarshalJSON(batch)
	if err != nil || len(body) > MaxFileBytes {
		return ErrBodyTooLarge
	}
	path := s.flexibleBatchPath(intent.request)
	marker, err := files.newFileControl(ctx, PutRequest{RequestID: intent.request, FileID: intent.request, RelativePath: &path, Extension: "json", Content: body}, nil, false)
	if err != nil {
		return err
	}
	claims := make([]fileStorageClaim, 0, len(writes)+1)
	claims = append(claims, fileStorageClaim{control: marker})
	for _, write := range writes {
		claims = append(claims, fileStorageClaim{write.control, write.reuse})
	}
	if err := files.requireFileStorageClaims(ctx, s.root.db["runtime"], claims); err != nil {
		return err
	}
	return files.protectFileInput(ctx, marker, body, false)
}

func (s *Session) commitFlexibleRecords(ctx context.Context, request RecordCommitRequest) (any, bool, error) {
	if contract.IsReadOnly(ctx) || !s.DataWriteAllowed() {
		return nil, false, ErrForbidden
	}
	intent, err := s.flexibleBatchIntent(request.RequestID, request.Mutations, time.Now().UTC().Unix())
	if err != nil {
		return nil, false, err
	}
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return nil, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.dataWriteGuard(ctx, r.db["runtime"]); err != nil {
		return nil, false, err
	}
	if err := s.requireRecordIntentStore(ctx, request.RequestID, false); err != nil {
		return nil, false, err
	}
	batch, original, err := s.readFlexibleBatch(ctx, request.RequestID)
	if err != nil {
		return nil, false, err
	}
	if original != nil {
		if !bytes.Equal(original.body, intent.body) {
			return nil, false, ErrConflict
		}
		intent = original
	}
	receipt, err := s.lookupRecordReceipt(ctx, r.db["state"], intent)
	if err != nil {
		return nil, false, err
	}
	if receipt != nil {
		value, err := s.finishFlexibleBatch(ctx, batch, intent, receipt)
		return value, false, err
	}

	fresh := batch == nil
	if fresh {
		batch = &flexibleBatchInput{intent.commands, make([]*fileControl, len(intent.commands)), intent.created}
	}
	writes, err := s.planFlexibleBatch(ctx, intent, batch, fresh)
	if err != nil {
		if !fresh && errors.Is(err, ErrConflict) {
			if rejection := s.recordDataRejection(ctx, intent, "conflict"); rejection != nil {
				return nil, false, errors.Join(ErrUnknown, rejection)
			}
		}
		return nil, false, err
	}
	if fresh {
		if err := s.protectFlexibleBatch(ctx, intent, batch, writes); err != nil {
			return nil, false, err
		}
	} else {
		claims := make([]fileStorageClaim, 0, len(writes))
		for _, write := range writes {
			claims = append(claims, fileStorageClaim{write.control, write.reuse})
		}
		if err := s.flexibleRecordFiles().requireFileStorageClaims(ctx, r.db["runtime"], claims); err != nil {
			return nil, false, err
		}
	}
	receipt, err = s.writeFlexibleBatchState(ctx, intent, writes)
	if err != nil {
		return nil, false, err
	}
	value, err := s.finishFlexibleBatch(ctx, batch, intent, receipt)
	return value, len(writes) != 0, err
}

func (s *Session) writeFlexibleBatchState(ctx context.Context, intent *dataIntent, writes []flexibleBatchWrite) (*commandReceipt, error) {
	r := s.root
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return nil, err
	}
	admission, err := r.admitManagedGraph(ctx, tx)
	if err != nil {
		return nil, err
	}
	files := s.flexibleRecordFiles()
	r.managedGraphCookie = nil
	var inputs []journalRow
	for _, write := range writes {
		if err := files.writeFileMutation(ctx, tx, write.control, write.current, &inputs); err != nil {
			return nil, dataConstraint(err)
		}
		if err := r.fileWriteCheckpoint(ctx, "after-flexible-batch-member"); err != nil {
			return nil, errors.Join(ErrUnknown, err)
		}
	}
	if len(writes) != 0 {
		if err := bumpFileQueryRevision(ctx, tx); err != nil {
			return nil, err
		}
	}
	receipt := commandReceipt{Outcome: "confirmed", Revisions: make([]int64, len(intent.commands))}
	for i, mutation := range intent.commands {
		receipt.Revisions[i] = mutation.ExpectedRevision
		if mutation.Operation != "check" {
			receipt.Revisions[i]++
		}
	}
	// The individual file facts and the total receipt share the same SQLite commit.
	commit, err := r.appendLocalJournal(ctx, tx, intent.journalCommand(), receipt, inputs)
	if err != nil {
		return nil, err
	}
	if err := r.insertCommandReceipt(ctx, tx, intent.journalCommand(), receipt, commit); err != nil {
		return nil, err
	}
	for _, write := range writes {
		if write.reuse {
			continue
		}
		if err := r.publishBatchObject(ctx, files.owner, write.control.ObjectID, write.body); err != nil {
			return nil, errors.Join(ErrUnknown, err)
		}
	}
	if err := r.guardState(ctx, tx); err != nil {
		return nil, err
	}
	if !s.DataWriteAllowed() {
		return nil, ErrForbidden
	}
	if err := r.fileWriteCheckpoint(ctx, "before-flexible-batch-commit"); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if err := r.commitSharedState(tx); err != nil {
		return nil, err
	}
	r.advanceLocalWriteProof(ctx, admission)
	if len(writes) != 0 {
		r.publishState()
	}
	if err := r.fileWriteCheckpoint(ctx, "after-flexible-batch-commit"); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return &receipt, nil
}

func (s *Session) finishFlexibleBatch(ctx context.Context, batch *flexibleBatchInput, intent *dataIntent, receipt *commandReceipt) ([]map[string]any, error) {
	if receipt.Outcome == "rejected" {
		if *receipt.Error == "conflict" {
			return nil, ErrConflict
		}
		return nil, errors.New(*receipt.Error)
	}
	if batch != nil {
		files := s.flexibleRecordFiles()
		for _, control := range batch.Files {
			if control == nil {
				continue
			}
			outcome, err := files.observe(ctx, control.RequestID, "")
			if err != nil || outcome.Status != "committed" || !sameFileControl(outcome.control, control) {
				return nil, errors.Join(ErrUnknown, err)
			}
		}
	}
	result := make([]map[string]any, len(intent.commands))
	for i, mutation := range intent.commands {
		result[i] = map[string]any{"entityId": mutation.EntityID, "revision": receipt.Revisions[i]}
	}
	return result, nil
}

func (s *Session) flexibleBatchOutcome(ctx context.Context, batch *flexibleBatchInput, intent *dataIntent) (map[string]any, error) {
	report := map[string]any{"requestId": intent.request, "createdAt": flexibleRecordTime(intent.created),
		"operation": "commit", "mutations": intent.commands, "outcome": "unknown", "error": nil, "result": nil}
	receipt, err := s.lookupRecordReceipt(ctx, s.root.db["state"], intent)
	if err != nil || receipt == nil {
		return report, err
	}
	if receipt.Outcome == "confirmed" {
		if _, err := s.finishFlexibleBatch(ctx, batch, intent, receipt); err != nil {
			return nil, err
		}
		report["result"] = receipt.Revisions
	}
	report["outcome"], report["error"] = receipt.Outcome, receipt.Error
	return report, nil
}

func (s *Session) forgetFlexibleRecordWrite(ctx context.Context, request string) error {
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	outcome, err := s.flexibleRecordOutcomeLocked(ctx, request)
	if err != nil {
		return err
	}
	if outcome == nil {
		return ErrNotFound
	}
	if outcome["outcome"] == "unknown" {
		return ErrUnknown
	}
	if outcome["operation"] != "commit" {
		return nil
	}
	_, err = r.db["runtime"].ExecContext(ctx, "DELETE FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key='platform' AND logical_path=?", request, s.installation, s.flexibleBatchPath(request))
	return err
}
