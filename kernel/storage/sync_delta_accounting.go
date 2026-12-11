package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncAccountingValidatorKey struct{}

func WithSyncAccountingValidator(ctx context.Context, validate func(context.Context, *SyncAccountingLedger) error) context.Context {
	return context.WithValue(ctx, syncAccountingValidatorKey{}, validate)
}

type SyncAccountingLedger struct {
	root       *Root
	files      map[string]fileControl
	ids        []string
	state      string
	cachedHash string
	cachedBody []byte
	source     func(fileControl) ([]byte, error)
}

func (ledger *SyncAccountingLedger) Read(method string, input json.RawMessage) (any, error) {
	switch method {
	case "files.list":
		var request FileListRequest
		if contract.Decode(input, &request) != nil || request.Limit < 1 || request.Limit > 20 {
			return nil, ErrForbidden
		}
		start := 0
		if request.Cursor != nil {
			var err error
			start, err = strconv.Atoi(*request.Cursor)
			if err != nil || start <= 0 || start >= len(ledger.ids) {
				return nil, ErrForbidden
			}
		}
		end := min(start+request.Limit, len(ledger.ids))
		page := FilePage{State: ledger.state, Items: make([]FileMetadata, 0, end-start), TotalCount: int64(len(ledger.ids))}
		for _, id := range ledger.ids[start:end] {
			page.Items = append(page.Items, metadata(ledger.files[id]))
		}
		if end < len(ledger.ids) {
			next := strconv.Itoa(end)
			page.NextCursor = &next
		}
		return page, nil
	case "files.read", "files.read.chunk":
		var request FileChunkRequest
		if contract.Decode(input, &request) != nil || request.Encoding != "utf8" || request.Offset < 0 {
			return nil, ErrForbidden
		}
		control, exists := ledger.files[request.FileID]
		if !exists || request.Revision != nil && control.ExpectedRevision+1 != *request.Revision {
			return nil, ErrNotFound
		}
		if ledger.cachedHash != control.ContentHash {
			read := ledger.source
			if read == nil {
				read = func(control fileControl) ([]byte, error) { return ledger.root.fileObjectBytes(&control) }
			}
			body, err := read(control)
			if err != nil {
				return nil, err
			}
			ledger.cachedHash, ledger.cachedBody = control.ContentHash, body
		}
		if method == "files.read" {
			if len(ledger.cachedBody) > MaxFileFrameBytes {
				return nil, ErrBodyTooLarge
			}
			return fileContent(control, ledger.cachedBody, "utf8")
		}
		piece, end, err := fileRange(ledger.cachedBody, request.Offset, "utf8", request.MaxTextBytes)
		if err != nil {
			return nil, err
		}
		result, err := fileContent(control, piece, "utf8")
		if err != nil {
			return nil, err
		}
		chunk := FileChunkResult{FileReadResult: result, Offset: request.Offset}
		if end < len(ledger.cachedBody) {
			next := int64(end)
			chunk.NextOffset = &next
		}
		return chunk, nil
	default:
		return nil, ErrForbidden
	}
}

type syncAccountingCheck struct {
	state string
	heads map[string]string
	valid bool
}

func (r *Root) prepareSyncAccounting(ctx context.Context, batch syncv1.Batch) (map[int]syncAccountingCheck, error) {
	checks := map[int]syncAccountingCheck{}
	validate, _ := ctx.Value(syncAccountingValidatorKey{}).(func(context.Context, *SyncAccountingLedger) error)
	db := r.db["state"]
	for index, unit := range batch.Units {
		if unit.Rule != "accounting" {
			continue
		}
		var ledgerChanges []syncv1.Change
		for _, change := range unit.Changes {
			if change.Wire() != "platform:managed-file" {
				continue
			}
			var owner string
			err := db.QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner)
			if errors.Is(err, sql.ErrNoRows) {
				_ = json.Unmarshal(change.Fields["moduleKey"].Value, &owner)
			} else if err != nil {
				return nil, err
			}
			if owner == "accounting" {
				ledgerChanges = append(ledgerChanges, change)
			}
		}
		if len(ledgerChanges) == 0 {
			continue
		}
		checks[index] = syncAccountingCheck{}
		if validate == nil || unit.Kind != "transaction" {
			continue
		}
		ledger, heads, err := r.syncAccountingLedger(ctx, db, unit, ledgerChanges)
		if errors.Is(err, ErrConflict) || errors.Is(err, ErrTypedRow) || errors.Is(err, ErrNotFound) {
			continue
		}
		if err != nil {
			return nil, err
		}
		checks[index] = syncAccountingCheck{state: ledger.state, heads: heads, valid: validate(ctx, ledger) == nil}
	}
	return checks, ctx.Err()
}

