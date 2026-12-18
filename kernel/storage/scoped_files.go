package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type ExternalFileGrant struct {
	ID             string                  `json:"id"`
	InstallationID string                  `json:"installationId"`
	Directory      platform.DirectoryGrant `json:"directory"`
	Write          bool                    `json:"write"`
}

func (s *Session) ExternalFileGrants(ctx context.Context) ([]ExternalFileGrant, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	return s.externalFileGrants(ctx)
}
func (s *Session) externalFileGrants(ctx context.Context) ([]ExternalFileGrant, error) {
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, s.root.db["core"], "SELECT setting_key,value_json FROM app_settings WHERE scope=? ORDER BY setting_key LIMIT 17", "external-files:"+s.owner)
	if err != nil {
		return nil, err
	}
	if len(rows) > 16 {
		return nil, ErrIncompatible
	}
	grants := []ExternalFileGrant{}
	for _, row := range rows {
		body, ok := row.(map[string]any)["value_json"].(string)
		var grant ExternalFileGrant
		if !ok || len(body) > 16384 || contract.Decode([]byte(body), &grant) != nil || !contract.IsID(grant.ID) || grant.ID != row.(map[string]any)["setting_key"] || grant.ID != grant.Directory.AuthorizationID || !platform.ValidDirectoryGrant(grant.Directory) {
			return nil, ErrIncompatible
		}
		if grant.InstallationID == s.installation {
			grants = append(grants, grant)
		}
	}
	return grants, nil
}
func (s *Session) SetExternalFileGrant(ctx context.Context, directory platform.DirectoryGrant, write bool, replace string) (ExternalFileGrant, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.allowed(true) != nil || s.allowed(false) != nil {
		return ExternalFileGrant{}, ErrForbidden
	}
	inspected, err := InspectResourceDirectory(ctx, directory.Path, []string{r.path})
	if err != nil {
		return ExternalFileGrant{}, err
	}
	if !platform.ValidDirectoryGrant(directory) || inspected.Options.Identity != directory.Options.Identity {
		return ExternalFileGrant{}, ErrForbidden
	}
	if _, err := s.externalFileGrants(ctx); err != nil {
		return ExternalFileGrant{}, err
	}
	id, err := contract.NewID()
	if err != nil {
		return ExternalFileGrant{}, err
	}
	directory.AuthorizationID = id
	grant := ExternalFileGrant{id, s.installation, directory, write}
	body, err := json.Marshal(grant)
	if err != nil {
		return ExternalFileGrant{}, err
	}
	scope := "external-files:" + s.owner
	if replace != "" {
		if !contract.IsID(replace) {
			return ExternalFileGrant{}, ErrForbidden
		}
		result, err := r.db["core"].ExecContext(ctx, "UPDATE app_settings SET setting_key=?,value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=? AND json_extract(value_json,'$.write')=?", id, string(body), time.Now().Unix(), scope, replace, s.installation, write)
		if err != nil {
			return ExternalFileGrant{}, err
		}
		if count, err := result.RowsAffected(); err != nil || count != 1 {
			return ExternalFileGrant{}, ErrConflict
		}
		return grant, nil
	}
	result, err := r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE (SELECT count(*) FROM app_settings WHERE scope=?)<16", scope, id, string(body), time.Now().Unix(), scope)
	if err != nil {
		return ExternalFileGrant{}, err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return ExternalFileGrant{}, errors.New("grant_limit")
	}
	return grant, nil
}
func (s *Session) RevokeExternalFileGrant(ctx context.Context, id string) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.allowed(true) != nil || !contract.IsID(id) {
		return ErrForbidden
	}
	_, err := r.db["core"].ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=?", "external-files:"+s.owner, id, s.installation)
	return err
}

type ScopedFileReadRequest struct {
	Path         string  `json:"path"`
	Scope        string  `json:"scope"`
	Encoding     string  `json:"encoding,omitempty"`
	Offset       int64   `json:"offset,omitempty"`
	ExpectedHash *string `json:"expectedHash,omitempty"`
}
type ScopedFileBeginRequest struct {
	Path         string  `json:"path"`
	Scope        string  `json:"scope"`
	RequestID    string  `json:"requestId"`
	ExpectedHash *string `json:"expectedHash"`
	TotalBytes   int64   `json:"totalBytes"`
	Delete       bool    `json:"delete,omitempty"`
}
type scopedFileRequest struct {
	ScopedFileBeginRequest
	Installation string
	Body         []byte
	Revision     int64
	Phase        string
}

