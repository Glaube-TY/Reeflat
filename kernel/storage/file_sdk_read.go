package storage

import (
	"bytes"
	"context"
	"database/sql"
	"database/sql/driver"
	"encoding/base64"
	"encoding/json"
	"errors"
	"os"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const MaxFileFrameBytes = 8192

var ErrBodyTooLarge = errors.New("body_too_large")

type FileMetadata struct {
	FileID        string  `json:"fileId"`
	VersionID     string  `json:"versionId"`
	RequestID     string  `json:"requestId"`
	Revision      int64   `json:"revision"`
	FileExtension string  `json:"fileExtension"`
	MIME          *string `json:"mime"`
	ContentHash   string  `json:"contentHash"`
	Size          int64   `json:"size"`
	Deleted       bool    `json:"deleted"`
	Path          string  `json:"path"`
	CreatedAt     string  `json:"createdAt,omitempty"`
}

func metadata(control fileControl) FileMetadata {
	return FileMetadata{control.FileID, control.VersionID, control.RequestID, control.ExpectedRevision + 1, control.Extension, control.MIME, control.ContentHash, control.Size, control.ContentDeleted, fileDataPath(&control), ""}
}

type FileReadRequest struct {
	FileID   string `json:"fileId"`
	Revision *int64 `json:"revision,omitempty"`
	Encoding string `json:"encoding,omitempty"`
	Deleted  bool   `json:"deleted,omitempty"`
}
type FileReadResult struct {
	FileMetadata
	Text          *string `json:"text,omitempty"`
	ContentBase64 *string `json:"contentBase64,omitempty"`
}
type FileChunkRequest struct {
	Seek string `json:"seek,omitempty"`
	FileReadRequest
	Offset       int64 `json:"offset,omitempty"`
	MaxTextBytes int   `json:"maxTextBytes,omitempty"`
}
type FileChunkResult struct {
	FileReadResult
	Offset     int64  `json:"offset"`
	NextOffset *int64 `json:"nextOffset"`
}

type verifiedFileKey struct{ session *Session }

type verifiedFileRead struct {
	session                                  *Session
	proof                                    journalValidation
	fileID, versionID, objectID, contentHash string
	stat                                     os.FileInfo
	content                                  []byte
}

func (s *Session) WithVerifiedFileReads(ctx context.Context) (context.Context, func()) {
	read := &verifiedFileRead{session: s}
	return context.WithValue(ctx, verifiedFileKey{s}, read), func() {
		s.root.mu.Lock()
		defer s.root.mu.Unlock()
		*read = verifiedFileRead{}
	}
}

func (s *Session) verifiedObject(ctx context.Context, c fileControl, maximum int64, read *verifiedFileRead) ([]byte, error) {
	name := "files/" + objectRelativePath(s.owner, c.ObjectID)
	var proof journalValidation
	var stat os.FileInfo
	if read != nil {
		var err error
		proof, err = s.root.journalValidationState(ctx, s.root.db["state"])
		if err != nil {
			return nil, err
		}
		stat, err = s.root.dir.Stat(name)
		if err != nil || !stat.Mode().IsRegular() || stat.Size() != c.Size {
			return nil, errors.Join(ErrIncompatible, err)
		}
		if read.proof == proof && read.fileID == c.FileID && read.versionID == c.VersionID &&
			read.objectID == c.ObjectID && read.contentHash == c.ContentHash && int64(len(read.content)) == c.Size &&
			read.stat != nil && os.SameFile(stat, read.stat) && stat.ModTime().Equal(read.stat.ModTime()) {
			return read.content, nil
		}
		*read = verifiedFileRead{session: s}
	}
	content, err := s.root.read(name, maximum)
	if err != nil || int64(len(content)) != c.Size || digest(content) != c.ContentHash {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if read != nil {
		if !utf8.Valid(content) {
			return nil, errors.New("invalid_argument")
		}
		*read = verifiedFileRead{s, proof, c.FileID, c.VersionID, c.ObjectID, c.ContentHash, stat, content}
	}
	return content, nil
}

func (s *Session) readFileVersion(ctx context.Context, request FileReadRequest, maximum int64) (control fileControl, body []byte, failure error) {
	read, _ := ctx.Value(verifiedFileKey{s}).(*verifiedFileRead)
	if read != nil && read.session == s {
		defer func(active *verifiedFileRead) {
			if failure != nil {
				*active = verifiedFileRead{session: s}
			}
		}(read)
		if err := ctx.Err(); err != nil {
			return fileControl{}, nil, err
		}
	} else {
		read = nil
	}
	if err := s.allowed(false); err != nil {
		return fileControl{}, nil, err
	}
	if !contract.IsID(request.FileID) || request.Revision != nil && *request.Revision < 1 || request.Encoding != "" && request.Encoding != "base64" && request.Encoding != "utf8" {
		return fileControl{}, nil, errors.New("invalid_argument")
	}
	if err := s.root.guardState(ctx, s.root.db["state"]); err != nil {
		return fileControl{}, nil, err
	}
	predicate, args := "f.file_id=? AND v.revision=f.revision", []any{request.FileID}
	if request.Revision != nil && read == nil {
		predicate = "f.file_id=? AND v.revision=?"
		args = append(args, *request.Revision)
	}
	record, err := s.fileRecord(ctx, s.root.db["state"], predicate, args...)
	if err != nil {
		return fileControl{}, nil, err
	}
	c := record.control
	if read != nil && request.Revision != nil && *request.Revision != c.ExpectedRevision+1 {
		return fileControl{}, nil, ErrConflict
	}
	if c.ContentDeleted != request.Deleted {
		return fileControl{}, nil, ErrNotFound
	}
	if c.Size > min(maximum, managedProjectionLimit(&c)) {
		return fileControl{}, nil, ErrBodyTooLarge
	}
	if request.Encoding != "utf8" || c.Size > syncv1.MaxMarkdownBytes {
		read = nil
	}
	content, err := s.verifiedObject(ctx, c, maximum, read)
	if err != nil {
		return fileControl{}, nil, err
	}
	if err := s.allowed(false); err != nil {
		return fileControl{}, nil, err
	}
	return c, content, nil
}
func fileContent(c fileControl, content []byte, encoding string) (FileReadResult, error) {
	result := FileReadResult{FileMetadata: metadata(c)}
	var value string
	if encoding == "utf8" {
		if !utf8.Valid(content) {
			return FileReadResult{}, errors.New("invalid_argument")
		}
		value = string(content)
		result.Text = &value
	} else {
		value = base64.StdEncoding.EncodeToString(content)
		result.ContentBase64 = &value
	}
	return result, nil
}
func (s *Session) ReadFile(ctx context.Context, request FileReadRequest) (FileReadResult, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	control, content, err := s.readFileVersion(ctx, request, MaxFileFrameBytes)
	if err != nil {
		return FileReadResult{}, err
	}
	return fileContent(control, content, request.Encoding)
}
func (s *Session) ReadFileChunk(ctx context.Context, request FileChunkRequest) (FileChunkResult, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if request.Offset < 0 {
		return FileChunkResult{}, errors.New("invalid_argument")
	}
	limit := int64(MaxFileBytes)
	if s.owner == "notes" {
		limit = syncv1.MaxMarkdownBytes
	}
	control, content, err := s.readFileVersion(ctx, request.FileReadRequest, limit)
	if err != nil {
		return FileChunkResult{}, err
	}
	read, _ := ctx.Value(verifiedFileKey{s}).(*verifiedFileRead)
	verified := read != nil && read.session == s && read.versionID == control.VersionID
	if request.Seek != "" && verified && s.owner == "notes" && control.Extension == "md" && request.Encoding == "utf8" && request.Offset < int64(len(content)) && utf8.RuneStart(content[request.Offset]) {
		if !s.FileSearchAllowed() {
			return FileChunkResult{}, ErrForbidden
		}
		if len(request.Seek) > 1024 {
			return FileChunkResult{}, errors.New("invalid_argument")
		}
		text := string(content[request.Offset:])
		if simpleNoteText(request.Seek) && simpleNoteText(text) {
			at := strings.Index(strings.ToLower(text), strings.ToLower(request.Seek))
			if at < 0 {
				at = len(text)
			}
			request.Offset += int64(at)
		}
	}
	piece, end, err := fileRangeChecked(content, request.Offset, request.Encoding, request.MaxTextBytes, verified)
	if err != nil {
		return FileChunkResult{}, err
	}
	result, err := fileContent(control, piece, request.Encoding)
	if err != nil {
		return FileChunkResult{}, err
	}
	chunk := FileChunkResult{FileReadResult: result, Offset: request.Offset}
	if end < len(content) {
		next := int64(end)
		chunk.NextOffset = &next
	}
	return chunk, nil
}

type FileListRequest struct {
	BodyQuery     string  `json:"bodyQuery,omitempty"`
	Limit         int     `json:"limit,omitempty"`
	Cursor        *string `json:"cursor,omitempty"`
	Deleted       bool    `json:"deleted,omitempty"`
	NewestDeleted bool    `json:"newestDeleted,omitempty"`
	NewestUpdated bool    `json:"newestUpdated,omitempty"`
	Extension     string  `json:"fileExtension,omitempty"`
	CreatedFrom   string  `json:"createdFrom,omitempty"`
	CreatedUntil  string  `json:"createdUntil,omitempty"`
	PathPrefix    string  `json:"pathPrefix,omitempty"`
}
type FilePage struct {
	Items         []FileMetadata `json:"items"`
	TotalCount    int64          `json:"totalCount"`
	NextCursor    *string        `json:"nextCursor"`
	State         string         `json:"state"`
	ConflictCount int64          `json:"conflictCount,omitempty"`
}
type fileCursor struct {
	QueryDigest   string `json:"queryDigest,omitempty"`
	Context       string `json:"context"`
	Binding       string `json:"binding"`
	Module        string `json:"module"`
	Deleted       bool   `json:"deleted"`
	NewestDeleted bool   `json:"newestDeleted,omitempty"`
	NewestUpdated bool   `json:"newestUpdated,omitempty"`
	Limit         int    `json:"limit"`
	Epoch         string `json:"epoch"`
	Revision      int64  `json:"revision"`
	Created       int64  `json:"created"`
	From          string `json:"from,omitempty"`
	Until         string `json:"until,omitempty"`
	Prefix        string `json:"prefix,omitempty"`
	Extension     string `json:"fileExtension,omitempty"`
	Path          string `json:"path,omitempty"`
	FileID        string `json:"fileId"`
	VersionID     string `json:"versionId,omitempty"`
}

func (s *Session) ListFiles(ctx context.Context, request FileListRequest) (FilePage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	return s.listFiles(ctx, request)
}

type RecentFileRequest struct {
	PathPrefix      string `json:"pathPrefix"`
	Extension       string `json:"fileExtension"`
	Limit           int    `json:"limit"`
	Offset          int    `json:"offset,omitempty"`
	SortBy          string `json:"sortBy,omitempty"`
	AscendingWindow int    `json:"ascendingWindow,omitempty"`
	IncludeDisplay  bool   `json:"includeDisplay,omitempty"`
}

type RecentFileSource struct {
	VersionID   string       `json:"versionId"`
	ContentHash string       `json:"contentHash"`
	Revision    int64        `json:"revision"`
	Display     *FileDisplay `json:"display,omitempty"`
}

type RecentFileEntry struct {
	FileID    string            `json:"fileId"`
	Path      string            `json:"path"`
	UpdatedAt string            `json:"updatedAt"`
	CreatedAt string            `json:"createdAt"`
	Source    *RecentFileSource `json:"source,omitempty"`
}

const managedFileLogicalPath = "(CASE WHEN f.logical_path='' THEN f.file_id||CASE WHEN f.file_extension='' THEN '' ELSE '.'||f.file_extension END ELSE f.logical_path END) COLLATE NOCASE"

func (s *Session) RecentFiles(ctx context.Context, request RecentFileRequest) ([]RecentFileEntry, error) {
	page, err := s.recentFiles(ctx, request, nil)
	return page.Items, err
}

type FileDisplayCursor struct {
	At     string `json:"at,omitempty"`
	FileID string `json:"fileId,omitempty"`
}

type FileDisplayFilter struct {
	Title     string             `json:"title,omitempty"`
	Tag       string             `json:"tag,omitempty"`
	MIME      string             `json:"mime"`
	ScanAfter *FileDisplayCursor `json:"scanAfter,omitempty"`
}

type FilteredFileRequest struct {
	RecentFileRequest
	Filter FileDisplayFilter `json:"filter"`
}

type FilteredFilePage struct {
	NextAfter *FileDisplayCursor `json:"nextAfter,omitempty"`
	Items     []RecentFileEntry  `json:"items"`
	Missing   []RecentFileEntry  `json:"missing"`
	State     string             `json:"state"`
}

func (s *Session) FilteredFileDisplays(ctx context.Context, request FilteredFileRequest) (FilteredFilePage, error) {
	if !s.FileSearchAllowed() {
		return FilteredFilePage{}, ErrForbidden
	}
	filter := request.Filter
	if filter.MIME == "" || len(filter.MIME) > 128 || len(filter.Title) > 640 || len(filter.Tag) > 256 ||
		!utf8.ValidString(filter.Title) || !utf8.ValidString(filter.Tag) ||
		filter.ScanAfter != nil && (request.Offset != 0 || request.AscendingWindow != 0) {
		return FilteredFilePage{}, errors.New("invalid_argument")
	}
	request.IncludeDisplay = true
	return s.recentFiles(ctx, request.RecentFileRequest, &filter)
}

func (r *Root) attachFileDisplayIndex(ctx context.Context) (*sql.Conn, func(), error) {
	path, err := r.databasePath("index")
	if err != nil {
		return nil, nil, err
	}
	if err := requireOpenStore(r.db["index"]); err != nil {
		return nil, nil, err
	}
	conn, err := r.db["state"].Conn(ctx)
	if err != nil {
		return nil, nil, err
	}
	if _, err := conn.ExecContext(ctx, "ATTACH DATABASE ? AS display_index", sqliteURI(path, "ro")); err != nil {
		conn.Close()
		return nil, nil, err
	}
	closeIndex := func() {
		if _, err := conn.ExecContext(context.Background(), "DETACH DATABASE display_index"); err != nil {
			_ = conn.Raw(func(any) error { return driver.ErrBadConn })
		}
		conn.Close()
	}
	return conn, closeIndex, nil
}

func (s *Session) recentFiles(ctx context.Context, request RecentFileRequest, filter *FileDisplayFilter) (FilteredFilePage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return FilteredFilePage{}, err
	}
	if request.IncludeDisplay && !s.FileSearchAllowed() {
		return FilteredFilePage{}, ErrForbidden
	}
	allNotes := filter != nil && filter.ScanAfter != nil && s.owner == "notes" && request.Extension == "md" && filter.MIME == "text/markdown" && request.PathPrefix == ""
	if !allNotes && !validDataPath(request.PathPrefix) || !fileExtensionPattern.MatchString(request.Extension) || request.Limit < 1 || request.Limit > 5 || request.Offset < 0 || request.Offset > 50-request.Limit {
		return FilteredFilePage{}, errors.New("invalid_argument")
	}
	if request.AscendingWindow != 0 && (request.AscendingWindow < request.Offset+request.Limit || request.AscendingWindow > 50) {
		return FilteredFilePage{}, errors.New("invalid_argument")
	}
	column := "updated_at"
	switch request.SortBy {
	case "", "updated":
	case "created":
		column = "created_at"
	default:
		return FilteredFilePage{}, errors.New("invalid_argument")
	}
	var db interface {
		BeginTx(context.Context, *sql.TxOptions) (*sql.Tx, error)
	} = r.db["state"]
	matchDisplay := filter != nil && (filter.Title != "" || filter.Tag != "")
	if matchDisplay {
		conn, closeIndex, err := r.attachFileDisplayIndex(ctx)
		if err != nil {
			return FilteredFilePage{}, err
		}
		defer closeIndex()
		db = conn
	}
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return FilteredFilePage{}, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return FilteredFilePage{}, err
	}

	// shortcut: SQLite sorts the indexed owner/path range by time, add a derived time index if profiling exceeds the read budget.
	from, missing := " FROM managed_files f ", "0"
	var args []any
	if filter != nil {
		from += "JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision " +
			"JOIN file_objects o ON o.object_id=v.object_id AND o.mime=? "
		args = append(args, filter.MIME)
	}
	const payload = "CASE WHEN length(CAST(d.plain_text AS BLOB))<=? AND json_valid(d.plain_text) THEN d.plain_text ELSE '{}' END"
	if matchDisplay {
		missing = "d.entity_id IS NULL"
		from += "LEFT JOIN display_index.domain_search_entities d ON d.owner_domain_key=? AND d.entity_id=f.file_id " +
			"AND d.owner_entity_type_key='platform:managed-file' AND length(CAST(d.title AS BLOB))<=640 " +
			"AND json_extract(" + payload + ",'$.versionId')=v.version_id AND json_extract(" + payload + ",'$.contentHash')=o.content_hash " +
			"AND (?='' OR json_type(" + payload + ",'$.tags')='array') "
		args = append(args, fileDisplayScope+s.owner, maxFileDisplayPayload, maxFileDisplayPayload, filter.Tag, maxFileDisplayPayload)
	}
	query := "SELECT f.file_id,f.logical_path,f.updated_at,f.created_at," + missing + " AS missing" + from +
		"WHERE f.module_key=? AND f.deleted_at IS NULL AND f.file_extension=? "
	args = append(args, s.owner, request.Extension)
	if !allNotes {
		query += "AND " + managedFileLogicalPath + ">=? AND " + managedFileLogicalPath + "<? "
		args = append(args, request.PathPrefix+"/", request.PathPrefix+"0")
	}
	if matchDisplay {
		condition := "instr(lower(d.title),lower(?))>0"
		if allNotes {
			condition = noteCandidateSQL("d.title", filter.Title)
		}
		query += "AND (d.entity_id IS NULL OR (" + condition + " AND " +
			"(?='' OR EXISTS (SELECT 1 FROM json_each(" + payload + ",'$.tags') t WHERE t.type='text' AND t.value=?)))) "
		args = append(args, filter.Title, filter.Tag, maxFileDisplayPayload, filter.Tag)
	}
	scanning := filter != nil && filter.ScanAfter != nil
	if scanning && *filter.ScanAfter != (FileDisplayCursor{}) {
		cursor := filter.ScanAfter
		at, err := time.Parse(time.RFC3339, cursor.At)
		if err != nil || at.Nanosecond() != 0 || at.UTC().Format(time.RFC3339) != cursor.At || !contract.IsID(cursor.FileID) {
			return FilteredFilePage{}, errors.New("invalid_argument")
		}
		query += "AND (f." + column + ",f.file_id)<(?,?) "
		args = append(args, at.Unix(), cursor.FileID)
	}
	query += "ORDER BY f." + column + " DESC,f.file_id DESC"
	limit, offset := request.Limit, request.Offset
	if matchDisplay {
		// One unresolved entry can change every later position in the window.
		limit, offset = request.Offset+request.Limit, 0
	}
	probeMissing := allNotes && filter.Title != "" && simpleNoteText(filter.Title) && !strings.ContainsAny(filter.Title, " \t\r\n'")
	if probeMissing {
		limit = 40
	}
	if request.AscendingWindow > 0 {
		query = "SELECT file_id,logical_path,updated_at,created_at,missing FROM (" + query + " LIMIT ?) ORDER BY " + column + " ASC,file_id ASC"
		args = append(args, request.AscendingWindow)
		if matchDisplay {
			limit = request.AscendingWindow
		}
	}
	rows, err := tx.QueryContext(ctx, query+" LIMIT ? OFFSET ?", append(args, limit, offset)...)
	if err != nil {
		return FilteredFilePage{}, err
	}
	defer rows.Close()
	entries := make([]RecentFileEntry, 0, limit)
	misses := make([]RecentFileEntry, 0, request.Limit)
	for rows.Next() {
		var entry RecentFileEntry
		var updated, created int64
		var needsDisplay bool
		if err := rows.Scan(&entry.FileID, &entry.Path, &updated, &created, &needsDisplay); err != nil {
			return FilteredFilePage{}, err
		}
		if !contract.IsID(entry.FileID) || !(allNotes && entry.Path == "") && !validDataPath(entry.Path) {
			return FilteredFilePage{}, ErrIncompatible
		}
		entry.UpdatedAt = time.Unix(updated, 0).UTC().Format(time.RFC3339)
		entry.CreatedAt = time.Unix(created, 0).UTC().Format(time.RFC3339)
		if needsDisplay && (probeMissing || len(misses) < request.Limit) {
			misses = append(misses, entry)
		}
		entries = append(entries, entry)
	}
	if err := rows.Err(); err != nil {
		return FilteredFilePage{}, err
	}
	if err := rows.Close(); err != nil {
		return FilteredFilePage{}, err
	}
	page := FilteredFilePage{Missing: misses}
	if matchDisplay && !probeMissing {
		entries = entries[min(request.Offset, len(entries)):min(request.Offset+request.Limit, len(entries))]
	}
	page.Items = entries
	if probeMissing {
		page.Items = entries[:0]
		page.Missing = []RecentFileEntry{}
	}
	if len(misses) != 0 && !scanning {
		page.Items = entries[:0]
		entries = misses
	}
	missingIndex := 0
	for i := range entries {
		entry := &entries[i]
		if request.IncludeDisplay {
			record, err := s.fileRecord(ctx, tx, "f.file_id=? AND v.revision=f.revision", entry.FileID)
			if err != nil {
				return FilteredFilePage{}, err
			}
			file := record.control
			missingRow := scanning && missingIndex < len(misses) && misses[missingIndex].FileID == entry.FileID
			if missingRow && probeMissing && file.Size <= 64*1024 {
				content, err := r.fileObjectBytes(&file)
				if err != nil {
					return FilteredFilePage{}, err
				}
				if !bytes.ContainsRune(content, '\\') && !noteCandidate(content, strings.ToLower(filter.Title)) {
					missingIndex++
					continue
				}
			}
			entry.Source = &RecentFileSource{
				VersionID: file.VersionID, ContentHash: file.ContentHash,
				Revision: file.ExpectedRevision + 1, Display: s.readFileDisplay(ctx, file),
			}
			if missingRow {
				misses[missingIndex].Source = entry.Source
				missingIndex++
				if probeMissing {
					page.Missing = append(page.Missing, *entry)
				}
			}
			if probeMissing {
				page.Items = append(page.Items, *entry)
				if len(page.Items) == request.Limit {
					break
				}
			}
			continue
		}
		if err := r.requireSyncFileVisible(ctx, tx, entry.FileID); err != nil {
			return FilteredFilePage{}, err
		}
	}
	if err := s.allowed(false); err != nil {
		return FilteredFilePage{}, err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return FilteredFilePage{}, err
	}
	if probeMissing && len(entries) == limit && len(page.Items) < request.Limit {
		last := entries[len(entries)-1]
		page.NextAfter = &FileDisplayCursor{At: last.UpdatedAt, FileID: last.FileID}
	}
	if filter != nil {
		if !s.FileSearchAllowed() {
			return FilteredFilePage{}, ErrForbidden
		}
		if matchDisplay {
			if err := requireOpenStore(r.db["index"]); err != nil {
				return FilteredFilePage{}, err
			}
		}
		page.State, err = s.collectionState(ctx, tx)
		if err != nil {
			return FilteredFilePage{}, err
		}
	}
	return page, tx.Commit()
}

