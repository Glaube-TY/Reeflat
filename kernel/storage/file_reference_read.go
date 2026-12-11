package storage

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileReferenceRequest struct {
	PathPrefix    string  `json:"pathPrefix"`
	ReferenceMIME string  `json:"referenceMime"`
	Extension     string  `json:"fileExtension"`
	MIME          string  `json:"fileMime"`
	SortBy        string  `json:"sortBy"`
	SortOrder     string  `json:"sortOrder"`
	Cursor        *string `json:"cursor,omitempty"`
}

type FileReferencePage struct {
	Items      []FileSummary `json:"items"`
	NextCursor *string       `json:"nextCursor"`
}

type fileReferenceCursor struct {
	Context, Binding, Owner, Epoch string
	Revision                       int64
	Query                          FileReferenceRequest
	Time                           int64
	ID                             string
}

// FileReferenceSummaries lists live own files referenced by <prefix>/<fileId>.json.
func (s *Session) FileReferenceSummaries(ctx context.Context, request FileReferenceRequest) (FileReferencePage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.FileSearchAllowed() {
		return FileReferencePage{}, ErrForbidden
	}
	invalid := errors.New("invalid_argument")
	if !validDataPath(request.PathPrefix) || !fileExtensionPattern.MatchString(request.Extension) ||
		request.ReferenceMIME == "" || len(request.ReferenceMIME) > 255 || request.MIME == "" || len(request.MIME) > 255 {
		return FileReferencePage{}, invalid
	}
	column, tie := "mv.created_at", "mv.version_id"
	switch request.SortBy {
	case "reference":
	case "updated":
		column, tie = "target.updated_at", "target.file_id"
	case "created":
		column, tie = "target.created_at", "target.file_id"
	default:
		return FileReferencePage{}, invalid
	}
	direction, comparison := " DESC", "<"
	switch request.SortOrder {
	case "asc":
		direction, comparison = " ASC", ">"
	case "desc":
	default:
		return FileReferencePage{}, invalid
	}

	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return FileReferencePage{}, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return FileReferencePage{}, err
	}
	queryScope := request
	queryScope.Cursor = nil
	after := fileReferenceCursor{Context: r.stateID, Binding: s.cursorContext, Owner: s.owner, Query: queryScope}
	if err := tx.QueryRowContext(ctx, "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key='platform'").Scan(&after.Epoch, &after.Revision); err != nil {
		return FileReferencePage{}, err
	}
	if !contract.IsID(after.Epoch) || after.Revision < 0 {
		return FileReferencePage{}, ErrIncompatible
	}

	// Sort the indexed reference range using file metadata before loading any display rows.
	query := "SELECT target.file_id,f.file_id," + column + "," + tie +
		" FROM managed_files f JOIN managed_file_versions mv ON mv.file_id=f.file_id AND mv.revision=f.revision" +
		" JOIN file_objects mo ON mo.object_id=mv.object_id" +
		" JOIN managed_files target ON target.module_key=f.module_key AND target.file_id=substr(f.logical_path,length(?)+2,36)" +
		" JOIN managed_file_versions tv ON tv.file_id=target.file_id AND tv.revision=target.revision" +
		" JOIN file_objects objects ON objects.object_id=tv.object_id" +
		" WHERE f.module_key=? AND f.deleted_at IS NULL AND f.file_extension='json' AND mo.mime=?" +
		" AND " + managedFileLogicalPath + ">=? AND " + managedFileLogicalPath + "<?" +
		" AND f.logical_path=?||'/'||target.file_id||'.json'" +
		" AND target.deleted_at IS NULL AND target.file_extension=? AND objects.mime=?"
	prefix := request.PathPrefix
	args := []any{prefix, s.owner, request.ReferenceMIME, prefix + "/", prefix + "0", prefix, request.Extension, request.MIME}
	if request.Cursor != nil {
		if len(*request.Cursor) > 4096 {
			return FileReferencePage{}, invalid
		}
		raw, err := base64.URLEncoding.Strict().DecodeString(*request.Cursor)
		var cursor fileReferenceCursor
		if err != nil || contract.Decode(raw, &cursor) != nil || cursor.Context != after.Context ||
			cursor.Binding != after.Binding || cursor.Owner != after.Owner || !contract.IsID(cursor.ID) {
			return FileReferencePage{}, invalid
		}
		if cursor.Epoch != after.Epoch || cursor.Revision != after.Revision || cursor.Query != after.Query {
			return FileReferencePage{}, ErrConflict
		}
		query += " AND (" + column + "," + tie + ")" + comparison + "(?,?)"
		args = append(args, cursor.Time, cursor.ID)
	}
	const limit = 5
	rows, err := tx.QueryContext(ctx, query+" ORDER BY "+column+direction+","+tie+direction+" LIMIT ?", append(args, limit+1)...)
	if err != nil {
		return FileReferencePage{}, err
	}
	defer rows.Close()
	type match struct{ file, reference string }
	matches := make([]match, 0, limit)
	for len(matches) < limit && rows.Next() {
		var row match
		if err := rows.Scan(&row.file, &row.reference, &after.Time, &after.ID); err != nil {
			return FileReferencePage{}, err
		}
		if !contract.IsID(row.file) || !contract.IsID(row.reference) || !contract.IsID(after.ID) {
			return FileReferencePage{}, ErrIncompatible
		}
		matches = append(matches, row)
	}
	more := rows.Next()
	if err := rows.Close(); err != nil {
		return FileReferencePage{}, err
	}
	if err := rows.Err(); err != nil {
		return FileReferencePage{}, err
	}

	page := FileReferencePage{Items: make([]FileSummary, 0, len(matches))}
	for _, item := range matches {
		if err := r.requireSyncFileVisible(ctx, tx, item.reference); err != nil {
			return FileReferencePage{}, err
		}
		record, err := s.fileRecord(ctx, tx, "f.file_id=? AND v.revision=f.revision", item.file)
		if err != nil {
			return FileReferencePage{}, err
		}
		page.Items = append(page.Items, FileSummary{metadata(record.control), s.readFileDisplay(ctx, record.control)})
	}
	if more {
		encoded, err := json.Marshal(after)
		if err != nil {
			return FileReferencePage{}, err
		}
		cursor := base64.URLEncoding.EncodeToString(encoded)
		page.NextCursor = &cursor
	}
	if err := s.allowed(false); err != nil {
		return FileReferencePage{}, err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return FileReferencePage{}, err
	}
	return page, tx.Commit()
}
