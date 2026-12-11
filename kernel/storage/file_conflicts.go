package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type FileConflictTarget struct {
	FileID, Path, TypeKey, EntityID string
}

func DecodeFileConflictTarget(source json.RawMessage) (FileConflictTarget, error) {
	target := FileConflictTarget{}
	if len(source) == 0 {
		return target, nil
	}
	var fields map[string]string
	if len(source) > 1024 || contract.Decode(source, &fields) != nil || len(fields) > 2 {
		return target, errors.New("invalid_argument")
	}
	for name, value := range fields {
		switch name {
		case "fileId":
			target.FileID = value
			if contract.IsID(value) {
				continue
			}
		case "path":
			target.Path = value
			if validDataPath(value) {
				continue
			}
		case "typeKey":
			target.TypeKey = value
			if flexibleTypeKey(value) {
				continue
			}
		case "entityId":
			target.EntityID = value
			if contract.IsID(value) {
				continue
			}
		}
		return FileConflictTarget{}, errors.New("invalid_argument")
	}
	if (target.TypeKey == "") != (target.EntityID == "") || len(fields) == 2 && target.EntityID == "" {
		return FileConflictTarget{}, errors.New("invalid_argument")
	}
	return target, nil
}

func recordConflictOwner(file fileControl) string {
	if file.ModuleKey != "platform" {
		return file.ModuleKey
	}
	relative, ok := strings.CutPrefix(file.RelativePath, "records/")
	if !ok {
		return "platform"
	}
	owner, relative, ok := strings.Cut(relative, "/")
	if !ok || owner == "platform" || !contract.PluginKey(owner) {
		return "platform"
	}
	folder, name, ok := strings.Cut(relative, "/")
	typeKey, typed := strings.CutPrefix(folder, "t-")
	if !ok || !typed || !flexibleTypeKey(typeKey) || !contract.IsID(file.FileID) || name != file.FileID+".json" {
		return "platform"
	}
	return owner
}

func (s *Session) conflictReadAllowed() error {
	if err := s.Current(); err != nil {
		return err
	}
	if !s.read && !s.dataRead {
		return ErrForbidden
	}
	return nil
}

func (s *Session) fileConflictAccess(file fileControl, write bool) error {
	if recordConflictOwner(file) != s.owner {
		return ErrForbidden
	}
	if file.ModuleKey == "platform" && s.owner != "platform" {
		if !s.dataRead || write && !s.dataWrite {
			return ErrForbidden
		}
		return s.Current()
	}
	if err := s.allowed(false); err != nil {
		return err
	}
	return s.allowed(write)
}

func (s *Session) ReadSyncFileConflicts(ctx context.Context, target FileConflictTarget) (FileConflictList, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.readFileConflicts(ctx, s, target)
}

func (s *Session) ReadSyncConflictVersion(ctx context.Context, fingerprint, transaction string, offset int64) (map[string]any, error) {
	return s.root.readConflictFileVersion(ctx, s, fingerprint, transaction, offset)
}

type FileConflictPageRequest struct {
	Limit  int     `json:"limit,omitempty"`
	Cursor *string `json:"cursor,omitempty"`
}
type FileConflictBase struct {
	VersionID string `json:"versionId"`
	Revision  int64  `json:"revision"`
}
type OwnFileConflict struct {
	Fingerprint  string            `json:"fingerprint"`
	FileID       string            `json:"fileId"`
	Name         string            `json:"name"`
	VersionCount int               `json:"versionCount"`
	Base         *FileConflictBase `json:"base"`
}
type OwnFileConflictPage struct {
	Items      []OwnFileConflict `json:"items"`
	NextCursor *string           `json:"nextCursor"`
	TotalCount int               `json:"totalCount"`
}
type FileConflictVersionRequest struct {
	FileID      string `json:"fileId"`
	Fingerprint string `json:"fingerprint"`
	FileConflictPageRequest
}
type FileConflictVersionPage struct {
	Items      []FileConflictVersion `json:"items"`
	NextCursor *string               `json:"nextCursor"`
	TotalCount int                   `json:"totalCount"`
}
type FileConflictReadRequest struct {
	FileID        string `json:"fileId"`
	Fingerprint   string `json:"fingerprint"`
	TransactionID string `json:"transactionId,omitempty"`
	Base          bool   `json:"base,omitempty"`
	Offset        int64  `json:"offset,omitempty"`
	Encoding      string `json:"encoding,omitempty"`
}
type fileConflictCursor struct {
	Context, Binding, Owner, Snapshot string
	Offset, Limit                     int
}

