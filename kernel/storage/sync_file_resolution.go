package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"os"
	"path"
	"slices"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type FileConflictVersion struct {
	TransactionID string `json:"transactionId"`
	VersionID     string `json:"versionId"`
	DeviceID      string `json:"deviceId"`
	Local         bool   `json:"local"`
	Revision      int64  `json:"revision"`
	Size          int64  `json:"size"`
	Deleted       bool   `json:"deleted"`
}
type FileConflict struct {
	Fingerprint string                `json:"fingerprint"`
	FileID      string                `json:"fileId"`
	ModuleKey   string                `json:"moduleKey"`
	Name        string                `json:"name"`
	Versions    []FileConflictVersion `json:"versions"`
}
type FileConflictList struct {
	Items      []FileConflict `json:"items"`
	Unresolved int            `json:"unresolved"`
}
type FileResolution = syncv1.FileResolution
type FileResolutionRequest struct {
	RequestID string `json:"requestId"`
	FileResolution
	SourceBase64 *string `json:"sourceBase64,omitempty"`
}
type FileResolutionOutcome struct {
	Status    string          `json:"status"`
	RequestID string          `json:"requestId"`
	Selection *FileResolution `json:"selection"`
	Published bool            `json:"published"`
}

func (r *Root) ReadFileConflicts(ctx context.Context) (FileConflictList, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.readFileConflicts(ctx, nil, FileConflictTarget{})
}
func (r *Root) readFileConflicts(ctx context.Context, session *Session, target FileConflictTarget) (FileConflictList, error) {
	result := FileConflictList{Items: []FileConflict{}}
	rows, err := r.syncConflictEntities(ctx, r.db["state"], "platform", "managed-file")
	if err != nil {
		return result, err
	}
	for _, entity := range rows {
		var owner, location string
		err := r.db["state"].QueryRowContext(ctx, "SELECT module_key,logical_path FROM managed_files WHERE file_id=?", entity.ID).Scan(&owner, &location)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			return result, err
		}
		record, err := r.managedFileRecord(ctx, r.db["state"], owner, "f.file_id=? AND v.revision=f.revision", entity.ID)
		if err != nil {
			return result, err
		}
		if session != nil && session.fileConflictAccess(record.control, false) != nil {
			continue
		}
		if !syncFileTarget(target, record.control) {
			continue
		}
		item := FileConflict{Fingerprint: syncConflictFingerprint(entity), FileID: entity.ID, ModuleKey: owner, Name: path.Base(location), Versions: []FileConflictVersion{{
			TransactionID: record.control.RequestID, VersionID: record.control.VersionID, DeviceID: r.localDeviceID, Local: true, Revision: record.control.ExpectedRevision + 1, Size: record.control.Size, Deleted: record.control.ContentDeleted,
		}}}
		for _, conflict := range entity.Conflicts {
			if conflict.ID == record.control.RequestID {
				continue
			}
			var text syncv1.TextRef
			update := conflict.Theirs["body"]
			_ = json.Unmarshal(update.Value, &text)
			item.Versions = append(item.Versions, FileConflictVersion{TransactionID: conflict.ID, VersionID: conflict.ID, Revision: int64(entity.Revision), Size: int64(text.Bytes), Deleted: conflict.Kind == "delete_edit" && len(conflict.Theirs) == 0})
		}
		result.Items = append(result.Items, item)
	}
	result.Unresolved = len(result.Items)
	return result, nil
}

