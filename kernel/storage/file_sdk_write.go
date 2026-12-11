package storage

import (
	"context"
	"encoding/base64"
	"errors"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileWriteRequest struct {
	PresentationPath string  `json:"presentationPath,omitempty"`
	FileID           string  `json:"fileId"`
	RequestID        string  `json:"requestId"`
	ExpectedRevision int64   `json:"expectedRevision"`
	FileExtension    *string `json:"fileExtension,omitempty"`
	RelativePath     *string `json:"path,omitempty"`
	MIME             *string `json:"mime,omitempty"`
	ExpectedState    *string `json:"expectedState,omitempty"`
	Text             *string `json:"text,omitempty"`
	ContentBase64    *string `json:"contentBase64,omitempty"`
}
type FileMutationRequest struct {
	FileID           string  `json:"fileId"`
	RequestID        string  `json:"requestId"`
	ExpectedRevision int64   `json:"expectedRevision"`
	ExpectedState    *string `json:"expectedState,omitempty"`
}

func (s *Session) WriteFile(ctx context.Context, request FileWriteRequest) (map[string]any, bool, error) {
	if request.RelativePath != nil {
		path, err := s.DataPath(*request.RelativePath)
		if err != nil {
			return nil, false, err
		}
		request.RelativePath = &path
	}
	if request.PresentationPath != "" && (request.ExpectedRevision != 0 || !validDataPath(request.PresentationPath)) {
		return nil, false, errors.New("invalid_argument")
	}
	content, err := decodeFileFrame(request.Text, request.ContentBase64)
	if err != nil {
		return nil, false, err
	}
	extension := "txt"
	if request.FileExtension != nil {
		extension = *request.FileExtension
	}
	outcome, changed, err := s.putRequest(ctx, PutRequest{RequestID: request.RequestID, FileID: request.FileID, ExpectedRevision: request.ExpectedRevision,
		RelativePath: request.RelativePath, Extension: extension, Content: content, MIME: request.MIME, ExpectedState: request.ExpectedState, presentationPath: request.PresentationPath})
	if errors.Is(err, errFileControl) {
		err = errors.New("invalid_argument")
	}
	return s.completeFileWrite(ctx, request.RequestID, outcome, changed, err)
}
func (s *Session) completeFileWrite(ctx context.Context, requestID string, outcome fileWriteResult, changed bool, writeErr error) (map[string]any, bool, error) {
	if writeErr != nil {
		return nil, false, writeErr
	}
	if changed && outcome.control != nil {
		return committedFileWrite(outcome.control), true, nil
	}
	result, err := s.FileWriteOutcome(ctx, requestID)
	if err != nil {
		return nil, false, errors.Join(ErrUnknown, err)
	}
	if result["status"] != "committed" {
		return result, false, ErrUnknown
	}
	return result, changed, nil
}
func (s *Session) MutateFile(ctx context.Context, request FileMutationRequest, deleted bool) (map[string]any, bool, error) {
	if request.ExpectedState != nil {
		state := *request.ExpectedState
		request.ExpectedState = &state
	}
	outcome, changed, err := s.mutateFile(ctx, request, deleted)
	return s.completeFileWrite(ctx, request.RequestID, outcome, changed, err)
}
func (s *Session) mutateFile(ctx context.Context, request FileMutationRequest, deleted bool) (fileWriteResult, bool, error) {
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return fileWriteResult{}, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(true); err != nil {
		return fileWriteResult{}, false, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return fileWriteResult{}, false, err
	}
	if !contract.IsID(request.FileID) || !contract.IsID(request.RequestID) || request.ExpectedRevision < 1 ||
		request.ExpectedRevision >= maxSafeInteger || validateFileState(request.ExpectedState, s.owner) != nil {
		return fileWriteResult{}, false, errors.New("invalid_argument")
	}
	if previousRequest, err := s.fileRecord(ctx, r.db["state"], "v.request_id=?", request.RequestID); err == nil {
		c := previousRequest.control
		if c.FileID != request.FileID || c.ExpectedRevision != request.ExpectedRevision || c.ContentDeleted != deleted ||
			!sameText(c.ExpectedState, request.ExpectedState) || previousRequest.previous == nil {
			return fileWriteResult{}, false, ErrConflict
		}
		previousObject, err := r.priorCommittedFileObject(ctx, s.owner, *previousRequest.previous)
		if err != nil {
			return fileWriteResult{}, false, err
		}
		if previousObject != c.ObjectID {
			return fileWriteResult{}, false, ErrConflict
		}
		outcome, err := s.observe(ctx, request.RequestID, "")
		return outcome, false, err
	} else if !errors.Is(err, ErrNotFound) {
		return fileWriteResult{}, false, err
	}
	original, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
	if err != nil {
		return fileWriteResult{}, false, err
	}
	c := original.control
	if c.ContentDeleted == deleted || c.ExpectedRevision+1 != request.ExpectedRevision {
		return fileWriteResult{}, false, ErrConflict
	}
	content, err := r.fileObjectBytes(&c)
	if err != nil {
		return fileWriteResult{}, false, errors.Join(ErrIncompatible, err)
	}
	return s.put(ctx, PutRequest{RequestID: request.RequestID, FileID: request.FileID, ExpectedRevision: request.ExpectedRevision,
		Extension: c.Extension, MIME: c.MIME, ExpectedState: request.ExpectedState, Content: content}, &c, deleted)
}
func (s *Session) FileWriteOutcome(ctx context.Context, requestID string) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	return s.fileWriteOutcome(ctx, requestID)
}
func (s *Session) fileWriteOutcome(ctx context.Context, requestID string) (map[string]any, error) {
	r := s.root
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	if !contract.IsID(requestID) {
		return nil, errors.New("invalid_argument")
	}
	observed, err := s.observe(ctx, requestID, "")
	if err != nil && !errors.Is(err, ErrUnknown) && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	if c := observed.control; c != nil {
		result := committedFileWrite(c)
		var conflicted bool
		if err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sync_entity_clock WHERE domain='platform' AND type='managed-file' AND entity_id=? AND json_array_length(CAST(conflicts AS TEXT))>0)", c.FileID).Scan(&conflicted); err != nil {
			return nil, errors.Join(ErrUnknown, err)
		}
		if conflicted {
			result["conflicted"] = true
		}
		return result, nil
	}
	result := map[string]any{"status": "unknown", "requestId": requestID}
	retained, err := s.protectedInput(ctx, requestID)
	if errors.Is(err, ErrNotFound) {
		return result, nil
	}
	if err != nil {
		return nil, err
	}
	c := retained.control
	result["path"] = fileDataPath(&c)
	result["fileId"], result["contentSize"], result["expectedRevision"] = c.FileID, c.Size, c.ExpectedRevision
	result["fileExtension"], result["mime"], result["deleted"] = c.Extension, c.MIME, c.ContentDeleted
	if c.ExpectedState != nil {
		result["expectedState"] = *c.ExpectedState
	}
	if c.Size <= MaxFileFrameBytes && s.allowed(false) == nil {
		result["contentBase64"] = base64.StdEncoding.EncodeToString(retained.body)
	}
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	return result, nil
}

