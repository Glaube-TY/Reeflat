package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
	"unicode"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxIndexBatchBytes = 4 * 1024 * 1024

var ErrIndexNotReady = errors.New("plugin_index_not_ready")

type indexCookie struct{ Changes, Data, Schema int64 }
type fileIndexState struct {
	cookie   indexCookie
	known    bool
	admitted map[string]bool
}
type fileIndexBuild struct {
	id, source, cursor string
	files              *string
	remaining          map[string]string
}
type FileIndexRequest struct {
	Cursor *string `json:"cursor,omitempty"`
}
type FileIndexProgress struct {
	Indexed        int      `json:"indexed"`
	ExcludedBinary []string `json:"excludedBinary"`
	Complete       bool     `json:"complete"`
	NextCursor     *string  `json:"nextCursor"`
}
type FileSearchRequest struct {
	Markdown bool    `json:"markdown,omitempty"`
	Query    string  `json:"query"`
	Limit    int     `json:"limit,omitempty"`
	Cursor   *string `json:"cursor,omitempty"`
	Literal  bool    `json:"literal,omitempty"`
}
type FileSearchHit struct {
	FileID    string `json:"fileId"`
	VersionID string `json:"versionId"`
}
type FileSearchPage struct {
	Items      []FileSearchHit `json:"items"`
	NextCursor *string         `json:"nextCursor"`
}
type fileSearchScope struct {
	Markdown bool   `json:"markdown,omitempty"`
	Binding  string `json:"binding"`
	Module   string `json:"module"`
	Source   string `json:"source"`
	Build    string `json:"build"`
	Query    string `json:"query"`
	Limit    int    `json:"limit"`
	Literal  bool   `json:"literal,omitempty"`
}
type fileSearchCursor struct {
	Scope  fileSearchScope `json:"scope"`
	Offset int64           `json:"offset"`
}

