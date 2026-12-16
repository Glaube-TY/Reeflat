package storage

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"os"
	"path"
	"sync/atomic"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const MaxFileBytes = 1024 * 1024

type Session struct {
	root                *Root
	owner, installation string
	read, write         bool
	revoked             atomic.Bool
	epoch               *atomic.Uint64
	generation          uint64
	selection           *PluginInstallation
	cursorContext       string
	searchDeclared      bool
	indexBuild          *fileIndexBuild
	fileCollectionProof journalValidation
	fileListTotals      fileListObservation
	fileBranchCoverage  fileBranchCoverage
	recordListTotals    recordListObservation
	configuration       []contract.PluginConfigurationField
	jobDeclaration      *contract.PluginDeclaration
	entitySources       []contract.PluginEntitySource
	entityIntents       []string
	referenceSources    ReferenceSourceFactory
	dataPlan            *ModulePlan
	recordDeclaration   *contract.PluginDeclaration
	dataRead            bool
	dataWrite           bool
	recordParent        *Session
	dialogAllowed       bool
	notificationAllowed bool
}

func (s *Session) RevokeAdmission() { s.revoked.Store(true) }
func (s *Session) Revoke() {
	s.RevokeAdmission()
	// Wait for the current operation before acknowledging revocation.
	s.root.mu.Lock()
	s.root.mu.Unlock()
}
func (s *Session) Capabilities() (read, write bool) {
	return s.allowed(false) == nil, s.allowed(true) == nil
}
func (s *Session) allowed(write bool) error {
	if err := s.Current(); err != nil {
		return err
	}
	if write && !s.write || !write && !s.read {
		return ErrForbidden
	}
	return nil
}

func (s *Session) checkAdmission() error {
	if s.revoked.Load() || s.root.closed.Load() || s.epoch != nil && s.epoch.Load() != s.generation {
		return ErrForbidden
	}
	return nil
}

func (s *Session) Current() error {
	if err := s.checkAdmission(); err != nil {
		return err
	}
	if err := requireOpenStore(s.root.db["core"]); err != nil {
		return err
	}
	return s.currentSelection(context.Background(), s.root.db["core"])
}
func (s *Session) currentSelection(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) error {
	if s.recordParent != nil {
		return s.recordParent.currentSelection(ctx, db)
	}
	if err := s.checkAdmission(); err != nil {
		return err
	}
	if s.selection == nil {
		return nil
	}
	return requireInstallationSelection(ctx, db, s.selection)
}

func requireInstallationSelection(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, selected *PluginInstallation) error {
	var current sql.NullString
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+selected.device, installationPrefix+selected.key).Scan(&current)
	if err != nil || !current.Valid || current.String != string(selected.encoded) {
		return ErrForbidden
	}
	return nil
}

type PutRequest struct {
	RequestID        string  "json:\"requestId\""
	FileID           string  "json:\"fileId\""
	ExpectedRevision int64   "json:\"expectedRevision\""
	RelativePath     *string `json:"path,omitempty"`
	Extension        string  "json:\"extension\""
	Content          []byte  "json:\"content\""
	ExpectedState    *string "json:\"expectedState,omitempty\""
	MIME             *string "json:\"mime,omitempty\""
	presentationPath string
	mobileHome       bool
	initialFileID    string
}
type Outcome struct {
	RequestID string "json:\"requestId\""
	FileID    string "json:\"fileId\""
	Status    string "json:\"status\""
	Revision  int64  "json:\"revision\""
}

type fileWriteResult struct {
	Outcome
	control *fileControl
}

type File struct {
	FileID    string "json:\"fileId\""
	Revision  int64  "json:\"revision\""
	Extension string "json:\"extension\""
	Content   []byte "json:\"content\""
}

func digest(content []byte) string {
	hash := sha256.Sum256(content)
	return hex.EncodeToString(hash[:])
}
func validExtension(extension string) bool {
	return extension == "" || fileExtensionPattern.MatchString(extension)
}
func (s *Session) filePath(id, extension string) string {
	path := "files/" + s.owner + "/" + id
	if extension != "" {
		path += "." + extension
	}
	return path
}