func (s *Session) conflictPage(request FileConflictPageRequest, snapshot string, total, maximum int) (int, int, error) {
	limit := request.Limit
	if limit == 0 {
		limit = maximum
	}
	if limit < 1 || limit > maximum {
		return 0, 0, errors.New("invalid_argument")
	}
	offset := 0
	if request.Cursor != nil {
		if len(*request.Cursor) > 4096 {
			return 0, 0, errors.New("invalid_argument")
		}
		raw, err := base64.URLEncoding.Strict().DecodeString(*request.Cursor)
		var cursor fileConflictCursor
		if err != nil || contract.Decode(raw, &cursor) != nil || cursor.Context != s.root.stateID || cursor.Binding != s.cursorContext || cursor.Owner != s.owner || cursor.Limit != limit || cursor.Offset < 0 {
			return 0, 0, errors.New("invalid_argument")
		}
		if cursor.Snapshot != snapshot || cursor.Offset > total {
			return 0, 0, ErrConflict
		}
		offset = cursor.Offset
	}
	return offset, min(offset+limit, total), nil
}
func (s *Session) nextConflictCursor(snapshot string, offset, limit, total int) *string {
	if offset >= total {
		return nil
	}
	raw, _ := json.Marshal(fileConflictCursor{s.root.stateID, s.cursorContext, s.owner, snapshot, offset, limit})
	value := base64.URLEncoding.EncodeToString(raw)
	return &value
}
func (s *Session) FileConflicts(ctx context.Context, request FileConflictPageRequest) (OwnFileConflictPage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	all, err := r.readFileConflicts(ctx, s, FileConflictTarget{})
	if err != nil {
		return OwnFileConflictPage{}, err
	}
	fingerprints := make([]string, 0, len(all.Items))
	for _, item := range all.Items {
		fingerprints = append(fingerprints, item.Fingerprint)
	}
	state := digest([]byte(strings.Join(fingerprints, ",")))
	start, end, err := s.conflictPage(request, state, len(all.Items), 5)
	if err != nil {
		return OwnFileConflictPage{}, err
	}
	result := OwnFileConflictPage{Items: []OwnFileConflict{}, TotalCount: len(all.Items)}
	for _, item := range all.Items[start:end] {
		row := OwnFileConflict{Fingerprint: item.Fingerprint, FileID: item.FileID, Name: string([]rune(item.Name)[:min(160, len([]rune(item.Name)))]), VersionCount: len(item.Versions)}
		var physicalOwner string
		err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", item.FileID).Scan(&physicalOwner)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return OwnFileConflictPage{}, err
		}
		if err == nil {
			entity, err := readSyncEntity(ctx, r.db["state"], syncv1.EntityKey{Domain: "platform", Type: "managed-file", ID: item.FileID})
			if err != nil {
				return OwnFileConflictPage{}, err
			}
			if entity == nil {
				return OwnFileConflictPage{}, ErrIncompatible
			}
			base, err := r.syncConflictAncestor(ctx, entity, physicalOwner)
			if err != nil && !errors.Is(err, ErrNotFound) {
				return OwnFileConflictPage{}, err
			}
			if base != nil {
				row.Base = &FileConflictBase{base.control.VersionID, base.control.ExpectedRevision + 1}
			}
		}
		result.Items = append(result.Items, row)
	}
	limit := request.Limit
	if limit == 0 {
		limit = 5
	}
	result.NextCursor = s.nextConflictCursor(state, end, limit, len(all.Items))
	return result, s.conflictReadAllowed()
}
func (s *Session) FileConflictVersions(ctx context.Context, request FileConflictVersionRequest) (FileConflictVersionPage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.conflictReadAllowed(); err != nil {
		return FileConflictVersionPage{}, err
	}
	if !contract.IsID(request.FileID) {
		return FileConflictVersionPage{}, errors.New("invalid_argument")
	}
	all, err := r.readFileConflicts(ctx, s, FileConflictTarget{})
	if err != nil {
		return FileConflictVersionPage{}, err
	}
	for _, item := range all.Items {
		if item.FileID != request.FileID {
			continue
		}
		if item.Fingerprint != request.Fingerprint {
			return FileConflictVersionPage{}, ErrConflict
		}
		start, end, err := s.conflictPage(request.FileConflictPageRequest, item.Fingerprint, len(item.Versions), 8)
		if err != nil {
			return FileConflictVersionPage{}, err
		}
		limit := request.Limit
		if limit == 0 {
			limit = 8
		}
		return FileConflictVersionPage{Items: slices.Clone(item.Versions[start:end]), TotalCount: len(item.Versions), NextCursor: s.nextConflictCursor(item.Fingerprint, end, limit, len(item.Versions))}, s.conflictReadAllowed()
	}
	return FileConflictVersionPage{}, ErrConflict
}
func (s *Session) ReadFileConflict(ctx context.Context, request FileConflictReadRequest) (FileChunkResult, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.conflictReadAllowed(); err != nil {
		return FileChunkResult{}, err
	}
	if !contract.IsID(request.FileID) || request.Offset < 0 || request.Base == (request.TransactionID != "") || request.TransactionID != "" && !contract.IsID(request.TransactionID) {
		return FileChunkResult{}, errors.New("invalid_argument")
	}
	control, body, err := r.syncConflictContent(ctx, s, request.FileID, request.Fingerprint, request.TransactionID)
	if err != nil {
		return FileChunkResult{}, err
	}
	piece, end, err := fileRange(body, request.Offset, request.Encoding, 0)
	if err != nil {
		return FileChunkResult{}, err
	}
	content, err := fileContent(control, piece, request.Encoding)
	if err != nil {
		return FileChunkResult{}, err
	}
	result := FileChunkResult{FileReadResult: content, Offset: request.Offset}
	if end < len(body) {
		offset := int64(end)
		result.NextOffset = &offset
	}
	return result, s.conflictReadAllowed()
}
func (r *Root) fileResolutionScope(ctx context.Context, s *Session, id string, write bool) error {
	if s == nil {
		return nil
	}
	if s.root != r {
		return ErrForbidden
	}
	if err := s.conflictReadAllowed(); err != nil {
		return err
	}
	file := fileControl{FileID: id}
	err := r.db["state"].QueryRowContext(ctx, "SELECT module_key,logical_path FROM managed_files WHERE file_id=?", id).Scan(&file.ModuleKey, &file.RelativePath)
	if err == nil {
		return s.fileConflictAccess(file, write)
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return err
	}
	return ErrNotFound
}
func (s *Session) ResolveFileConflict(ctx context.Context, request FileResolutionRequest) (FileResolutionOutcome, error) {
	return s.root.resolveFileConflict(ctx, request, s)
}
func (s *Session) FileConflictOutcome(ctx context.Context, request FileResolutionRequest) (FileResolutionOutcome, error) {
	return s.root.readFileResolution(ctx, request, s)
}

// Conflict snapshots join the same opaque collection state as normal file versions.
func (r *Root) fileConflictState(ctx context.Context, db sqlQueryer, module string) ([]any, error) {
	rows, err := queryRows(ctx, db, "SELECT 'sha256:'||lower(hex(substr(c.conflicts,1,32))) AS fingerprint,c.entity_id FROM sync_entity_clock c JOIN managed_files f ON f.file_id=c.entity_id WHERE c.domain='platform' AND c.type='managed-file' AND length(c.conflicts)>4 AND f.module_key=? ORDER BY c.entity_id", module)
	if err != nil {
		return nil, err
	}
	result := make([]any, 0, len(rows))
	for _, value := range rows {
		row := value.(map[string]any)
		fp, ok := row["fingerprint"].(string)
		id, idOK := row["entity_id"].(string)
		if !ok || !idOK || !strings.HasPrefix(fp, "sha256:") || !contract.IsID(id) {
			return nil, ErrIncompatible
		}
		result = append(result, []any{fp, id})
	}
	return result, nil
}