func syncFileTarget(target FileConflictTarget, file fileControl) bool {
	return (target.FileID == "" || target.FileID == file.FileID) && (target.Path == "" || target.Path == file.RelativePath) &&
		(target.EntityID == "" || target.EntityID == file.FileID && path.Base(path.Dir(file.RelativePath)) == "t-"+target.TypeKey)
}
func syncConflictFingerprint(entity syncv1.Entity) string {
	encoded, _ := json.Marshal(entity.Conflicts)
	return "sha256:" + digest(encoded)
}
func (r *Root) ReadConflictFileVersion(ctx context.Context, fingerprint, version string, offset int64) (map[string]any, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.readConflictFileVersion(ctx, nil, fingerprint, version, offset)
}
func (r *Root) syncConflictAncestor(ctx context.Context, entity *syncv1.Entity, owner string) (*fileRecord, error) {
	for _, branch := range entity.Conflicts {
		var text syncv1.TextRef
		if syncv1.Decode(branch.Theirs["body"].Value, &text) != nil || text.BaseSHA256 == nil {
			continue
		}
		if !syncv1.ValidDigest(*text.BaseSHA256) {
			continue
		}
		return r.managedFileRecord(ctx, r.db["state"], owner, "f.file_id=? AND o.content_hash=? AND v.content_deleted=0 ORDER BY v.revision DESC LIMIT 1", entity.ID, *text.BaseSHA256)
	}
	return nil, ErrNotFound
}

func (r *Root) readConflictFileVersion(ctx context.Context, session *Session, fingerprint, version string, offset int64) (map[string]any, error) {
	control, body, err := r.syncConflictContent(ctx, session, "", fingerprint, version)
	if err != nil {
		return nil, err
	}
	piece, end, err := fileRange(body, offset, "base64", 0)
	if err != nil {
		return nil, err
	}
	result := map[string]any{"contentBase64": base64.StdEncoding.EncodeToString(piece), "offset": offset, "fileId": control.FileID, "size": len(body), "nextOffset": nil}
	if end < len(body) {
		result["nextOffset"] = end
	}
	return result, nil
}

func (r *Root) syncConflictContent(ctx context.Context, session *Session, fileID, fingerprint, version string) (fileControl, []byte, error) {
	rows, err := r.syncConflictEntities(ctx, r.db["state"], "platform", "managed-file")
	if err != nil {
		return fileControl{}, nil, err
	}
	for _, entity := range rows {
		if syncConflictFingerprint(entity) != fingerprint || fileID != "" && entity.ID != fileID {
			continue
		}
		var owner string
		if err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", entity.ID).Scan(&owner); err != nil {
			return fileControl{}, nil, err
		}
		record, err := r.managedFileRecord(ctx, r.db["state"], owner, "f.file_id=? AND v.revision=f.revision", entity.ID)
		if err != nil {
			return fileControl{}, nil, err
		}
		control := record.control
		if session != nil {
			if err := session.fileConflictAccess(control, false); err != nil {
				return fileControl{}, nil, err
			}
		}
		if version == "" {
			ancestor, err := r.syncConflictAncestor(ctx, &entity, owner)
			if err != nil {
				return fileControl{}, nil, err
			}
			control = ancestor.control
		}
		if version == "" || control.RequestID == version {
			body, err := r.fileObjectBytes(&control)
			return control, body, err
		}
		for _, branch := range entity.Conflicts {
			if branch.ID != version {
				continue
			}
			var text syncv1.TextRef
			if json.Unmarshal(branch.Theirs["body"].Value, &text) != nil || !syncv1.ValidDigest(text.SHA256) {
				return fileControl{}, nil, ErrNotFound
			}
			name, size, err := r.syncBlobPath(ctx, text.SHA256)
			if err != nil {
				return fileControl{}, nil, err
			}
			if size != int64(text.Bytes) {
				return fileControl{}, nil, ErrExternal
			}
			body, err := r.read(name, size)
			if err != nil || int64(len(body)) != size || digest(body) != text.SHA256 {
				return fileControl{}, nil, errors.Join(ErrExternal, err)
			}
			control.VersionID, control.RequestID = branch.ID, branch.ID
			control.ContentHash, control.Size, control.ContentDeleted = text.SHA256, size, false
			control.ExpectedRevision = int64(entity.Revision) - 1
			return control, body, nil
		}
	}
	return fileControl{}, nil, ErrNotFound
}

