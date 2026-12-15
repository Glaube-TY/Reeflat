package storage

import (
	"context"
	"database/sql"
	"errors"
)

func (r *Root) requireConflictFile(ctx context.Context, db stateReader, module, id string) error {
	var owner string
	err := db.QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", id).Scan(&owner)
	if errors.Is(err, sql.ErrNoRows) {
		return nil
	}
	if err != nil {
		return err
	}
	if owner != module {
		return ErrForbidden
	}
	if err := r.requireSyncFileVisible(ctx, db, id); err != nil {
		return err
	}
	return r.requireNoSharedConflict(ctx, db, "platform:managed-file", id)
}

const syncUnpublishedFileQuery = "SELECT json_extract(c.value,'$.entityId') AS file_id FROM hub_sync_log l,json_each(CAST(l.body AS TEXT),'$.units') u,json_each(u.value,'$.changes') c " +
	"WHERE l.published=0 AND l.writer_id<>? AND json_extract(c.value,'$.type')='managed-file' " +
	"UNION ALL SELECT json_extract(c.value,'$.entityId') AS file_id FROM sync_cursor s,json_each(CAST(s.pending_entry AS TEXT),'$.units') u,json_each(u.value,'$.changes') c " +
	"WHERE s.space_id=? AND json_extract(c.value,'$.type')='managed-file'"

func (r *Root) syncUnpublishedFiles(ctx context.Context, db sqlQueryer) (map[string]bool, error) {
	rows, err := queryRows(ctx, db, syncUnpublishedFileQuery, r.localDeviceID, r.spaceID)
	if err != nil {
		return nil, err
	}
	files := make(map[string]bool, len(rows))
	for _, item := range rows {
		id, ok := item.(map[string]any)["file_id"].(string)
		if !ok {
			return nil, ErrIncompatible
		}
		files[id] = true
	}
	return files, nil
}

func (r *Root) requireSyncFileVisible(ctx context.Context, db stateReader, id string) error {
	if r.closed.Load() {
		return ErrForbidden
	}
	var pending bool
	if err := db.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM ("+syncUnpublishedFileQuery+") WHERE file_id=?)", r.localDeviceID, r.spaceID, id).Scan(&pending); err != nil {
		return err
	}
	if pending {
		return ErrUnknown
	}
	return nil
}