type fileListObservation struct {
	proof         journalValidation
	from, until   string
	prefix        string
	extension     string
	deleted       bool
	count         int64
	conflictCount int64
}

func (s *Session) listFiles(ctx context.Context, request FileListRequest) (FilePage, error) {
	return s.listFileBatch(ctx, request, 0)
}

func (s *Session) listFileBatch(ctx context.Context, request FileListRequest, budget int64) (FilePage, error) {
	r := s.root
	scanning := request.BodyQuery != ""
	if scanning {
		if s.owner != "notes" || !s.FileSearchAllowed() || s.recordParent != nil {
			return FilePage{}, ErrForbidden
		}
		if !request.NewestUpdated || request.Extension != "md" || len(request.BodyQuery) > 1024 || !utf8.ValidString(request.BodyQuery) {
			return FilePage{}, errors.New("invalid_argument")
		}
		budget = maxIndexBatchBytes
	}
	if err := s.allowed(false); err != nil {
		return FilePage{}, err
	}
	limit := request.Limit
	if limit == 0 {
		limit = 20
	}
	if limit < 1 || limit > 20 || request.NewestDeleted && !request.Deleted || request.NewestUpdated && request.Deleted {
		return FilePage{}, errors.New("invalid_argument")
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return FilePage{}, err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return FilePage{}, err
	}
	defer tx.Rollback()
	var epoch string
	var revision int64
	if err := tx.QueryRowContext(ctx, "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key='platform'").Scan(&epoch, &revision); err != nil {
		return FilePage{}, err
	}
	if !contract.IsID(epoch) || revision < 0 {
		return FilePage{}, ErrIncompatible
	}
	after := fileCursor{Context: r.stateID, Binding: s.cursorContext, Module: s.owner, Deleted: request.Deleted, Limit: limit, Epoch: epoch, Revision: revision,
		From: request.CreatedFrom, Until: request.CreatedUntil, Prefix: request.PathPrefix, Extension: request.Extension,
		NewestDeleted: request.NewestDeleted, NewestUpdated: request.NewestUpdated}
	dateFilter, dateArgs := "", []any{}
	if after.From != "" || after.Until != "" {
		from, fromErr := contract.ParseUTCTime(after.From)
		until, untilErr := contract.ParseUTCTime(after.Until)
		if fromErr != nil || untilErr != nil || !from.Before(until) {
			return FilePage{}, errors.New("invalid_argument")
		}
		dateFilter = " AND f.created_at>=? AND f.created_at<?"
		dateArgs = []any{from.Add(time.Second - time.Nanosecond).Unix(), until.Add(time.Second - time.Nanosecond).Unix()}
	}
	scopeFilter, scopeArgs := dateFilter, dateArgs
	if after.Extension != "" {
		if !fileExtensionPattern.MatchString(after.Extension) {
			return FilePage{}, errors.New("invalid_argument")
		}
		scopeFilter += " AND f.file_extension=?"
		scopeArgs = append(scopeArgs, after.Extension)
	}
	order := "f.created_at,f.file_id"
	// Match the existing managed_files_path index. The slash range selects only children.
	const logicalPath = managedFileLogicalPath
	if after.Prefix != "" {
		if !validDataPath(after.Prefix) {
			return FilePage{}, errors.New("invalid_argument")
		}
		scopeFilter += " AND " + logicalPath + ">=? AND " + logicalPath + "<?"
		scopeArgs = append(scopeArgs, after.Prefix+"/", after.Prefix+"0")
		order = logicalPath
	}
	timeColumn := "f.created_at"
	if scanning {
		order = "f.updated_at DESC,f.file_id DESC"
		timeColumn = "f.updated_at"
		after.QueryDigest = digest([]byte(request.BodyQuery))
	} else if after.NewestUpdated {
		order = "v.created_at DESC,v.version_id DESC"
	} else if after.NewestDeleted {
		order = "v.created_at DESC,f.file_id DESC"
	}
	predicate := scopeFilter
	args := append([]any{s.owner}, scopeArgs...)
	if request.Cursor != nil {
		if len(*request.Cursor) > 4096 {
			return FilePage{}, errors.New("invalid_argument")
		}
		encoded, err := base64.URLEncoding.Strict().DecodeString(*request.Cursor)
		var cursor fileCursor
		if err != nil || contract.Decode(encoded, &cursor) != nil || cursor.QueryDigest != after.QueryDigest || cursor.Context != after.Context || cursor.Binding != after.Binding || cursor.Module != after.Module || cursor.Deleted != after.Deleted || cursor.NewestDeleted != after.NewestDeleted || cursor.NewestUpdated != after.NewestUpdated || cursor.Limit != after.Limit || cursor.From != after.From || cursor.Until != after.Until || cursor.Prefix != after.Prefix || cursor.Extension != after.Extension || !contract.IsID(cursor.FileID) {
			return FilePage{}, errors.New("invalid_argument")
		}
		if cursor.Epoch != epoch || cursor.Revision != revision {
			return FilePage{}, ErrConflict
		}
		after.Created, after.FileID = cursor.Created, cursor.FileID
		if scanning {
			predicate += " AND (f.updated_at,f.file_id)<(?,?)"
			args = append(args, cursor.Created, cursor.FileID)
		} else if after.NewestUpdated {
			if !contract.IsID(cursor.VersionID) {
				return FilePage{}, errors.New("invalid_argument")
			}
			predicate += " AND (v.created_at<? OR (v.created_at=? AND v.version_id<?))"
			args = append(args, cursor.Created, cursor.Created, cursor.VersionID)
		} else if after.NewestDeleted {
			predicate += " AND (v.created_at<? OR (v.created_at=? AND f.file_id<?))"
			args = append(args, cursor.Created, cursor.Created, cursor.FileID)
		} else if after.Prefix == "" {
			predicate += " AND (f.created_at>? OR (f.created_at=? AND f.file_id>?))"
			args = append(args, cursor.Created, cursor.Created, cursor.FileID)
		} else {
			if !validDataPath(cursor.Path) || !strings.HasPrefix(strings.ToLower(cursor.Path), strings.ToLower(after.Prefix)+"/") {
				return FilePage{}, errors.New("invalid_argument")
			}
			predicate += " AND " + logicalPath + ">?"
			args = append(args, cursor.Path)
		}
	}
	deleted := "NULL"
	if request.Deleted {
		deleted = "NOT NULL"
	}
	state, err := s.collectionState(ctx, tx)
	if err != nil {
		return FilePage{}, err
	}
	totals := s.fileListTotals
	if totals.proof != s.fileCollectionProof || totals.deleted != request.Deleted || totals.from != after.From || totals.until != after.Until || totals.prefix != after.Prefix || totals.extension != after.Extension {
		totals = fileListObservation{proof: s.fileCollectionProof, from: after.From, until: after.Until, prefix: after.Prefix, extension: after.Extension, deleted: request.Deleted}
		if err := tx.QueryRowContext(ctx, "SELECT count(*),count(*) FILTER (WHERE EXISTS (SELECT 1 FROM sync_entity_clock c WHERE c.domain='platform' AND c.type='managed-file' AND c.entity_id=f.file_id AND json_array_length(CAST(c.conflicts AS TEXT))>0)) "+
			"FROM managed_files f WHERE f.module_key=? AND f.deleted_at IS "+deleted+scopeFilter, append([]any{s.owner}, scopeArgs...)...).Scan(&totals.count, &totals.conflictCount); err != nil {
			return FilePage{}, err
		}
		s.fileListTotals = totals
	}
	page := FilePage{State: state, TotalCount: totals.count, ConflictCount: totals.conflictCount, Items: make([]FileMetadata, 0, limit)}
	args = append(args, limit+1)
	rows, err := tx.QueryContext(ctx, "SELECT "+managedFileColumns+","+timeColumn+" FROM managed_files f "+
		"JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision LEFT JOIN file_objects o ON o.object_id=v.object_id "+
		"WHERE f.module_key=? AND f.deleted_at IS "+deleted+predicate+" ORDER BY "+order+" LIMIT ?", args...)
	if err != nil {
		return FilePage{}, err
	}
	defer rows.Close()
	var totalBytes int64
	var pending bool
	var controls []fileControl
	for len(page.Items) < limit && rows.Next() {
		var created int64
		record, err := scanManagedFileRecord(rows, &created)
		if err != nil {
			return FilePage{}, errors.Join(ErrIncompatible, err)
		}
		item := metadata(record.control)
		if budget > 0 && len(page.Items) > 0 && totalBytes+item.Size > budget {
			pending = true
			break
		}
		totalBytes += item.Size
		if scanning {
			controls = append(controls, record.control)
		}
		if dateFilter != "" {
			item.CreatedAt = time.Unix(created, 0).UTC().Format("2006-01-02T15:04:05.000Z")
		}
		page.Items = append(page.Items, item)
		after.Created, after.FileID = created, item.FileID
		if after.NewestUpdated && !scanning {
			after.Created, after.VersionID = record.created, item.VersionID
		} else if after.NewestDeleted {
			after.Created = record.created
		} else if after.Prefix != "" {
			after.Path = item.Path
		}
	}
	more := pending || rows.Next()
	if err := rows.Close(); err != nil {
		return FilePage{}, err
	}
	if err := rows.Err(); err != nil {
		return FilePage{}, err
	}
	for _, item := range page.Items {
		if err := r.requireSyncFileVisible(ctx, tx, item.FileID); err != nil {
			return FilePage{}, err
		}
	}
	if scanning {
		matches := page.Items[:0]
		needle := strings.ToLower(request.BodyQuery)
		for i, c := range controls {
			if err := ctx.Err(); err != nil {
				return FilePage{}, err
			}
			if c.MIME == nil || *c.MIME != "text/markdown" {
				continue
			}
			body, err := r.fileObjectBytes(&c)
			if err != nil {
				return FilePage{}, err
			}
			if noteCandidate(body, needle) {
				matches = append(matches, page.Items[i])
			}
		}
		page.Items = matches
	}
	if more {
		encoded, err := json.Marshal(after)
		if err != nil {
			return FilePage{}, err
		}
		cursor := base64.URLEncoding.EncodeToString(encoded)
		page.NextCursor = &cursor
	}
	if err := s.allowed(false); err != nil {
		return FilePage{}, err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return FilePage{}, err
	}
	return page, tx.Commit()
}