func (s *Session) FileSearchAllowed() bool { return s.searchDeclared && s.allowed(false) == nil }
func readIndexCookie(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) (indexCookie, error) {
	var c indexCookie
	err := db.QueryRowContext(ctx, "SELECT total_changes(),(SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version)").Scan(&c.Changes, &c.Data, &c.Schema)
	return c, err
}
func (s *Session) fileIndexProof(ctx context.Context) (string, error) {
	r := s.root
	if err := s.allowed(false); err != nil {
		return "", err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return "", err
	}
	stamp, err := s.collectionState(ctx, r.db["state"])
	if err != nil {
		return "", err
	}
	proof, err := json.Marshal([]any{r.stateID, stamp})
	return string(proof), err
}
func (s *Session) admitFileIndex(ctx context.Context) (*fileIndexState, error) {
	if !s.FileSearchAllowed() {
		return nil, ErrForbidden
	}
	r := s.root
	db := r.db["index"]
	if err := requireOpenStore(db); err != nil {
		return nil, err
	}
	cookie, err := readIndexCookie(ctx, db)
	if err != nil {
		return nil, err
	}
	if r.fileIndex == nil {
		r.fileIndex = &fileIndexState{admitted: map[string]bool{}}
	}
	state := r.fileIndex
	if !state.known || state.cookie.Schema != cookie.Schema {
		if err := r.verifyStore(db, "index"); err != nil {
			return nil, err
		}
	}
	if !state.known || state.cookie != cookie {
		clear(state.admitted)
		state.cookie = cookie
		state.known = true
	}
	return state, nil
}
func readFileIndexMetadata(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, module string) (string, string, string, error) {
	var source, build, status string
	err := db.QueryRowContext(ctx, "SELECT source_proof,build_id,status FROM managed_file_search_metadata WHERE module_key=?", module).Scan(&source, &build, &status)
	if err == nil && (!contract.IsID(build) || len(source) > 4096 || status != "ready" && status != "building") {
		err = ErrIncompatible
	}
	return source, build, status, err
}
func (s *Session) RebuildFileTextIndex(ctx context.Context, request FileIndexRequest) (FileIndexProgress, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	state, err := s.admitFileIndex(ctx)
	if err != nil {
		return FileIndexProgress{}, err
	}
	source, err := s.fileIndexProof(ctx)
	if err != nil {
		return FileIndexProgress{}, err
	}
	build := s.indexBuild
	if request.Cursor != nil && (build == nil || *request.Cursor != build.cursor) {
		return FileIndexProgress{}, errors.New("invalid_argument")
	}
	canContinue := build != nil && state.admitted[s.owner] && build.source == source
	if request.Cursor != nil && !canContinue {
		return FileIndexProgress{}, ErrIndexNotReady
	}
	fresh := !canContinue
	if fresh && state.admitted[s.owner] {
		observed, _, status, err := readFileIndexMetadata(ctx, r.db["index"], s.owner)
		if err != nil {
			return FileIndexProgress{}, err
		}
		if observed == source && status == "ready" {
			return FileIndexProgress{ExcludedBinary: []string{}, Complete: true}, nil
		}
	}
	if fresh {
		id, err := contract.NewID()
		if err != nil {
			return FileIndexProgress{}, err
		}
		build = &fileIndexBuild{id: id, source: source, remaining: map[string]string{}}
		// Only reuse rows verified in this process; external edits still require cold admission.
		if state.admitted[s.owner] {
			rows, err := queryRows(ctx, r.db["index"], "SELECT file_id,version_id FROM managed_file_search_fts WHERE module_key=?", s.owner)
			if err != nil {
				return FileIndexProgress{}, err
			}
			for _, raw := range rows {
				row := raw.(map[string]any)
				id, a := row["file_id"].(string)
				version, b := row["version_id"].(string)
				if !a || !b || !contract.IsID(id) || !contract.IsID(version) || build.remaining[id] != "" {
					return FileIndexProgress{}, ErrIndexNotReady
				}
				build.remaining[id] = version
			}
		}
	}
	if !fresh {
		m, b, status, err := readFileIndexMetadata(ctx, r.db["index"], s.owner)
		if err != nil || m != source || b != build.id || status != "building" {
			return FileIndexProgress{}, ErrIndexNotReady
		}
	}
	page, err := s.listFileBatch(ctx, FileListRequest{Limit: 8, Cursor: build.files}, maxIndexBatchBytes)
	if err != nil {
		return FileIndexProgress{}, err
	}
	type projectedFile struct {
		metadata FileMetadata
		text     string
		created  int64
	}
	projected := make([]projectedFile, 0, len(page.Items))
	progress := FileIndexProgress{ExcludedBinary: []string{}, Complete: page.NextCursor == nil}
	for _, item := range page.Items {
		version := build.remaining[item.FileID]
		delete(build.remaining, item.FileID)
		if version == item.VersionID {
			continue
		}
		c, content, err := s.readFileVersion(ctx, FileReadRequest{FileID: item.FileID, Revision: &item.Revision}, managedFileLimit(s.owner, item.FileExtension))
		if err != nil {
			return FileIndexProgress{}, err
		}
		if !utf8.Valid(content) {
			progress.ExcludedBinary = append(progress.ExcludedBinary, item.FileID)
			continue
		}
		var created int64
		if err := r.db["state"].QueryRowContext(ctx, "SELECT created_at FROM managed_files WHERE module_key=? AND file_id=?", s.owner, item.FileID).Scan(&created); err != nil {
			return FileIndexProgress{}, err
		}
		projected = append(projected, projectedFile{metadata(c), strings.TrimPrefix(string(content), "\uFEFF"), created})
	}
	if current, err := s.fileIndexProof(ctx); err != nil || current != source {
		return FileIndexProgress{}, ErrIndexNotReady
	}
	tx, err := r.db["index"].BeginTx(ctx, nil)
	if err != nil {
		return FileIndexProgress{}, err
	}
	defer tx.Rollback()
	before, err := readIndexCookie(ctx, tx)
	if err != nil || before != state.cookie {
		clear(state.admitted)
		state.known = false
		return FileIndexProgress{}, ErrIndexNotReady
	}
	if fresh {
		if !state.admitted[s.owner] {
			if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_search_fts WHERE module_key=?", s.owner); err != nil {
				return FileIndexProgress{}, err
			}
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_search_metadata WHERE module_key=?", s.owner); err != nil {
			return FileIndexProgress{}, err
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO managed_file_search_metadata(module_key,source_proof,build_id,status) VALUES(?,?,?,'building')", s.owner, source, build.id); err != nil {
			return FileIndexProgress{}, err
		}
	} else {
		m, b, status, err := readFileIndexMetadata(ctx, tx, s.owner)
		if err != nil || m != source || b != build.id || status != "building" {
			return FileIndexProgress{}, ErrIndexNotReady
		}
	}
	for _, item := range page.Items {
		// Removed versions must disappear even when their replacement is binary.
		if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_search_fts WHERE module_key=? AND file_id=? AND version_id<>?", s.owner, item.FileID, item.VersionID); err != nil {
			return FileIndexProgress{}, err
		}
	}
	for _, item := range projected {
		if _, err := tx.ExecContext(ctx, "INSERT INTO managed_file_search_fts(module_key,file_id,version_id,file_created_at,content) VALUES(?,?,?,?,?)", s.owner, item.metadata.FileID, item.metadata.VersionID, item.created, item.text); err != nil {
			return FileIndexProgress{}, err
		}
	}
	if progress.Complete {
		for id := range build.remaining {
			if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_search_fts WHERE module_key=? AND file_id=?", s.owner, id); err != nil {
				return FileIndexProgress{}, err
			}
		}
		if _, err := tx.ExecContext(ctx, "UPDATE managed_file_search_metadata SET status='ready' WHERE module_key=? AND build_id=?", s.owner, build.id); err != nil {
			return FileIndexProgress{}, err
		}
	}
	if current, err := s.fileIndexProof(ctx); err != nil || current != source {
		return FileIndexProgress{}, ErrIndexNotReady
	}
	pending, err := readIndexCookie(ctx, tx)
	if err != nil {
		return FileIndexProgress{}, err
	}
	if err := tx.Commit(); err != nil {
		state.known = false
		clear(state.admitted)
		return FileIndexProgress{}, err
	}
	after, err := readIndexCookie(ctx, r.db["index"])
	if err != nil || pending.Data != after.Data || pending.Schema != after.Schema {
		state.known = false
		clear(state.admitted)
		return FileIndexProgress{}, ErrIndexNotReady
	}
	state.cookie, state.known = after, true
	if current, err := s.fileIndexProof(ctx); err != nil || current != source {
		return FileIndexProgress{}, ErrIndexNotReady
	}
	if !s.FileSearchAllowed() {
		return FileIndexProgress{}, ErrForbidden
	}
	state.admitted[s.owner] = true
	progress.Indexed = len(projected)
	if progress.Complete {
		s.indexBuild = nil
	} else {
		cursor, err := contract.NewID()
		if err != nil {
			return FileIndexProgress{}, err
		}
		s.indexBuild = &fileIndexBuild{id: build.id, source: source, cursor: cursor, files: page.NextCursor, remaining: build.remaining}
		progress.NextCursor = &cursor
	}
	return progress, nil
}
func simpleNoteText(value string) bool {
	for _, character := range value {
		if character > 127 && (character < '\u3400' || character > '\u9fff') {
			return false
		}
	}
	return true
}

