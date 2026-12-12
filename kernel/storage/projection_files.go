package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"maps"
	"slices"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type ProjectionFiles struct {
	root       *Root
	files      map[string]fileControl
	ids        []string
	state      string
	cachedHash string
	cachedBody []byte
	source     func(fileControl) ([]byte, error)
}

func (filesView *ProjectionFiles) Read(method string, input json.RawMessage) (any, error) {
	switch method {
	case "files.list":
		var request FileListRequest
		if contract.Decode(input, &request) != nil || request.Limit < 1 || request.Limit > 20 {
			return nil, ErrForbidden
		}
		start := 0
		if request.Cursor != nil {
			var err error
			start, err = strconv.Atoi(*request.Cursor)
			if err != nil || start <= 0 || start >= len(filesView.ids) {
				return nil, ErrForbidden
			}
		}
		end := min(start+request.Limit, len(filesView.ids))
		page := FilePage{State: filesView.state, Items: make([]FileMetadata, 0, end-start), TotalCount: int64(len(filesView.ids))}
		for _, id := range filesView.ids[start:end] {
			page.Items = append(page.Items, metadata(filesView.files[id]))
		}
		if end < len(filesView.ids) {
			next := strconv.Itoa(end)
			page.NextCursor = &next
		}
		return page, nil
	case "files.read", "files.read.chunk":
		var request FileChunkRequest
		if contract.Decode(input, &request) != nil || request.Encoding != "utf8" || request.Offset < 0 {
			return nil, ErrForbidden
		}
		control, exists := filesView.files[request.FileID]
		if !exists || request.Revision != nil && control.ExpectedRevision+1 != *request.Revision {
			return nil, ErrNotFound
		}
		if filesView.cachedHash != control.ContentHash {
			read := filesView.source
			if read == nil {
				read = func(control fileControl) ([]byte, error) { return filesView.root.fileObjectBytes(&control) }
			}
			body, err := read(control)
			if err != nil {
				return nil, err
			}
			filesView.cachedHash, filesView.cachedBody = control.ContentHash, body
		}
		if method == "files.read" {
			if len(filesView.cachedBody) > MaxFileFrameBytes {
				return nil, ErrBodyTooLarge
			}
			return fileContent(control, filesView.cachedBody, "utf8")
		}
		piece, end, err := fileRange(filesView.cachedBody, request.Offset, "utf8", request.MaxTextBytes)
		if err != nil {
			return nil, err
		}
		result, err := fileContent(control, piece, "utf8")
		if err != nil {
			return nil, err
		}
		chunk := FileChunkResult{FileReadResult: result, Offset: request.Offset}
		if end < len(filesView.cachedBody) {
			next := int64(end)
			chunk.NextOffset = &next
		}
		return chunk, nil
	default:
		return nil, ErrForbidden
	}
}

func (r *Root) projectionFiles(ctx context.Context, tx *sql.Tx, owner string) (*ProjectionFiles, error) {
	state, err := r.fileCollectionState(ctx, tx, owner)
	if err != nil {
		return nil, err
	}
	rows, err := tx.QueryContext(ctx, "SELECT "+managedFileColumns+
		" FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o ON o.object_id=v.object_id"+
		" WHERE f.module_key=? AND f.deleted_at IS NULL ORDER BY f.file_id", owner)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	files := map[string]fileControl{}
	for rows.Next() {
		record, err := scanManagedFileRecord(rows, nil)
		if err != nil {
			return nil, err
		}
		files[record.control.FileID] = record.control
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return &ProjectionFiles{root: r, files: files, ids: slices.Sorted(maps.Keys(files)), state: state}, nil
}