func fileRange(content []byte, offset int64, encoding string, maxTextBytes int) ([]byte, int, error) {
	return fileRangeChecked(content, offset, encoding, maxTextBytes, false)
}

func fileRangeChecked(content []byte, offset int64, encoding string, maxTextBytes int, verified bool) ([]byte, int, error) {
	if offset < 0 || encoding != "" && encoding != "base64" && encoding != "utf8" ||
		maxTextBytes < 0 || maxTextBytes > MaxFileFrameBytes || maxTextBytes != 0 && encoding != "utf8" {
		return nil, 0, errors.New("invalid_argument")
	}
	if offset > int64(len(content)) {
		return nil, 0, errors.New("invalid_argument")
	}
	start := int(offset)
	end := min(start+MaxFileFrameBytes, len(content))
	if encoding == "utf8" {
		if !verified && !utf8.Valid(content) || start < len(content) && !utf8.RuneStart(content[start]) {
			return nil, 0, errors.New("invalid_argument")
		}
		end = start
		if maxTextBytes > 0 {
			escaped := 0
			for end < len(content) {
				character, size := utf8.DecodeRune(content[end:])
				wire := size
				switch {
				case character < 0x20 || character == '<' || character == '>' || character == '&' || character == '\u2028' || character == '\u2029':
					wire = 6
				case character == '"' || character == '\\':
					wire = 2
				}
				if end-start+size > maxTextBytes || escaped+wire > 12*1024 {
					break
				}
				escaped += wire
				end += size
			}
			if end == start && end < len(content) {
				return nil, 0, errors.New("invalid_argument")
			}
			return content[start:end], end, nil
		}
		units := 0
		for end < len(content) {
			rune, size := utf8.DecodeRune(content[end:])
			width := 1
			if rune > 0xffff {
				width = 2
			}
			if units+width > 2048 {
				break
			}
			units += width
			end += size
		}
	}
	return content[start:end], end, nil
}