func (s *Session) scopedParent(ctx context.Context, value, scope string, write bool) (*directoryPin, string, error) {
	if err := s.allowed(write); err != nil {
		return nil, "", err
	}
	if write && contract.IsReadOnly(ctx) {
		return nil, "", ErrForbidden
	}
	if scope == "device" {
		if !validDataPath(value) {
			return nil, "", errors.New("invalid_argument")
		}
		rel := "files/" + s.owner + "/.local/" + value
		parts := strings.Split(filepath.ToSlash(filepath.Dir(rel)), "/")
		for i := 2; i <= len(parts); i++ {
			name := strings.Join(parts[:i], "/")
			if write {
				if err := s.root.ensureDirectory(name); err != nil {
					return nil, "", err
				}
			} else if err := s.root.check(name, false); err != nil {
				return nil, "", err
			}
		}
		if write {
			if err := s.root.markDeviceLocal("files/" + s.owner + "/.local"); err != nil {
				return nil, "", err
			}
		}
		parent, err := pinDirectory(filepath.Join(s.root.path, filepath.FromSlash(filepath.Dir(rel))), write)
		return parent, filepath.Base(value), err
	}
	if scope != "external" || !filepath.IsAbs(value) {
		return nil, "", errors.New("invalid_argument")
	}
	grants, err := s.externalFileGrants(ctx)
	if err != nil {
		return nil, "", err
	}
	for _, grant := range grants {
		rel, err := filepath.Rel(grant.Directory.Path, value)
		if err != nil || !platform.ResourceEntryKey(filepath.ToSlash(rel)) || write && !grant.Write {
			continue
		}
		for current := filepath.Dir(value); ; current = filepath.Dir(current) {
			if _, err := os.Lstat(filepath.Join(current, "reeflat.json")); err == nil {
				return nil, "", ErrForbidden
			}
			if filepath.Dir(current) == current {
				break
			}
		}
		parent := filepath.ToSlash(filepath.Dir(rel))
		if parent == "." {
			parent = ""
		}
		pin, err := pinResourceDirectoryMode(ctx, grant.Directory, parent, []string{s.root.path}, write)
		return pin, filepath.Base(rel), err
	}
	return nil, "", ErrForbidden
}
func (s *Session) ReadScopedFile(ctx context.Context, request ScopedFileReadRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if request.Offset < 0 || request.Encoding != "" && request.Encoding != "utf8" && request.Encoding != "base64" {
		return nil, errors.New("invalid_argument")
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	var pending int
	if err := r.db["runtime"].QueryRowContext(ctx, "SELECT count(*) FROM plugin_scoped_file_requests WHERE installation_id=? AND module_key=? AND path=? AND scope=? AND phase='prepared'", s.installation, s.owner, request.Path, request.Scope).Scan(&pending); err != nil {
		return nil, err
	}
	if pending != 0 {
		return nil, ErrUnknown
	}
	parent, leaf, err := s.scopedParent(ctx, request.Path, request.Scope, false)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	defer parent.close()
	file, err := parent.openFile(leaf, false, false)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	defer file.close()
	body, err := file.read(MaxFileBytes)
	if err != nil {
		return nil, err
	}
	hash := digest(body)
	if request.ExpectedHash != nil && *request.ExpectedHash != hash {
		return nil, ErrExternal
	}
	if request.Offset > int64(len(body)) {
		return nil, errors.New("invalid_argument")
	}
	end := min(int64(len(body)), request.Offset+MaxFileFrameBytes)
	if request.Encoding != "base64" {
		if !utf8.Valid(body) || request.Offset < int64(len(body)) && !utf8.RuneStart(body[request.Offset]) {
			return nil, errors.New("invalid_argument")
		}
		for end < int64(len(body)) && !utf8.RuneStart(body[end]) {
			end--
		}
	}
	var next any
	if end < int64(len(body)) {
		next = end
	}
	result := map[string]any{"path": request.Path, "scope": request.Scope, "contentHash": hash, "size": len(body), "offset": request.Offset, "nextOffset": next}
	if request.Encoding == "base64" {
		result["contentBase64"] = base64.StdEncoding.EncodeToString(body[request.Offset:end])
	} else {
		result["text"] = string(body[request.Offset:end])
	}
	return result, nil
}
func (s *Session) scopedRequest(ctx context.Context, id string) (*scopedFileRequest, error) {
	var value scopedFileRequest
	var expected sql.NullString
	var deleting int
	err := s.root.db["runtime"].QueryRowContext(ctx, "SELECT request_id,path,scope,expected_hash,total_bytes,deleting,body,revision,phase FROM plugin_scoped_file_requests WHERE request_id=? AND installation_id=? AND module_key=?", id, s.installation, s.owner).Scan(&value.RequestID, &value.Path, &value.Scope, &expected, &value.TotalBytes, &deleting, &value.Body, &value.Revision, &value.Phase)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, err
	}
	if expected.Valid {
		value.ExpectedHash = &expected.String
	}
	value.Delete = deleting != 0
	if !contract.IsID(value.RequestID) || value.TotalBytes < 0 || value.TotalBytes > MaxFileBytes || int64(len(value.Body)) > value.TotalBytes || value.Revision < 0 || value.Phase != "uploading" && value.Phase != "prepared" && value.Phase != "committed" {
		return nil, ErrIncompatible
	}
	return &value, nil
}
func scopedProgress(value *scopedFileRequest) map[string]any {
	return map[string]any{"requestId": value.RequestID, "path": value.Path, "scope": value.Scope, "revision": value.Revision, "receivedBytes": len(value.Body), "totalBytes": value.TotalBytes, "contentHash": digest(value.Body), "deleted": value.Delete, "status": map[string]string{"uploading": "uploading", "prepared": "unknown", "committed": "committed"}[value.Phase]}
}
func (s *Session) BeginScopedFile(ctx context.Context, request ScopedFileBeginRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !contract.IsID(request.RequestID) || request.TotalBytes < 0 || request.TotalBytes > MaxFileBytes || request.Delete && request.TotalBytes != 0 || request.ExpectedHash != nil && !bareHashPattern.MatchString(*request.ExpectedHash) {
		return nil, errors.New("invalid_argument")
	}
	parent, _, err := s.scopedParent(ctx, request.Path, request.Scope, true)
	if err != nil {
		return nil, err
	}
	defer parent.close()
	if previous, err := s.scopedRequest(ctx, request.RequestID); err == nil {
		if previous.Path != request.Path || previous.Scope != request.Scope || !sameText(previous.ExpectedHash, request.ExpectedHash) || previous.TotalBytes != request.TotalBytes || previous.Delete != request.Delete {
			return nil, ErrConflict
		}
		return scopedProgress(previous), nil
	} else if !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	var count, total, own int64
	if err := r.db["runtime"].QueryRowContext(ctx, "SELECT count(*),coalesce(sum(total_bytes),0),coalesce(sum(installation_id=?),0) FROM plugin_scoped_file_requests", s.installation).Scan(&count, &total, &own); err != nil {
		return nil, err
	}
	if count >= 4096 || total+request.TotalBytes > 40*1024*1024 || own >= 128 {
		return nil, errors.New("protected_input_quota_exceeded")
	}
	_, err = r.db["runtime"].ExecContext(ctx, "INSERT INTO plugin_scoped_file_requests(request_id,installation_id,module_key,path,scope,expected_hash,total_bytes,deleting,body,revision,phase,created_at) VALUES(?,?,?,?,?,?,?,?,?,0,'uploading',?)", request.RequestID, s.installation, s.owner, request.Path, request.Scope, request.ExpectedHash, request.TotalBytes, request.Delete, []byte{}, time.Now().Unix())
	if err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return scopedProgress(&scopedFileRequest{ScopedFileBeginRequest: request, Body: []byte{}, Phase: "uploading"}), nil
}
func (s *Session) AppendScopedFile(ctx context.Context, request FileAppendRequest) (map[string]any, error) {
	body, err := decodeFileFrame(request.Text, request.ContentBase64)
	if err != nil || len(body) == 0 {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	value, err := s.scopedRequest(ctx, request.RequestID)
	if err != nil {
		return nil, err
	}
	if value.Phase != "uploading" || value.Revision != request.Revision || int64(len(value.Body)) != request.Offset || int64(len(value.Body)+len(body)) > value.TotalBytes {
		return nil, ErrConflict
	}
	value.Body = append(value.Body, body...)
	value.Revision++
	_, err = r.db["runtime"].ExecContext(ctx, "UPDATE plugin_scoped_file_requests SET body=?,revision=? WHERE request_id=?", value.Body, value.Revision, value.RequestID)
	if err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return scopedProgress(value), nil
}
func (s *Session) ScopedFileOutcome(ctx context.Context, id string) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	value, err := s.scopedRequest(ctx, id)
	if err != nil {
		return nil, err
	}
	return scopedProgress(value), nil
}
func (s *Session) CommitScopedFile(ctx context.Context, id string, revision int64) (map[string]any, error) {
	return s.commitScopedFile(ctx, id, revision, false)
}
func (s *Session) ReconcileScopedFile(ctx context.Context, id string) (map[string]any, error) {
	return s.commitScopedFile(ctx, id, 0, true)
}
func (s *Session) commitScopedFile(ctx context.Context, id string, revision int64, reconcile bool) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	value, err := s.scopedRequest(ctx, id)
	if err != nil {
		return nil, err
	}
	parent, leaf, err := s.scopedParent(ctx, value.Path, value.Scope, true)
	if err != nil {
		return nil, err
	}
	defer parent.close()
	if value.Phase == "committed" {
		return scopedProgress(value), nil
	}
	if value.Phase == "prepared" && reconcile {
		return s.reconcileScopedFile(ctx, parent, leaf, value)
	}
	if value.Phase != "uploading" || value.Revision != revision || int64(len(value.Body)) != value.TotalBytes {
		return nil, ErrUnknown
	}
	old, err := parent.openFile(leaf, false, true)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	if old != nil {
		defer old.close()
	}
	if old != nil {
		body, err := old.read(MaxFileBytes)
		if err != nil {
			return nil, err
		}
		if value.ExpectedHash == nil || *value.ExpectedHash != digest(body) {
			return nil, ErrExternal
		}
	} else if value.ExpectedHash != nil || value.Delete {
		return nil, ErrConflict
	}
	stage := ".reeflat-write-" + id
	backup := ".reeflat-backup-" + id
	var output *heldFile
	if !value.Delete {
		output, err = parent.openFile(stage, true, true)
		if err != nil {
			return nil, err
		}
		defer output.close()
		if err := output.write(value.Body); err != nil {
			return nil, err
		}
		if err := output.synchronize(); err != nil {
			return nil, err
		}
	}
	_, err = r.db["runtime"].ExecContext(ctx, "UPDATE plugin_scoped_file_requests SET phase='prepared' WHERE request_id=?", id)
	if err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("scoped-file-prepared") != nil {
		return nil, ErrUnknown
	}
	if old != nil {
		if moved, err := old.moveNoReplace(backup); err != nil || !moved {
			return nil, errors.Join(ErrUnknown, err)
		}
	}
	if output != nil {
		if moved, err := output.moveNoReplace(leaf); err != nil || !moved {
			return nil, errors.Join(ErrUnknown, err)
		}
	}
	if err := parent.synchronize(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("scoped-file-published") != nil {
		return nil, ErrUnknown
	}
	_, err = r.db["runtime"].ExecContext(ctx, "UPDATE plugin_scoped_file_requests SET phase='committed' WHERE request_id=?", id)
	if err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	value.Phase = "committed"
	if value.Scope == "external" && r.trackWrites.Load() {
		r.savedAt.Store(time.Now().UnixNano())
	}
	if old != nil && !value.Delete {
		// The commit is already durable; failed cleanup retains the original backup.
		_ = old.discard()
	}
	return scopedProgress(value), nil
}
func (s *Session) ForgetScopedFile(ctx context.Context, id string) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.allowed(true) != nil {
		return ErrForbidden
	}
	value, err := s.scopedRequest(ctx, id)
	if err != nil {
		return err
	}
	if value.Phase != "committed" {
		return ErrUnknown
	}
	_, err = r.db["runtime"].ExecContext(ctx, "DELETE FROM plugin_scoped_file_requests WHERE request_id=? AND installation_id=?", id, s.installation)
	return err
}