func noteCandidateSQL(column, query string) string {
	if !simpleNoteText(query) {
		return "? IS NOT NULL"
	}
	return "(instr(lower(" + column + "),lower(?))>0 OR " + column + " GLOB '*[\u0080-\u33ff\ua000-\U0010ffff]*')"
}

func noteCandidate(body []byte, needle string) bool {
	text := string(body)
	return !simpleNoteText(needle) || !simpleNoteText(text) || strings.Contains(strings.ToLower(text), needle)
}

func (s *Session) SearchFiles(ctx context.Context, request FileSearchRequest) (FileSearchPage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	query := strings.TrimFunc(request.Query, func(r rune) bool { return unicode.IsSpace(r) || r == '\uFEFF' })
	limit := request.Limit
	if limit == 0 {
		limit = 20
	}
	if !utf8.ValidString(query) || query == "" || len(query) > 1024 || len(utf16.Encode([]rune(query))) > 256 || limit < 1 || limit > 20 {
		return FileSearchPage{}, errors.New("invalid_argument")
	}
	state, err := s.admitFileIndex(ctx)
	if err != nil {
		return FileSearchPage{}, err
	}
	if !state.admitted[s.owner] {
		return FileSearchPage{}, ErrIndexNotReady
	}
	source, err := s.fileIndexProof(ctx)
	if err != nil {
		return FileSearchPage{}, err
	}
	observed, build, status, err := readFileIndexMetadata(ctx, r.db["index"], s.owner)
	if err != nil || observed != source || status != "ready" {
		return FileSearchPage{}, ErrIndexNotReady
	}
	if request.Markdown && (!request.Literal || s.owner != "notes" || s.recordParent != nil) {
		return FileSearchPage{}, ErrForbidden
	}
	scope := fileSearchScope{request.Markdown, s.cursorContext, s.owner, source, build, query, limit, request.Literal}
	offset := int64(0)
	if request.Cursor != nil {
		if len(*request.Cursor) > 4096 {
			return FileSearchPage{}, errors.New("invalid_argument")
		}
		encoded, err := base64.URLEncoding.Strict().DecodeString(*request.Cursor)
		var cursor fileSearchCursor
		if err != nil || contract.Decode(encoded, &cursor) != nil || cursor.Scope != scope || cursor.Offset < 0 || cursor.Offset > 2147483600 {
			return FileSearchPage{}, errors.New("invalid_argument")
		}
		repeated, err := json.Marshal(cursor)
		if err != nil || !bytes.Equal(repeated, encoded) {
			return FileSearchPage{}, errors.New("invalid_argument")
		}
		offset = cursor.Offset
	}
	phrase := "\"" + strings.ReplaceAll(query, "\"", "\"\"") + "\""
	predicate := "managed_file_search_fts MATCH ?"
	if request.Literal {
		predicate, phrase = "instr(lower(content),lower(?))>0", query
	}
	statement := "SELECT file_id,version_id FROM managed_file_search_fts WHERE module_key=? AND " + predicate + " ORDER BY file_created_at DESC,file_id LIMIT ? OFFSET ?"
	var rows []any
	if request.Markdown {
		conn, closeIndex, openErr := r.attachFileDisplayIndex(ctx)
		if openErr != nil {
			return FileSearchPage{}, openErr
		}
		statement = "SELECT i.file_id AS file_id,i.version_id AS version_id FROM display_index.managed_file_search_fts i JOIN managed_files f ON f.file_id=i.file_id AND f.module_key=i.module_key " +
			"WHERE i.module_key=? AND f.deleted_at IS NULL AND f.file_extension='md' AND " + noteCandidateSQL("i.content", query) + " ORDER BY f.updated_at DESC,f.file_id DESC LIMIT ? OFFSET ?"
		rows, err = queryRows(ctx, conn, statement, s.owner, phrase, limit+1, offset)
		closeIndex()
	} else {
		rows, err = queryRows(ctx, r.db["index"], statement, s.owner, phrase, limit+1, offset)
	}
	if err != nil {
		return FileSearchPage{}, err
	}
	page := FileSearchPage{Items: make([]FileSearchHit, 0, min(limit, len(rows)))}
	for _, raw := range rows[:min(limit, len(rows))] {
		row := raw.(map[string]any)
		fileID, a := row["file_id"].(string)
		version, b := row["version_id"].(string)
		if !a || !b || !contract.IsID(fileID) || !contract.IsID(version) {
			return FileSearchPage{}, ErrIndexNotReady
		}
		c, _, err := s.readFileVersion(ctx, FileReadRequest{FileID: fileID}, managedFileLimit(s.owner, "md"))
		if err != nil || c.VersionID != version {
			return FileSearchPage{}, ErrIndexNotReady
		}
		page.Items = append(page.Items, FileSearchHit{fileID, version})
	}
	if current, err := s.fileIndexProof(ctx); err != nil || current != source {
		return FileSearchPage{}, ErrIndexNotReady
	}
	if cookie, err := readIndexCookie(ctx, r.db["index"]); err != nil || cookie != state.cookie {
		state.known = false
		clear(state.admitted)
		return FileSearchPage{}, ErrIndexNotReady
	}
	if !s.FileSearchAllowed() {
		return FileSearchPage{}, ErrForbidden
	}
	if len(rows) > limit {
		encoded, err := json.Marshal(fileSearchCursor{scope, offset + int64(limit)})
		if err != nil {
			return FileSearchPage{}, err
		}
		cursor := base64.URLEncoding.EncodeToString(encoded)
		page.NextCursor = &cursor
	}
	return page, nil
}
