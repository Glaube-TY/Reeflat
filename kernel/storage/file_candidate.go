package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileCandidateRequest struct {
	FileID    string `json:"fileId"`
	RequestID string `json:"requestId"`
}
type FileMaterializeRequest struct {
	FileID    string `json:"fileId"`
	Revision  int64  `json:"revision"`
	Path      string `json:"path,omitempty"`
	CheckOnly bool   `json:"checkOnly,omitempty"`
}

func (s *Session) CaptureFileCandidate(ctx context.Context, request FileCandidateRequest) (_ map[string]any, resultErr error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	retained := false
	defer func() {
		if retained && resultErr != nil {
			resultErr = errors.Join(ErrUnknown, resultErr)
		}
	}()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	if !contract.IsID(request.FileID) || !contract.IsID(request.RequestID) {
		return nil, errors.New("invalid_argument")
	}
	if _, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID); err != nil {
		return nil, err
	}
	projection, err := s.projection(ctx, request.FileID)
	if err != nil {
		return nil, err
	}
	if projection == nil || projection.phase != "ready" || projection.baseline == nil {
		return nil, ErrConflict
	}
	base := projection.baseline
	work := s.presentationWork(ctx, nil)
	if _, err := work.bytesFor(base); err != nil {
		return nil, err
	}
	if err := s.requireFreshFileRequest(ctx, request.RequestID); err != nil {
		return nil, err
	}
	// Capture only this known leaf through the same no-follow held namespace as publication.
	location, err := r.presentedPath(ctx, base)
	if err != nil {
		return nil, err
	}
	directory, err := pinDirectory(filepath.Dir(filepath.Join(r.path, filepath.FromSlash(location))), false)
	if errors.Is(err, os.ErrNotExist) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, directory.close()) }()
	handle, err := directory.openFile(filepath.Base(location), false, false)
	if errors.Is(err, os.ErrNotExist) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, handle.close()) }()
	if handle.identity.Size() > MaxFileBytes {
		return nil, ErrBodyTooLarge
	}
	if r.fail != nil {
		if err := r.fail("candidate-opened"); err != nil {
			return nil, err
		}
	}
	body, err := handle.read(MaxFileBytes)
	if err != nil {
		return nil, err
	}
	if s.allowed(false) != nil || s.allowed(true) != nil {
		return nil, ErrForbidden
	}
	version, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	object, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	c := *base
	c.RequestID, c.VersionID, c.ObjectID = request.RequestID, version, object
	c.ExpectedRevision, c.ExpectedState, c.ContentDeleted = base.ExpectedRevision+1, nil, false
	c.Size, c.ContentHash = int64(len(body)), digest(body)
	if c.validate() != nil {
		return nil, errors.New("invalid_argument")
	}
	revision := int64(0)
	if len(body) > 0 {
		revision = 1
	}
	u := &fileUpload{protectedFileInput{c, body}, s.installation, int64(len(body)), revision, time.Now().Unix()}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if err := s.insertFileUpload(ctx, tx, u); err != nil {
		return nil, err
	}
	if s.allowed(false) != nil || s.allowed(true) != nil {
		return nil, ErrForbidden
	}
	if err := handle.verify(); err != nil {
		return nil, err
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	retained = true
	if s.allowed(false) != nil {
		return nil, ErrUnknown
	}
	value := u.progress()
	value["contentHash"] = c.ContentHash
	return value, s.uploadBarrier("candidate-captured")
}
func (s *Session) MaterializeFile(ctx context.Context, request FileMaterializeRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if !contract.IsID(request.FileID) || request.Revision < 0 || request.Revision == 0 && !request.CheckOnly || request.Revision >= maxSafeInteger || request.Path != "" && !validDataPath(request.Path) || request.CheckOnly && request.Path == "" {
		return nil, errors.New("invalid_argument")
	}
	record, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
	if request.CheckOnly {
		if err != nil && !(request.Revision == 0 && errors.Is(err, ErrNotFound)) {
			return nil, err
		}
		if record != nil && record.control.ExpectedRevision+1 != request.Revision {
			return nil, ErrConflict
		}
		if err := s.checkPresentationPath(ctx, request.FileID, request.Path); err != nil {
			return nil, err
		}
		return map[string]any{"status": "available", "fileId": request.FileID, "revision": request.Revision}, nil
	}
	if err != nil {
		return nil, err
	}
	if record.control.ExpectedRevision+1 != request.Revision {
		return nil, ErrConflict
	}
	c := record.control
	work := s.presentationWork(ctx, nil)
	content, err := work.bytesFor(&c)
	if err != nil {
		return nil, err
	}
	if err := s.materialize(ctx, c, nil, content, ""); err != nil {
		if errors.Is(err, ErrExternal) || errors.Is(err, ErrConflict) {
			return nil, ErrConflict
		}
		return nil, errors.Join(ErrUnknown, err)
	}
	if request.Path != "" {
		if err := s.relocateFile(ctx, c, request.Path); err != nil {
			return nil, errors.Join(ErrUnknown, err)
		}
	}
	return map[string]any{"status": "ready", "fileId": c.FileID, "revision": request.Revision, "versionId": c.VersionID}, nil
}