func committedFileWrite(c *fileControl) map[string]any {
	result := map[string]any{"status": "committed", "fileId": c.FileID, "versionId": c.VersionID, "requestId": c.RequestID,
		"revision": c.ExpectedRevision + 1, "path": fileDataPath(c), "fileExtension": c.Extension, "mime": c.MIME, "contentHash": c.ContentHash, "size": c.Size, "deleted": c.ContentDeleted}
	if c.ExpectedState != nil {
		result["expectedState"] = *c.ExpectedState
	}
	return result
}

// ReconcileFileWrite never resends input; it durably fences obsolete requests which have no admitted input.
func (s *Session) ReconcileFileWrite(ctx context.Context, request FileMutationRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	if !contract.IsID(request.FileID) || !contract.IsID(request.RequestID) || request.ExpectedRevision < 0 || request.ExpectedRevision >= maxSafeInteger || request.ExpectedState != nil {
		return nil, errors.New("invalid_argument")
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	result, err := s.fileWriteOutcome(ctx, request.RequestID)
	if err != nil {
		return nil, err
	}
	if result["status"] == "superseded" {
		if result["fileId"] != request.FileID || result["expectedRevision"] != request.ExpectedRevision {
			return nil, ErrConflict
		}
		return result, nil
	}
	if result["status"] == "committed" {
		if result["fileId"] != request.FileID || result["revision"] != request.ExpectedRevision+1 {
			return nil, ErrConflict
		}
		return result, nil
	}
	if id, known := result["fileId"]; known && (id != request.FileID || result["expectedRevision"] != request.ExpectedRevision) {
		return nil, ErrConflict
	}
	upload, err := s.upload(ctx, r.db["runtime"], request.RequestID)
	if err == nil && (upload.control.FileID != request.FileID || upload.control.ExpectedRevision != request.ExpectedRevision) {
		return nil, ErrConflict
	}
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	fence, err := s.fileRequestFence(ctx, request.RequestID)
	if err != nil {
		return nil, err
	}
	if fence != nil {
		if fence.FileID != request.FileID || fence.ExpectedRevision != request.ExpectedRevision {
			return nil, ErrConflict
		}
		return map[string]any{"status": "superseded", "requestId": request.RequestID, "fileId": request.FileID, "expectedRevision": request.ExpectedRevision, "currentRevision": fence.ObservedRevision}, nil
	}
	current, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
	if errors.Is(err, ErrNotFound) {
		return map[string]any{"status": "unknown", "requestId": request.RequestID}, nil
	}
	if err != nil {
		return nil, err
	}
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	revision := current.control.ExpectedRevision + 1
	if revision > request.ExpectedRevision {
		fence, err := s.fenceFileRequest(ctx, request, current.control)
		if err != nil {
			return nil, err
		}
		if fence != nil {
			return map[string]any{"status": "superseded", "requestId": request.RequestID, "fileId": request.FileID, "expectedRevision": request.ExpectedRevision, "currentRevision": fence.ObservedRevision}, nil
		}
	}
	return map[string]any{"status": "unknown", "requestId": request.RequestID}, nil
}

func (s *Session) PendingFileWrites(ctx context.Context) ([]string, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	return s.pendingFileWritesLocked(ctx)
}

func (s *Session) pendingFileWritesLocked(ctx context.Context) ([]string, error) {
	r := s.root
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	if err := requireOpenStore(r.db["runtime"]); err != nil {
		return nil, err
	}
	if err := validateFileInputBudget(r.db["runtime"]); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT request_id,created_at FROM plugin_file_write_intents WHERE installation_id=? AND module_key=? UNION ALL SELECT request_id,created_at FROM plugin_file_uploads WHERE installation_id=? AND module_key=? ORDER BY created_at,request_id LIMIT 129", s.installation, s.owner, s.installation, s.owner)
	if err != nil {
		return nil, err
	}
	if len(rows) > 128 {
		return nil, ErrIncompatible
	}
	result := make([]string, 0, len(rows))
	for _, raw := range rows {
		id, ok := raw.(map[string]any)["request_id"].(string)
		if !ok || !contract.IsID(id) {
			return nil, ErrIncompatible
		}
		result = append(result, id)
	}
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	return result, nil
}

func decodeFileFrame(text, encoded *string) ([]byte, error) {
	if (text == nil) == (encoded == nil) {
		return nil, errors.New("invalid_argument")
	}
	var content []byte
	if text != nil {
		if !utf8.ValidString(*text) {
			return nil, errors.New("invalid_argument")
		}
		if len(*text) > MaxFileFrameBytes {
			return nil, ErrBodyTooLarge
		}
		content = []byte(*text)
	} else {
		if len(*encoded) > base64.StdEncoding.EncodedLen(MaxFileFrameBytes) {
			return nil, ErrBodyTooLarge
		}
		var err error
		content, err = base64.StdEncoding.Strict().DecodeString(*encoded)
		if err != nil || base64.StdEncoding.EncodeToString(content) != *encoded {
			return nil, errors.New("invalid_argument")
		}
		if len(content) > MaxFileFrameBytes {
			return nil, ErrBodyTooLarge
		}
	}
	return content, nil
}
