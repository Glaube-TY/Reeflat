package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileBeginRequest struct {
	FileMutationRequest
	TotalBytes    int64   `json:"totalBytes"`
	FileExtension *string `json:"fileExtension,omitempty"`
	RelativePath  *string `json:"path,omitempty"`
	MIME          *string `json:"mime,omitempty"`
}
type FileAppendRequest struct {
	RequestID     string  `json:"requestId"`
	Revision      int64   `json:"revision"`
	Offset        int64   `json:"offset"`
	Text          *string `json:"text,omitempty"`
	ContentBase64 *string `json:"contentBase64,omitempty"`
}
type FileCommitRequest struct {
	RequestID string `json:"requestId"`
	Revision  int64  `json:"revision"`
}
type fileUpload struct {
	protectedFileInput
	installation             string
	total, revision, created int64
}

func uploadFromRow(row map[string]any) (*fileUpload, error) {
	row["byte_count"], row["content_deleted"] = row["received_bytes"], int64(0)
	control, err := controlFromInput(row)
	body, ok := row["body"].([]byte)
	installation, installationOK := row["installation_id"].(string)
	total, a := sqlInteger(row["total_bytes"])
	revision, b := sqlInteger(row["revision"])
	created, c := sqlInteger(row["created_at"])
	if err != nil || !ok || !installationOK || !contract.IsID(installation) || !a || !b || !c || total < 0 || total > managedProjectionLimit(&control) || control.Size > total || revision < 0 || revision >= maxSafeInteger ||
		(revision == 0) != (len(body) == 0) || created < 0 || created > maxSQLTime || int64(len(body)) != control.Size || digest(body) != control.ContentHash {
		return nil, ErrIncompatible
	}
	return &fileUpload{protectedFileInput{control, body}, installation, total, revision, created}, nil
}
func validateFileUploads(db sqlQueryer) error {
	rows, err := schemaRows(db, "SELECT * FROM plugin_file_uploads")
	if err != nil || len(rows) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	for _, raw := range rows {
		if _, err := uploadFromRow(raw.(map[string]any)); err != nil {
			return err
		}
	}
	return nil
}
func (s *Session) upload(ctx context.Context, db sqlQueryer, requestID string) (*fileUpload, error) {
	if err := validateFileInputBudget(db); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, db, "SELECT request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,total_bytes,revision,received_bytes,content_hash,file_extension,logical_path,mime,expected_state,created_at,CASE WHEN length(body)<=total_bytes AND length(body)=received_bytes THEN body END AS body FROM plugin_file_uploads WHERE installation_id=? AND module_key=? AND request_id=?", s.installation, s.owner, requestID)
	if err != nil {
		return nil, err
	}
	if len(rows) == 0 {
		return nil, ErrNotFound
	}
	if len(rows) != 1 {
		return nil, ErrIncompatible
	}
	return uploadFromRow(rows[0].(map[string]any))
}
func (u *fileUpload) progress() map[string]any {
	c := u.control
	value := map[string]any{"status": "uploading", "requestId": c.RequestID, "fileId": c.FileID, "path": fileDataPath(&c), "expectedRevision": c.ExpectedRevision, "totalBytes": u.total, "receivedBytes": int64(len(u.body)), "revision": u.revision, "ready": int64(len(u.body)) == u.total}
	if c.ExpectedState != nil {
		value["expectedState"] = *c.ExpectedState
	}
	return value
}
func (s *Session) uploadGuard(ctx context.Context) error {
	if err := s.allowed(true); err != nil {
		return err
	}
	if err := s.root.guardState(ctx, s.root.db["state"]); err != nil {
		return err
	}
	return requireOpenStore(s.root.db["runtime"])
}
func (s *Session) uploadBarrier(stage string) error {
	if s.allowed(true) != nil {
		return ErrUnknown
	}
	if s.root.fail != nil && s.root.fail(stage) != nil {
		return ErrUnknown
	}
	return nil
}
func (s *Session) BeginFileWrite(ctx context.Context, request FileBeginRequest) (map[string]any, error) {
	if request.RelativePath != nil {
		path, err := s.DataPath(*request.RelativePath)
		if err != nil {
			return nil, err
		}
		request.RelativePath = &path
	}
	result, err := s.beginFileWrite(ctx, request)
	if err != nil || result != nil {
		return result, err
	}
	result, err = s.FileWriteOutcome(ctx, request.RequestID)
	delete(result, "contentBase64")
	return result, err
}
func (s *Session) beginFileWrite(ctx context.Context, request FileBeginRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if !contract.IsID(request.FileID) || !contract.IsID(request.RequestID) || request.ExpectedRevision < 0 || request.ExpectedRevision >= maxSafeInteger || request.TotalBytes < 0 || validateFileState(request.ExpectedState, s.owner) != nil {
		return nil, errors.New("invalid_argument")
	}
	extension := "txt"
	if request.FileExtension != nil {
		extension = *request.FileExtension
	}
	if request.TotalBytes > managedFileLimit(s.owner, extension) {
		return nil, ErrBodyTooLarge
	}
	// Verify an existing Shared original before holding the Runtime writer.
	known, err := s.fileRecord(ctx, r.db["state"], "v.request_id=?", request.RequestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	previous, err := s.upload(ctx, tx, request.RequestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	retained, err := s.protectedInputFrom(ctx, tx, request.RequestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	var original *fileControl
	if retained != nil {
		original = &retained.control
	} else if known != nil {
		original = &known.control
	}
	matches := func(c fileControl, size int64) bool {
		return c.FileID == request.FileID && c.ExpectedRevision == request.ExpectedRevision && size == request.TotalBytes && c.Extension == extension && (request.RelativePath == nil || c.RelativePath == *request.RelativePath) && sameText(c.MIME, request.MIME) && sameText(c.ExpectedState, request.ExpectedState) && !c.ContentDeleted
	}
	if original != nil {
		if previous != nil {
			return nil, ErrIncompatible
		}
		if !matches(*original, original.Size) {
			return nil, ErrConflict
		}
		return nil, nil
	}
	if previous != nil {
		if !matches(previous.control, previous.total) {
			return nil, ErrConflict
		}
		return previous.progress(), s.allowed(true)
	}
	version, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	object, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	c := fileControl{ModuleKey: s.owner, FileID: request.FileID, RequestID: request.RequestID, VersionID: version, ObjectID: object, ExpectedRevision: request.ExpectedRevision, Extension: extension, MIME: request.MIME, ExpectedState: request.ExpectedState, ContentHash: digest(nil)}
	if request.RelativePath != nil {
		c.RelativePath = *request.RelativePath
	} else if request.ExpectedRevision > 0 {
		current, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
		if err != nil {
			return nil, err
		}
		c.RelativePath = current.control.RelativePath
	}
	if c.isMobileHome() {
		return nil, ErrForbidden
	}
	if c.validate() != nil {
		return nil, errors.New("invalid_argument")
	}
	u := &fileUpload{protectedFileInput{c, make([]byte, 0)}, s.installation, request.TotalBytes, 0, time.Now().Unix()}
	if err := s.insertFileUpload(ctx, tx, u); err != nil {
		return nil, err
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return u.progress(), s.uploadBarrier("upload-begun")
}
func (s *Session) AppendFileWrite(ctx context.Context, request FileAppendRequest) (map[string]any, error) {
	content, err := decodeFileFrame(request.Text, request.ContentBase64)
	if err != nil {
		return nil, err
	}
	if len(content) == 0 || !contract.IsID(request.RequestID) || request.Revision < 0 || request.Revision >= maxSafeInteger || request.Offset < 0 {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	previous, err := s.upload(ctx, tx, request.RequestID)
	if err != nil {
		return nil, err
	}
	if previous.revision != request.Revision || previous.revision >= maxSafeInteger-1 || int64(len(previous.body)) != request.Offset {
		return nil, ErrConflict
	}
	if request.Offset+int64(len(content)) > previous.total {
		return nil, errors.New("invalid_argument")
	}
	body := append(previous.body, content...)
	hash := digest(body)
	if s.allowed(true) != nil {
		return nil, ErrForbidden
	}
	result, err := tx.ExecContext(ctx, "UPDATE plugin_file_uploads SET revision=?,received_bytes=?,content_hash=?,body=? WHERE request_id=? AND installation_id=? AND module_key=? AND revision=? AND received_bytes=?", previous.revision+1, len(body), hash, body, request.RequestID, s.installation, s.owner, request.Revision, request.Offset)
	if err != nil {
		return nil, err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return nil, ErrConflict
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	previous.body, previous.revision, previous.control.ContentHash, previous.control.Size = body, previous.revision+1, hash, int64(len(body))
	return previous.progress(), s.uploadBarrier("upload-appended")
}
func (s *Session) FileWriteState(ctx context.Context, requestID string) (map[string]any, error) {
	if !contract.IsID(requestID) {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	if err := s.uploadGuard(ctx); err != nil {
		r.mu.Unlock()
		return nil, err
	}
	upload, err := s.upload(ctx, r.db["runtime"], requestID)
	if err == nil {
		result := upload.progress()
		err = s.allowed(true)
		r.mu.Unlock()
		return result, err
	}
	r.mu.Unlock()
	if !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	result, err := s.FileWriteOutcome(ctx, requestID)
	delete(result, "contentBase64")
	return result, err
}
func (s *Session) CommitFileWrite(ctx context.Context, request FileCommitRequest) (map[string]any, bool, error) {
	outcome, changed, err := s.commitFileUpload(ctx, request)
	if err != nil {
		return nil, false, err
	}
	if changed {
		return s.completeFileWrite(ctx, request.RequestID, outcome, true, nil)
	}
	result, err := s.FileWriteOutcome(ctx, request.RequestID)
	delete(result, "contentBase64")
	return result, false, err
}

type FileUploadDiscardRequest struct {
	RequestID string `json:"requestId"`
	FileID    string `json:"fileId"`
	Revision  int64  `json:"revision"`
}

// DiscardFileUpload releases only staging bytes. A handed-off write retains its original input.
func (s *Session) DiscardFileUpload(ctx context.Context, request FileUploadDiscardRequest) error {
	if !contract.IsID(request.RequestID) || !contract.IsID(request.FileID) || request.Revision < 0 || request.Revision >= maxSafeInteger {
		return errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	if err := s.uploadGuard(ctx); err != nil {
		return err
	}
	result, err := r.db["runtime"].ExecContext(ctx, "DELETE FROM plugin_file_uploads WHERE request_id=? AND installation_id=? AND module_key=? AND file_id=? AND revision=?",
		request.RequestID, s.installation, s.owner, request.FileID, request.Revision)
	if err != nil {
		return errors.Join(ErrUnknown, err)
	}
	n, err := result.RowsAffected()
	if err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if n != 1 {
		return ErrConflict
	}
	return s.uploadBarrier("upload-discarded")
}

func (s *Session) commitFileUpload(ctx context.Context, request FileCommitRequest) (fileWriteResult, bool, error) {
	if !contract.IsID(request.RequestID) || request.Revision < 0 || request.Revision >= maxSafeInteger {
		return fileWriteResult{}, false, errors.New("invalid_argument")
	}
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return fileWriteResult{}, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return fileWriteResult{}, false, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return fileWriteResult{}, false, err
	}
	defer tx.Rollback()
	u, err := s.upload(ctx, tx, request.RequestID)
	if errors.Is(err, ErrNotFound) {
		return fileWriteResult{}, false, nil
	}
	if err != nil {
		return fileWriteResult{}, false, err
	}
	if u.revision != request.Revision || int64(len(u.body)) != u.total {
		return fileWriteResult{}, false, ErrConflict
	}
	if u.control.isMobileHome() {
		return fileWriteResult{}, false, ErrForbidden
	}
	result, err := tx.ExecContext(ctx, "DELETE FROM plugin_file_uploads WHERE request_id=? AND installation_id=? AND module_key=? AND revision=?", request.RequestID, s.installation, s.owner, request.Revision)
	if err != nil {
		return fileWriteResult{}, false, err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return fileWriteResult{}, false, ErrConflict
	}
	if err := s.protectFileInputTx(ctx, tx, u.control, u.body, false, u.created); err != nil {
		return fileWriteResult{}, false, err
	}
	if s.allowed(true) != nil {
		return fileWriteResult{}, false, ErrForbidden
	}
	if err := tx.Commit(); err != nil {
		return fileWriteResult{}, false, errors.Join(ErrUnknown, err)
	}
	if err := s.uploadBarrier("upload-handoff"); err != nil {
		return fileWriteResult{}, false, err
	}
	return s.publishFile(ctx, u.control, u.body, nil, "")
}

type FileInputReadRequest struct {
	RequestID    string `json:"requestId"`
	Offset       int64  `json:"offset,omitempty"`
	Revision     *int64 `json:"revision,omitempty"`
	Encoding     string `json:"encoding,omitempty"`
	MaxTextBytes int    `json:"maxTextBytes,omitempty"`
}

func (s *Session) ReadFileWriteChunk(ctx context.Context, request FileInputReadRequest) (map[string]any, error) {
	if !contract.IsID(request.RequestID) || request.Offset < 0 || request.Revision != nil && (*request.Revision < 0 || *request.Revision >= maxSafeInteger) {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	u, err := s.upload(ctx, r.db["runtime"], request.RequestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	var input *protectedFileInput
	var revision any
	total := int64(0)
	if u != nil {
		if request.Revision != nil && *request.Revision != u.revision {
			return nil, ErrConflict
		}
		input, revision, total = &u.protectedFileInput, u.revision, u.total
	} else {
		if request.Revision != nil {
			return nil, ErrConflict
		}
		input, err = s.protectedInput(ctx, request.RequestID)
		if err != nil {
			return nil, err
		}
		total = int64(len(input.body))
	}
	piece, end, err := fileRange(input.body, request.Offset, request.Encoding, request.MaxTextBytes)
	if err != nil {
		return nil, err
	}
	var next any
	if end < len(input.body) {
		next = int64(end)
	}
	result := map[string]any{"requestId": request.RequestID, "fileId": input.control.FileID, "revision": revision, "totalBytes": total, "receivedBytes": int64(len(input.body)), "contentHash": input.control.ContentHash, "offset": request.Offset, "nextOffset": next}
	if request.Encoding == "utf8" {
		result["text"] = string(piece)
	} else {
		result["contentBase64"] = base64.StdEncoding.EncodeToString(piece)
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	return result, nil
}

func (s *Session) insertFileUpload(ctx context.Context, tx *sql.Tx, u *fileUpload) error {
	c := u.control
	if err := s.requireFileRequestOpen(ctx, c.RequestID); err != nil {
		return err
	}
	reservation := c
	reservation.Size = u.total
	if err := s.requireFileInputRoom(ctx, tx, c, u.total); err != nil {
		return err
	}
	if err := s.requireFileStorageRoom(ctx, tx, reservation, false); err != nil {
		return err
	}
	if s.allowed(true) != nil {
		return ErrForbidden
	}
	_, err := tx.ExecContext(ctx, "INSERT INTO plugin_file_uploads (request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,total_bytes,revision,received_bytes,content_hash,file_extension,logical_path,mime,expected_state,body,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)", c.RequestID, s.installation, s.owner, c.FileID, c.VersionID, c.ObjectID, c.ExpectedRevision, u.total, u.revision, len(u.body), c.ContentHash, c.Extension, c.RelativePath, c.MIME, c.ExpectedState, u.body, u.created)
	return err
}