func (r *Root) syncAccountingLedger(ctx context.Context, db *sql.DB, unit syncv1.Unit, changes []syncv1.Change) (*SyncAccountingLedger, map[string]string, error) {
	tx, err := db.BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return nil, nil, err
	}
	defer tx.Rollback()
	state, err := r.fileCollectionState(ctx, tx, "accounting")
	if err != nil {
		return nil, nil, err
	}
	rows, err := tx.QueryContext(ctx, "SELECT "+managedFileColumns+
		" FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o ON o.object_id=v.object_id"+
		" WHERE f.module_key='accounting' AND f.deleted_at IS NULL ORDER BY f.file_id")
	if err != nil {
		return nil, nil, err
	}
	defer rows.Close()
	files := map[string]fileControl{}
	for rows.Next() {
		record, err := scanManagedFileRecord(rows, nil)
		if err != nil {
			return nil, nil, err
		}
		files[record.control.FileID] = record.control
	}
	if err := rows.Err(); err != nil {
		return nil, nil, err
	}
	heads := map[string]string{}
	for _, change := range changes {
		proposed, err := r.accountingCandidate(ctx, tx, unit, change)
		if err != nil {
			return nil, nil, err
		}
		heads[change.ID] = proposed.VersionID
		if proposed.ContentDeleted {
			delete(files, change.ID)
		} else {
			files[change.ID] = proposed
		}
	}
	return &SyncAccountingLedger{root: r, files: files, ids: slices.Sorted(maps.Keys(files)), state: state}, heads, nil
}

func (r *Root) accountingCandidate(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, change syncv1.Change) (fileControl, error) {
	next := fileControl{ModuleKey: "accounting", FileID: change.ID, ContentDeleted: change.Op == "delete"}
	current, err := r.managedFileRecord(ctx, tx, "accounting", "f.file_id=? AND v.revision=f.revision", change.ID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return next, err
	}
	if current != nil {
		next.ExpectedRevision, next.RelativePath, next.Extension = current.control.ExpectedRevision+1, current.control.RelativePath, current.control.Extension
	} else if json.Unmarshal(change.Fields["path"].Value, &next.RelativePath) != nil ||
		json.Unmarshal(change.Fields["fileExtension"].Value, &next.Extension) != nil {
		return next, ErrTypedRow
	}
	for _, version := range unit.Changes {
		var file string
		if version.Wire() != "platform:managed-file-version" ||
			json.Unmarshal(version.Fields["fileId"].Value, &file) != nil || file != change.ID {
			continue
		}
		var revision int64
		if json.Unmarshal(version.Fields["revision"].Value, &revision) != nil || revision != next.ExpectedRevision+1 {
			continue
		}
		if next.VersionID != "" || json.Unmarshal(version.Fields["objectId"].Value, &next.ObjectID) != nil ||
			json.Unmarshal(version.Fields["requestId"].Value, &next.RequestID) != nil {
			return next, ErrTypedRow
		}
		next.VersionID = version.ID
	}
	if next.VersionID == "" {
		return next, ErrConflict
	}
	for _, object := range unit.Changes {
		if object.Wire() != "platform:file-object" || object.ID != next.ObjectID {
			continue
		}
		var relative string
		if len(object.Blobs) != 1 || json.Unmarshal(object.Fields["relativePath"].Value, &relative) != nil ||
			relative != objectRelativePath("accounting", next.ObjectID) || json.Unmarshal(object.Fields["mime"].Value, &next.MIME) != nil {
			return next, ErrTypedRow
		}
		next.ContentHash, next.Size = object.Blobs[0].SHA256, int64(object.Blobs[0].Bytes)
		if next.validate() != nil {
			return next, ErrTypedRow
		}
		return next, nil
	}
	err = tx.QueryRowContext(ctx, "SELECT content_hash,size,mime FROM file_objects WHERE object_id=? AND relative_path=? AND deleted_at IS NULL",
		next.ObjectID, objectRelativePath("accounting", next.ObjectID)).Scan(&next.ContentHash, &next.Size, &next.MIME)
	if errors.Is(err, sql.ErrNoRows) {
		return next, ErrNotFound
	}
	if err != nil {
		return next, err
	}
	if next.validate() != nil {
		return next, ErrTypedRow
	}
	return next, nil
}

func (r *Root) verifySyncAccounting(ctx context.Context, tx *sql.Tx, check syncAccountingCheck, before bool) error {
	if !check.valid {
		return ErrConflict
	}
	if before {
		state, err := r.fileCollectionState(ctx, tx, "accounting")
		if err != nil {
			return err
		}
		if state != check.state {
			return ErrConflict
		}
		return nil
	}
	for id, version := range check.heads {
		var current string
		err := tx.QueryRowContext(ctx, "SELECT v.version_id FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision WHERE f.file_id=? AND f.module_key='accounting'", id).Scan(&current)
		if err != nil {
			return err
		}
		if current != version {
			return ErrConflict
		}
	}
	return nil
}