func (s *Session) Get(ctx context.Context, id string) (File, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return File{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return File{}, err
	}
	if !contract.IsID(id) {
		return File{}, errors.New("invalid_argument")
	}
	record, err := s.fileRecord(ctx, s.root.db["state"], "f.file_id=? AND v.revision=f.revision", id)
	if err != nil {
		return File{}, err
	}
	if record.control.ContentDeleted {
		return File{}, ErrNotFound
	}
	location, err := r.presentedPath(ctx, &record.control)
	if err != nil {
		return File{}, err
	}
	content, err := r.read(location, managedProjectionLimit(&record.control))
	if err != nil {
		return File{}, err
	}
	if digest(content) != record.control.ContentHash {
		return File{}, ErrExternal
	}
	if err := s.allowed(false); err != nil {
		return File{}, err
	}
	return File{FileID: id, Revision: record.control.ExpectedRevision + 1, Extension: record.control.Extension, Content: content}, nil
}

func (s *Session) List(ctx context.Context, after string, limit int) ([]File, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	if limit < 1 || limit > 128 || after != "" && !contract.IsID(after) {
		return nil, errors.New("invalid_argument")
	}
	rows, err := r.db["state"].QueryContext(ctx,
		"SELECT file_id,revision,file_extension FROM managed_files f WHERE module_key=? AND deleted_at IS NULL AND file_id>? ORDER BY file_id LIMIT ?",
		s.owner, after, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	files := make([]File, 0)
	for rows.Next() {
		var file File
		if err := rows.Scan(&file.FileID, &file.Revision, &file.Extension); err != nil {
			return nil, err
		}
		if !contract.IsID(file.FileID) || file.Revision < 1 || !validExtension(file.Extension) {
			return nil, ErrIncompatible
		}
		files = append(files, file)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	return files, nil
}

func (s *Session) Put(ctx context.Context, request PutRequest) (Outcome, error) {
	outcome, _, err := s.putRequest(ctx, request)
	return outcome.Outcome, err
}

func (s *Session) putRequest(ctx context.Context, request PutRequest) (fileWriteResult, bool, error) {
	request.Content = bytes.Clone(request.Content)
	if request.Content == nil {
		request.Content = make([]byte, 0)
	}
	if request.ExpectedState != nil {
		state := *request.ExpectedState
		request.ExpectedState = &state
	}
	if request.MIME != nil {
		mime := *request.MIME
		request.MIME = &mime
	}
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return fileWriteResult{}, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	return s.put(ctx, request, nil, false)
}

func (r *Root) ensureManagedObjectDirectory(owner string) error {
	versions := "files/" + owner + "/.reeflat/versions"
	if err := r.check(versions, false); err == nil {
		info, err := r.dir.Lstat(versions)
		if err != nil || !info.IsDir() {
			return ErrUnsafePath
		}
		return nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	for _, directory := range []string{"files/" + owner, "files/" + owner + "/.reeflat", versions} {
		if err := r.ensureDirectory(directory); err != nil {
			return err
		}
		if err := r.check(directory, false); err != nil {
			return err
		}
	}
	return nil
}

func (s *Session) put(ctx context.Context, request PutRequest, reuse *fileControl, deleted bool) (fileWriteResult, bool, error) {
	r := s.root
	if err := s.allowed(true); err != nil {
		return fileWriteResult{}, false, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return fileWriteResult{}, false, err
	}
	if !contract.IsID(request.RequestID) || !contract.IsID(request.FileID) || request.ExpectedRevision < 0 ||
		request.ExpectedRevision >= maxSafeInteger || !validExtension(request.Extension) || int64(len(request.Content)) > managedFileLimit(s.owner, request.Extension) ||
		validateFileState(request.ExpectedState, s.owner) != nil {
		return fileWriteResult{}, false, errors.New("invalid_argument")
	}
	if request.initialFileID != "" && (!request.mobileHome || request.FileID != request.initialFileID || request.ExpectedRevision != 0) {
		return fileWriteResult{}, false, ErrConflict
	}
	retained, err := s.protectedInput(ctx, request.RequestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return fileWriteResult{}, false, err
	}
	if retained != nil {
		if !sameFileInput(retained.control, request, deleted) || reuse != nil && retained.control.ObjectID != reuse.ObjectID {
			return fileWriteResult{}, false, ErrConflict
		}
		if request.initialFileID != "" && retained.control.isMobileHome() {
			current, err := r.mobileHomeFile(ctx)
			if err != nil {
				return fileWriteResult{}, false, err
			}
			if current == "" {
				return s.publishFile(ctx, retained.control, retained.body, nil, "")
			}
			if current != request.FileID {
				return fileWriteResult{}, false, ErrConflict
			}
		}
		outcome, err := s.observe(ctx, request.RequestID, "")
		return outcome, false, err
	}
	priorRequest, err := s.fileRecord(ctx, s.root.db["state"], "v.request_id=?", request.RequestID)
	if err == nil {
		if !sameFileInput(priorRequest.control, request, deleted) || reuse != nil && priorRequest.control.ObjectID != reuse.ObjectID {
			return fileWriteResult{}, false, ErrConflict
		}
		outcome, err := s.observe(ctx, request.RequestID, "")
		return outcome, false, err
	}
	if !errors.Is(err, ErrNotFound) {
		return fileWriteResult{}, false, err
	}
	if err := r.requireConflictFile(ctx, r.db["state"], s.owner, request.FileID); err != nil {
		return fileWriteResult{}, false, err
	}
	control, err := s.newFileControl(ctx, request, reuse, deleted)
	if err != nil {
		return fileWriteResult{}, false, err
	}
	if request.presentationPath != "" {
		if err := s.checkPresentationPath(ctx, request.FileID, request.presentationPath); err != nil {
			return fileWriteResult{}, false, err
		}
	}
	if err := s.protectFileInput(ctx, control, request.Content, reuse != nil); err != nil {
		return fileWriteResult{}, false, err
	}
	return s.publishFile(ctx, control, request.Content, reuse, request.presentationPath)
}

func (s *Session) newFileControl(ctx context.Context, request PutRequest, reuse *fileControl, deleted bool) (fileControl, error) {
	versionID, err := contract.NewID()
	if err != nil {
		return fileControl{}, err
	}
	objectID := ""
	if reuse != nil {
		objectID = reuse.ObjectID
	} else {
		objectID, err = contract.NewID()
		if err != nil {
			return fileControl{}, err
		}
	}
	control := fileControl{ModuleKey: s.owner, FileID: request.FileID, VersionID: versionID, ObjectID: objectID,
		RequestID: request.RequestID, ContentHash: digest(request.Content), Extension: request.Extension,
		ExpectedRevision: request.ExpectedRevision, Size: int64(len(request.Content)), ExpectedState: request.ExpectedState, MIME: request.MIME, ContentDeleted: deleted}
	if request.RelativePath != nil {
		control.RelativePath = *request.RelativePath
	} else {
		existing, findErr := s.fileRecord(ctx, s.root.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
		if findErr != nil && !errors.Is(findErr, ErrNotFound) {
			return fileControl{}, findErr
		}
		if existing != nil {
			control.RelativePath = existing.control.RelativePath
		}
	}
	if control.isMobileHome() {
		if !request.mobileHome || control.RelativePath != mobileHomePath || control.Extension != "json" || deleted || reuse != nil {
			return fileControl{}, ErrForbidden
		}
		if _, err := decodeMobileHomeDocument(request.Content); err != nil {
			return fileControl{}, err
		}
	}
	if err := control.validate(); err != nil {
		return fileControl{}, err
	}
	return control, nil
}

func (s *Session) publishFile(ctx context.Context, control fileControl, body []byte, reuse *fileControl, presentationPath string) (fileWriteResult, bool, error) {
	r := s.root
	request := PutRequest{RequestID: control.RequestID, FileID: control.FileID, ExpectedRevision: control.ExpectedRevision, Extension: control.Extension, Content: body, ExpectedState: control.ExpectedState, MIME: control.MIME, RelativePath: &control.RelativePath}
	objectID, deleted := control.ObjectID, control.ContentDeleted
	unknown := fileWriteResult{Outcome: Outcome{RequestID: request.RequestID, FileID: request.FileID, Status: "unknown"}}
	fail := func(stage string) bool { return r.fail != nil && r.fail(stage) != nil }
	if fail("input-protected") {
		return unknown, false, ErrUnknown
	}
	current, err := s.fileRecord(ctx, s.root.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return unknown, false, errors.Join(ErrUnknown, err)
	}
	currentRevision, oldHash := int64(0), ""
	if current != nil {
		currentRevision, oldHash = current.control.ExpectedRevision+1, current.control.ContentHash
	}
	if currentRevision != request.ExpectedRevision || current != nil && (current.control.Extension != request.Extension || current.control.RelativePath != control.RelativePath) {
		unknown.Status = "conflict"
		return unknown, false, ErrConflict
	}
	location, err := r.presentedPath(ctx, &control)
	if err != nil {
		return unknown, false, errors.Join(ErrUnknown, err)
	}
	if current != nil && !current.control.ContentDeleted {
		bytes, err := r.read(location, managedProjectionLimit(&current.control))
		if err != nil {
			return unknown, false, errors.Join(ErrUnknown, err)
		}
		if digest(bytes) != oldHash {
			unknown.Status = "conflict"
			return unknown, false, ErrExternal
		}
	} else if _, err := r.dir.Lstat(location); err == nil {
		unknown.Status = "conflict"
		return unknown, false, ErrExternal
	} else if !errors.Is(err, os.ErrNotExist) {
		return unknown, false, errors.Join(ErrUnknown, err)
	}
	if err := r.ensureManagedObjectDirectory(s.owner); err != nil {
		return unknown, false, errors.Join(ErrUnknown, err)
	}
	if reuse == nil {
		objectPath := "files/" + objectRelativePath(s.owner, objectID)
		if err := r.exclusiveWrite(objectPath, request.Content); err != nil {
			if !control.isMobileHome() || control.ExpectedRevision != 0 || !errors.Is(err, os.ErrExist) {
				return unknown, false, ErrUnknown
			}
			if _, err := r.fileObjectBytes(&control); err != nil {
				return unknown, false, errors.Join(ErrUnknown, err)
			}
			if err := r.synchronizeDirectory(path.Dir(objectPath)); err != nil {
				return unknown, false, errors.Join(ErrUnknown, err)
			}
		}
	} else if current == nil || current.control.ObjectID != reuse.ObjectID ||
		current.control.ContentHash != control.ContentHash || current.control.Size != control.Size ||
		!sameText(current.control.MIME, control.MIME) || current.control.ContentDeleted == deleted {
		return unknown, false, errors.Join(ErrUnknown, ErrIncompatible)
	}
	if fail("object-durable") {
		return unknown, false, ErrUnknown
	}
	if err := s.commitFile(ctx, control, current); err != nil {
		if errors.Is(err, ErrConflict) {
			unknown.Status = "conflict"
			return unknown, false, ErrConflict
		}
		return unknown, false, errors.Join(ErrUnknown, err)
	}
	if fail("state-committed") || s.allowed(true) != nil {
		return unknown, false, ErrUnknown
	}
	outcome, err := s.observe(ctx, request.RequestID, presentationPath)
	return outcome, err == nil && outcome.Status == "committed", err
}

func sameFileInput(control fileControl, request PutRequest, deleted bool) bool {
	return control.FileID == request.FileID && control.RequestID == request.RequestID &&
		control.ExpectedRevision == request.ExpectedRevision && control.Extension == request.Extension &&
		(request.RelativePath == nil || control.RelativePath == *request.RelativePath) &&
		control.ContentHash == digest(request.Content) && control.Size == int64(len(request.Content)) &&
		control.ContentDeleted == deleted && sameText(control.MIME, request.MIME) && sameText(control.ExpectedState, request.ExpectedState)
}
func sameText(a, b *string) bool { return a == nil && b == nil || a != nil && b != nil && *a == *b }

func (s *Session) Observe(ctx context.Context, requestID string) (Outcome, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(true); err != nil {
		return Outcome{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return Outcome{}, err
	}
	if !contract.IsID(requestID) {
		return Outcome{}, errors.New("invalid_argument")
	}
	result, err := s.observe(ctx, requestID, "")
	return result.Outcome, err
}

func (s *Session) observe(ctx context.Context, requestID, presentationPath string) (fileWriteResult, error) {
	r := s.root
	out := fileWriteResult{Outcome: Outcome{RequestID: requestID, Status: "unknown"}}
	retained, err := s.protectedInput(ctx, requestID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return out, err
	}
	if retained != nil {
		out.FileID = retained.control.FileID
	}
	record, err := s.fileRecord(ctx, r.db["state"], "v.request_id=?", requestID)
	conflicted := false
	if errors.Is(err, ErrNotFound) {
		if retained == nil {
			return out, ErrNotFound
		}
		return out, ErrUnknown
	}
	if err != nil {
		return out, errors.Join(ErrUnknown, err)
	}
	control := record.control
	out.FileID, out.Revision = control.FileID, control.ExpectedRevision+1
	if retained != nil {
		want, _ := control.digest()
		got, _ := retained.control.digest()
		if want != got {
			return out, ErrUnknown
		}
	}
	if record.archived {
		_, err := r.managedFileRecord(ctx, r.db["state"], s.owner, "f.file_id=? AND v.revision=f.revision", control.FileID)
		if err != nil || retained != nil {
			return out, errors.Join(ErrUnknown, err)
		}
		out.Status, out.control = "committed", &control
		return out, nil
	}
	content, err := r.fileObjectBytes(&control)
	if err != nil {
		return out, ErrUnknown
	}
	var latest *fileRecord
	if !conflicted {
		latest, err = r.managedFileRecord(ctx, r.db["state"], s.owner, "f.file_id=? AND v.revision=f.revision", control.FileID)
		if err != nil {
			return out, ErrUnknown
		}
	}
	if latest != nil && latest.control.VersionID == control.VersionID {
		var previous *fileControl
		if record.previous != nil {
			prior, err := s.fileRecord(ctx, s.root.db["state"], "v.version_id=?", *record.previous)
			if errors.Is(err, ErrNotFound) && retained == nil {
				projection, projectionErr := s.projection(ctx, control.FileID)
				if projectionErr != nil || projection == nil || projection.phase != "ready" || !sameFileControl(projection.baseline, &control) {
					return out, errors.Join(ErrUnknown, projectionErr)
				}
			} else if err != nil {
				return out, ErrUnknown
			} else {
				previous = &prior.control
			}
		}
		if err := s.materialize(ctx, control, previous, content, presentationPath); err != nil {
			return out, errors.Join(ErrUnknown, err)
		}
	}
	if s.allowed(true) != nil {
		return out, ErrUnknown
	}
	// Release only after the original version and immutable object were verified.
	if retained != nil {
		if err := requireOpenStore(r.db["runtime"]); err != nil {
			return out, ErrUnknown
		}
		if _, err := r.db["runtime"].ExecContext(ctx,
			"DELETE FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key=?",
			requestID, s.installation, s.owner); err != nil {
			return out, ErrUnknown
		}
	}
	if latest != nil && latest.control.VersionID == control.VersionID && record.previous != nil {
		if err := r.retireFileHistory(ctx, control.FileID, control.ModuleKey); err != nil {
			return out, errors.Join(ErrUnknown, err)
		}
	}
	out.Status = "committed"
	out.control = &control
	return out, nil
}