func (r *Root) readFileResolution(ctx context.Context, request FileResolutionRequest, session *Session) (FileResolutionOutcome, error) {
	outcome := FileResolutionOutcome{Status: "unknown", RequestID: request.RequestID}
	if !contract.IsID(request.RequestID) || !request.FileResolution.Valid() {
		return outcome, ErrConflict
	}
	if err := r.fileResolutionScope(ctx, session, request.FileID, false); err != nil {
		return outcome, err
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil {
		return outcome, err
	}
	db := r.db["state"]
	var choice *FileResolution
	var confirmed *syncv1.Sequence
	if binding.Role == "hub" {
		var raw []byte
		err = db.QueryRowContext(ctx, "SELECT result FROM hub_sync_receipts WHERE writer_id=? AND request_id=?", r.localDeviceID, request.RequestID).Scan(&raw)
		if errors.Is(err, sql.ErrNoRows) {
			outcome.Status = "not-found"
			return outcome, nil
		}
		if err != nil {
			return outcome, err
		}
		var receipt syncv1.Receipt
		if json.Unmarshal(raw, &receipt) != nil || receipt.Resolution == nil || len(receipt.Results) != 1 {
			return outcome, ErrConflict
		}
		choice, confirmed = receipt.Resolution, receipt.ServerSeq
		if receipt.Results[0].State != "accepted" {
			outcome.Status = "rejected"
		}
	} else {
		var source []byte
		var state string
		err = db.QueryRowContext(ctx, "SELECT body,status,server_seq FROM sync_outbox WHERE request_id=? AND epoch=?", request.RequestID, binding.Epoch).Scan(&source, &state, &confirmed)
		if errors.Is(err, sql.ErrNoRows) {
			outcome.Status = "not-found"
			return outcome, nil
		}
		if err != nil {
			return outcome, err
		}
		var batch syncv1.Batch
		if syncv1.Decode(source, &batch) != nil || len(batch.Units) != 1 || batch.Units[0].FileResolution == nil {
			return outcome, ErrConflict
		}
		choice = batch.Units[0].FileResolution
		if state == "blocked" {
			outcome.Status = "rejected"
		}
	}
	if choice.FileID != request.FileID || choice.ConflictFingerprint != request.ConflictFingerprint || choice.TransactionID != request.TransactionID {
		return outcome, ErrConflict
	}
	outcome.Selection = choice
	if confirmed != nil && outcome.Status != "rejected" {
		var visible syncv1.Sequence
		if binding.Role == "hub" {
			watermark, err := r.SyncWatermark(ctx, binding.Epoch)
			if err != nil {
				return outcome, err
			}
			visible = watermark.LatestSeq
		} else {
			visible, err = r.SyncAfterSeq(ctx, binding.Epoch)
			if err != nil {
				return outcome, err
			}
		}
		if visible >= *confirmed {
			outcome.Status, outcome.Published = "confirmed", true
		}
	}
	return outcome, nil
}

func (r *Root) ReadFileResolution(ctx context.Context, request FileResolutionRequest) (FileResolutionOutcome, error) {
	return r.readFileResolution(ctx, request, nil)
}

func (r *Root) ResolveFileConflict(ctx context.Context, request FileResolutionRequest) (FileResolutionOutcome, error) {
	return r.resolveFileConflict(ctx, request, nil)
}

func (r *Root) resolveFileConflict(ctx context.Context, request FileResolutionRequest, session *Session) (FileResolutionOutcome, error) {
	var outcome FileResolutionOutcome
	if contract.IsReadOnly(ctx) || request.Blob != nil {
		return outcome, ErrForbidden
	}
	if !contract.IsID(request.RequestID) || !request.FileResolution.Valid() {
		return outcome, ErrConflict
	}
	if err := r.fileResolutionScope(ctx, session, request.FileID, true); err != nil {
		return outcome, err
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil {
		return outcome, errors.Join(ErrForbidden, err)
	}
	peer := syncv1.Peer{Epoch: binding.Epoch, DeviceID: r.localDeviceID, Domains: r.SyncDomains()}
	if request.SourceBase64 != nil {
		if len(*request.SourceBase64) > base64.StdEncoding.EncodedLen(syncv1.MaxMarkdownBytes) {
			return outcome, ErrBodyTooLarge
		}
		body, err := base64.StdEncoding.Strict().DecodeString(*request.SourceBase64)
		if err != nil || len(body) == 0 || len(body) > syncv1.MaxMarkdownBytes || !utf8.Valid(body) || bytes.IndexByte(body, 0) >= 0 {
			return outcome, ErrTypedRow
		}
		ref := syncv1.BlobRef{SHA256: digest(body), Bytes: syncv1.Sequence(len(body))}
		if _, err = r.SyncPutBlob(ctx, peer, ref, bytes.NewReader(body)); err != nil {
			return outcome, err
		}
		if err = r.promoteSyncBlobs(ctx, peer, []syncv1.BlobRef{ref}); err != nil {
			return outcome, err
		}
		request.Blob = &ref
	}
	previous, err := r.readFileResolution(ctx, request, session)
	if err != nil {
		return outcome, err
	}
	if previous.Selection != nil {
		blob := previous.Selection.Blob
		if (blob == nil) != (request.Blob == nil) || blob != nil && *blob != *request.Blob {
			return outcome, ErrConflict
		}
		if previous.Status == "rejected" {
			return outcome, ErrConflict
		}
		if binding.Role == "hub" && !previous.Published {
			if err := r.PublishSyncPending(ctx, binding.Epoch); err != nil {
				return outcome, errors.Join(ErrUnknown, err)
			}
			return r.readFileResolution(ctx, request, session)
		}
		return previous, nil
	}
	unit := syncv1.Unit{Kind: "transaction", Rule: syncv1.FileResolutionRule, FileResolution: &request.FileResolution}
	if binding.Role == "hub" {
		tx, err := r.db["state"].BeginTx(ctx, nil)
		if err != nil {
			return outcome, err
		}
		err = r.prepareTransaction(ctx, tx, binding.Epoch, r.localDeviceID, request.RequestID, &unit)
		tx.Rollback()
		if err != nil {
			return outcome, err
		}
	}
	batch := syncv1.Batch{Epoch: binding.Epoch, RequestID: request.RequestID, Units: []syncv1.Unit{unit}}
	source, err := json.Marshal(batch)
	if err != nil {
		return outcome, err
	}
	if binding.Role == "hub" {
		receipt, err := r.SyncPush(ctx, peer, batch, digest(source))
		var failure *syncv1.ProtocolError
		if errors.As(err, &failure) {
			switch failure.Code {
			case "publication_pending":
				return outcome, errors.Join(ErrUnknown, err)
			case "request_id_reused":
				return outcome, ErrConflict
			}
		}
		if err != nil {
			return outcome, err
		}
		if receipt.Results[0].State != "accepted" {
			return outcome, ErrConflict
		}
		return r.readFileResolution(ctx, request, session)
	}
	if err := r.queueFileResolution(ctx, *binding, request.RequestID, unit, digest(source)); err != nil {
		return outcome, err
	}
	return r.readFileResolution(ctx, request, session)
}

func (r *Root) queueFileResolution(ctx context.Context, binding SyncBinding, request string, unit syncv1.Unit, hash string) error {
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	db := r.db["state"]
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	var prior string
	err = tx.QueryRowContext(ctx, "SELECT body_sha256 FROM sync_outbox WHERE request_id=?", request).Scan(&prior)
	if err == nil {
		if prior != hash {
			return ErrConflict
		}
		return nil
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return err
	}
	current, err := readSyncEntity(ctx, tx, syncv1.EntityKey{Domain: "platform", Type: "managed-file", ID: unit.FileResolution.FileID})
	if err != nil {
		return err
	}
	if current == nil || len(current.Conflicts) == 0 || syncConflictFingerprint(*current) != unit.FileResolution.ConflictFingerprint {
		return ErrConflict
	}
	if err := r.persistLocalSyncUnit(ctx, tx, binding, request, unit, syncv1.CommittedUnit{}); err != nil {
		return err
	}
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	r.publishState()
	return nil
}

func (r *Root) applyFileResolution(ctx context.Context, tx *sql.Tx, signed *syncv1.Transaction, request FileResolution) (syncv1.CommittedUnit, bool, error) {
	var unit syncv1.CommittedUnit
	key := syncv1.EntityKey{Domain: "platform", Type: "managed-file", ID: request.FileID}
	current, err := readSyncEntity(ctx, tx, key)
	if err != nil {
		return unit, false, err
	}
	if current == nil || len(current.Conflicts) == 0 || syncConflictFingerprint(*current) != request.ConflictFingerprint {
		return unit, false, ErrConflict
	}
	var owner string
	if err := tx.QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", key.ID).Scan(&owner); err != nil {
		return unit, false, err
	}
	record, err := r.managedFileRecord(ctx, tx, owner, "f.file_id=? AND v.revision=f.revision", key.ID)
	if err != nil {
		return unit, false, err
	}
	if !syncFileDomain(owner) || record.control.Extension != "md" {
		return unit, false, ErrForbidden
	}
	if signed == nil {
		return unit, false, ErrForbidden
	}
	var clock syncv1.TimeStamp
	for _, branch := range current.Conflicts {
		for _, field := range branch.Theirs {
			clock.Millis = max(clock.Millis, field.Clock.Millis)
		}
	}
	clock.Millis++
	var chosen *fileControl
	if record.control.RequestID != request.TransactionID || request.Blob != nil || slices.ContainsFunc(current.Conflicts, func(branch syncv1.Conflict) bool { return branch.ID == request.TransactionID }) {
		var branch *syncv1.Conflict
		for index := range current.Conflicts {
			if current.Conflicts[index].ID == request.TransactionID {
				branch = &current.Conflicts[index]
				break
			}
		}
		if branch == nil && record.control.RequestID != request.TransactionID {
			return unit, false, ErrConflict
		}
		ref := request.Blob
		if ref == nil && branch != nil {
			var text syncv1.TextRef
			if syncv1.Decode(branch.Theirs["body"].Value, &text) != nil || !syncv1.ValidDigest(text.SHA256) {
				return unit, false, ErrConflict
			}
			ref = &syncv1.BlobRef{SHA256: text.SHA256, Bytes: text.Bytes}
		}
		location, size, err := r.syncBlobPathIn(ctx, tx, ref.SHA256)
		if request.Blob != nil && (errors.Is(err, ErrNotFound) || errors.Is(err, os.ErrNotExist)) {
			location, size, err = syncBlobDirectory+"/durable/"+ref.SHA256, int64(ref.Bytes), nil
		}
		if err != nil || size != int64(ref.Bytes) {
			return unit, false, errors.Join(ErrNotFound, err)
		}
		if request.Blob != nil {
			body, err := r.read(location, size)
			if err != nil || int64(len(body)) != size || digest(body) != ref.SHA256 || !utf8.Valid(body) || bytes.IndexByte(body, 0) >= 0 {
				return unit, false, errors.Join(ErrTypedRow, err)
			}
		}
		replacement := record.control
		replacement.ExpectedRevision++
		replacement.ExpectedState = nil
		replacement.ContentDeleted = false
		replacement.ContentHash, replacement.Size = ref.SHA256, size
		assignProjectionIDs(&replacement, signed.ID, clock.Millis)
		if err := replacement.validate(); err != nil {
			return unit, false, err
		}
		if err := r.copySyncObject(ctx, objectRelativePath(owner, replacement.ObjectID), location, *ref); err != nil {
			return unit, false, err
		}
		chosen = &replacement
	}
	current.Conflicts = nil
	if err := writeSyncEntity(ctx, tx, *current); err != nil {
		return unit, false, err
	}
	unit = syncv1.CommittedUnit{Kind: "transaction", Rule: owner}
	if chosen != nil {
		files := &Session{root: r, owner: owner, installation: r.localDeviceID}
		var inputs []journalRow
		if err := files.writeFileMutationAt(ctx, tx, *chosen, record, &inputs, int64(clock.Millis)/1000); err != nil {
			return unit, false, err
		}
		if _, unit, err = r.buildWriterSyncUnit(ctx, tx, owner, signed.WriterID, clock, inputs); err != nil {
			return unit, false, err
		}
	} else {
		op := "upsert"
		if current.Deleted {
			op = "delete"
		}
		current.Revision++
		if err := writeSyncEntity(ctx, tx, *current); err != nil {
			return unit, false, err
		}
		unit.Changes = []syncv1.CommittedChange{{Entity: *current, Op: op}}
	}
	return unit, chosen != nil, nil
}
