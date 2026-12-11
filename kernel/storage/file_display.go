package storage

import (
	"context"
	"encoding/json"
	"errors"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// Use the existing device-local projection table with a scope reserved for this source format.
const (
	fileDisplayScope      = "file-display-v1:"
	fileBranchScope       = "file-branch-v1:"
	maxFileDisplayPayload = 4096
)

type FileDisplay struct {
	Title string  `json:"title"`
	Icon  *string `json:"icon"`
}

func (display FileDisplay) valid() bool {
	return len(display.Title) <= 640 && utf8.ValidString(display.Title) &&
		(display.Icon == nil || len(*display.Icon) <= 256 && utf8.ValidString(*display.Icon) && len(utf16.Encode([]rune(*display.Icon))) <= 64)
}

type FileSummary struct {
	FileMetadata
	Display *FileDisplay `json:"display,omitempty"`
}

func (s *Session) FileSummaries(ctx context.Context, ids []string) ([]FileSummary, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.FileSearchAllowed() {
		return nil, ErrForbidden
	}
	if len(ids) < 1 || len(ids) > 5 {
		return nil, errors.New("invalid_argument")
	}
	db := r.db["state"]
	if err := r.guardState(ctx, db); err != nil {
		return nil, err
	}
	items := make([]FileSummary, 0, len(ids))
	for _, id := range ids {
		if !contract.IsID(id) {
			return nil, errors.New("invalid_argument")
		}
		record, err := s.fileRecord(ctx, db, "f.file_id=? AND v.revision=f.revision", id)
		if errors.Is(err, ErrNotFound) || errors.Is(err, ErrConflict) {
			continue
		}
		if err != nil {
			return nil, err
		}
		if !record.control.ContentDeleted {
			items = append(items, FileSummary{metadata(record.control), s.readFileDisplay(ctx, record.control)})
		}
	}
	if !s.FileSearchAllowed() {
		return nil, ErrForbidden
	}
	if err := r.guardState(ctx, db); err != nil {
		return nil, err
	}
	return items, nil
}

type FileDisplayUpdate struct {
	FileID      string `json:"fileId"`
	VersionID   string `json:"versionId"`
	ContentHash string `json:"contentHash"`
	FileDisplay
	Tags   *[]string          `json:"tags,omitempty"`
	Branch *FileDisplayBranch `json:"branch,omitempty"`
}

type FileDisplayBranch struct {
	ParentID string `json:"parentId"`
	Updated  string `json:"updated"`
}

type storedFileDisplay struct {
	VersionID   string    `json:"versionId"`
	ContentHash string    `json:"contentHash"`
	Icon        *string   `json:"icon"`
	Tags        *[]string `json:"tags,omitempty"`
	Updated     string    `json:"updated,omitempty"`
}

func (s *Session) readFileDisplay(ctx context.Context, file fileControl) *FileDisplay {
	var display FileDisplay
	var payload string
	err := s.root.db["index"].QueryRowContext(ctx, "SELECT title,plain_text FROM domain_search_entities "+
		"WHERE owner_domain_key=? AND owner_entity_type_key='platform:managed-file' AND entity_id=? "+
		"AND length(CAST(title AS BLOB))<=640 AND length(CAST(plain_text AS BLOB))<=?", fileDisplayScope+s.owner, file.FileID, maxFileDisplayPayload).Scan(&display.Title, &payload)
	var stored storedFileDisplay
	if err != nil || contract.Decode([]byte(payload), &stored) != nil || stored.VersionID != file.VersionID || stored.ContentHash != file.ContentHash {
		return nil
	}
	display.Icon = stored.Icon
	if !display.valid() {
		return nil
	}
	return &display
}

func (s *Session) CacheFileDisplays(ctx context.Context, items []FileDisplayUpdate) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.FileSearchAllowed() {
		return ErrForbidden
	}
	if len(items) < 1 || len(items) > 5 {
		return errors.New("invalid_argument")
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	db := r.db["index"]
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	// A known local projection write does not invalidate admitted full-text rows.
	index := r.fileIndex
	var before, pending indexCookie
	if index != nil && index.known {
		if before, err = readIndexCookie(ctx, tx); err != nil {
			return err
		}
	}
	for _, item := range items {
		if !contract.IsID(item.FileID) || !contract.IsID(item.VersionID) || !bareHashPattern.MatchString(item.ContentHash) || !item.FileDisplay.valid() {
			return errors.New("invalid_argument")
		}
		record, err := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", item.FileID)
		if err != nil {
			return err
		}
		file := record.control
		if file.ContentDeleted || file.VersionID != item.VersionID || file.ContentHash != item.ContentHash {
			return ErrConflict
		}
		if item.Tags != nil {
			if len(*item.Tags) > 8 {
				return errors.New("invalid_argument")
			}
			for _, tag := range *item.Tags {
				if !utf8.ValidString(tag) || len(utf16.Encode([]rune(tag))) > 64 {
					return errors.New("invalid_argument")
				}
			}
		}
		display := storedFileDisplay{VersionID: file.VersionID, ContentHash: file.ContentHash, Icon: item.Icon, Tags: item.Tags}
		if item.Branch != nil {
			if (item.Branch.ParentID != "" && !contract.IsID(item.Branch.ParentID)) || item.Branch.ParentID == item.FileID || item.Tags == nil {
				return errors.New("invalid_argument")
			}
			if _, err := contract.ParseUTCTime(item.Branch.Updated); err != nil {
				return errors.New("invalid_argument")
			}
			display.Updated = item.Branch.Updated
		}
		payload, err := json.Marshal(display)
		if err != nil {
			return err
		}
		if len(payload) > maxFileDisplayPayload {
			return errors.New("invalid_argument")
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO domain_search_entities(owner_domain_key,owner_entity_type_key,root_entity_id,entity_kind,entity_id,title,plain_text,root_updated_at) "+
			"VALUES(?,'platform:managed-file',?,'root',?,?,?,?) ON CONFLICT(owner_domain_key,entity_id) DO UPDATE SET "+
			"title=excluded.title,plain_text=excluded.plain_text,root_updated_at=excluded.root_updated_at "+
			"WHERE title<>excluded.title OR plain_text<>excluded.plain_text OR root_updated_at<>excluded.root_updated_at",
			fileDisplayScope+s.owner, file.FileID, file.FileID, item.Title, string(payload), record.created); err != nil {
			return err
		}
		if item.Branch != nil {
			if _, err := tx.ExecContext(ctx, `INSERT INTO domain_search_entities
				(owner_domain_key,owner_entity_type_key,root_entity_id,entity_kind,entity_id,block_id,title,plain_text,root_updated_at)
				VALUES(?,'platform:managed-file',?,'block',?,?,?,?,?)
				ON CONFLICT(owner_domain_key,entity_id) DO UPDATE SET root_entity_id=excluded.root_entity_id,
				title=excluded.title,plain_text=excluded.plain_text,root_updated_at=excluded.root_updated_at
				WHERE root_entity_id<>excluded.root_entity_id OR title<>excluded.title OR plain_text<>excluded.plain_text OR root_updated_at<>excluded.root_updated_at`,
				fileBranchScope+s.owner, item.Branch.ParentID, file.FileID, file.FileID, item.Title, string(payload), record.created); err != nil {
				return err
			}
		}
	}
	if !s.FileSearchAllowed() {
		return ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	preserveIndex := index != nil && index.known && before == index.cookie
	if preserveIndex {
		if pending, err = readIndexCookie(ctx, tx); err != nil {
			return err
		}
	}
	if err := tx.Commit(); err != nil {
		return err
	}
	if preserveIndex && pending.Data == before.Data && pending.Schema == before.Schema {
		if after, err := readIndexCookie(ctx, db); err == nil && after == pending {
			index.cookie = after
		}
	}
	return nil
}
