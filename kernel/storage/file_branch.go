package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileBranchRequest struct {
	ParentID  string `json:"parentId"`
	Extension string `json:"fileExtension"`
	MIME      string `json:"mime"`
	State     string `json:"state,omitempty"`
	Limit     int    `json:"limit"`
	Offset    int    `json:"offset,omitempty"`
}

type fileBranchHead struct {
	FileID      string `json:"fileId"`
	VersionID   string `json:"versionId"`
	Revision    int64  `json:"revision"`
	ContentHash string `json:"contentHash,omitempty"`
}

type fileBranchRow struct {
	fileBranchHead
	FileDisplay
	Tags    []string `json:"tags"`
	Updated string   `json:"updated"`
}

type FileBranchPage struct {
	Items      []fileBranchRow  `json:"items"`
	Missing    []fileBranchHead `json:"missing"`
	State      string           `json:"state"`
	TotalCount int              `json:"totalCount"`
	Conflicted bool             `json:"conflicted"`
}

type fileBranchCoverage struct {
	key    string
	counts map[string]int
}

const branchFileTables = `JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision
	JOIN file_objects o ON o.object_id=v.object_id`
const branchFileScope = `f.module_key=?1 AND f.deleted_at IS NULL AND f.file_extension=?2 AND o.mime=?3`
const branchIndexHead = `d.entity_id=f.file_id AND d.owner_domain_key=?4
	AND d.owner_entity_type_key='platform:managed-file' AND d.entity_kind='block'
	AND CASE WHEN length(CAST(d.plain_text AS BLOB))<=4096 AND json_valid(d.plain_text)
	THEN json_extract(d.plain_text,'$.versionId')=v.version_id AND json_extract(d.plain_text,'$.contentHash')=o.content_hash ELSE 0 END`

func (s *Session) FileBranch(ctx context.Context, request FileBranchRequest) (FileBranchPage, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.FileSearchAllowed() {
		return FileBranchPage{}, ErrForbidden
	}
	if request.ParentID != "" && !contract.IsID(request.ParentID) || !fileExtensionPattern.MatchString(request.Extension) ||
		request.MIME == "" || len(request.MIME) > 128 || request.Limit < 1 || request.Limit > 5 || request.Offset < 0 {
		return FileBranchPage{}, errors.New("invalid_argument")
	}
	indexVersion, err := readIndexCookie(ctx, r.db["index"])
	if err != nil {
		return FileBranchPage{}, err
	}
	conn, releaseIndex, err := r.attachFileDisplayIndex(ctx)
	if err != nil {
		return FileBranchPage{}, err
	}
	defer releaseIndex()
	tx, err := conn.BeginTx(ctx, nil)
	if err != nil {
		return FileBranchPage{}, err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return FileBranchPage{}, err
	}
	version, err := s.collectionState(ctx, tx)
	if err != nil {
		return FileBranchPage{}, err
	}
	proof, err := json.Marshal([]any{s.cursorContext, version, request.Extension, request.MIME, indexVersion})
	if err != nil {
		return FileBranchPage{}, err
	}
	coverage := &s.fileBranchCoverage
	key := digest(proof)
	page := FileBranchPage{Items: []fileBranchRow{}, Missing: []fileBranchHead{}, State: digest([]byte(key + request.ParentID))}
	if request.State != "" && request.State != page.State {
		return FileBranchPage{}, ErrConflict
	}
	scope := []any{s.owner, request.Extension, request.MIME, fileBranchScope + s.owner}
	if coverage.key != key {
		*coverage = fileBranchCoverage{}
		err := tx.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM managed_files f `+branchFileTables+
			` JOIN sync_entity_clock c ON c.domain='platform' AND c.type='managed-file' AND c.entity_id=f.file_id
			WHERE `+branchFileScope+` AND json_array_length(CAST(c.conflicts AS TEXT))>0)`, scope[:3]...).Scan(&page.Conflicted)
		if err != nil || page.Conflicted {
			return page, err
		}
		rows, err := tx.QueryContext(ctx, `SELECT f.file_id,v.version_id,f.revision,o.content_hash
			FROM managed_files f `+branchFileTables+` WHERE `+branchFileScope+
			` AND NOT EXISTS(SELECT 1 FROM display_index.domain_search_entities d WHERE `+branchIndexHead+`) LIMIT 5`, scope...)
		if err != nil {
			return FileBranchPage{}, err
		}
		for rows.Next() {
			var head fileBranchHead
			if err := rows.Scan(&head.FileID, &head.VersionID, &head.Revision, &head.ContentHash); err != nil {
				rows.Close()
				return FileBranchPage{}, err
			}
			page.Missing = append(page.Missing, head)
		}
		if err := errors.Join(rows.Err(), rows.Close()); err != nil || len(page.Missing) != 0 {
			return page, err
		}
		*coverage = fileBranchCoverage{key: key, counts: make(map[string]int)}
	}
	from := ` FROM display_index.domain_search_entities d
		JOIN managed_files f ON f.file_id=d.entity_id ` + branchFileTables +
		` WHERE d.root_entity_id=?5 AND ` + branchFileScope + ` AND ` + branchIndexHead
	scope = append(scope, request.ParentID)
	count, known := coverage.counts[request.ParentID]
	if !known {
		if err := tx.QueryRowContext(ctx, "SELECT count(*)"+from, scope...).Scan(&count); err != nil {
			return FileBranchPage{}, err
		}
		coverage.counts[request.ParentID] = count
	}
	page.TotalCount = count
	rows, err := tx.QueryContext(ctx, "SELECT f.file_id,f.revision,d.title,d.plain_text"+from+
		" ORDER BY d.title COLLATE NOCASE,d.entity_id LIMIT ?6 OFFSET ?7", append(scope, request.Limit, request.Offset)...)
	if err != nil {
		return FileBranchPage{}, err
	}
	defer rows.Close()
	for rows.Next() {
		var row fileBranchRow
		var source string
		var display storedFileDisplay
		if err := rows.Scan(&row.FileID, &row.Revision, &row.Title, &source); err != nil {
			return FileBranchPage{}, err
		}
		if err := contract.Decode([]byte(source), &display); err != nil || display.Tags == nil {
			return FileBranchPage{}, errors.Join(ErrIncompatible, err)
		}
		row.VersionID, row.Icon, row.Tags, row.Updated = display.VersionID, display.Icon, *display.Tags, display.Updated
		page.Items = append(page.Items, row)
	}
	if !s.FileSearchAllowed() {
		return FileBranchPage{}, ErrForbidden
	}
	return page, errors.Join(rows.Err(), rows.Close(), r.guardState(ctx, tx))
}
