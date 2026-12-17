package storage

import (
	"context"
	"database/sql"
	"errors"
)

func (r *Root) SyncPendingCount(ctx context.Context) (int, error) {
	var count int
	err := r.db["state"].QueryRowContext(ctx, "SELECT count(*) FROM sync_outbox WHERE status!='terminal'").Scan(&count)
	return count, err
}

type SyncProgress struct {
	Pending       int
	Attention     bool
	LastConfirmed int64
}

func (r *Root) SyncProgress(ctx context.Context, epoch string) (SyncProgress, error) {
	var value SyncProgress
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return value, err
	}
	defer tx.Rollback()
	if err = syncCounts.ensure(ctx, tx); err != nil {
		return value, err
	}
	err = tx.QueryRowContext(ctx, "SELECT "+
		"coalesce((SELECT amount FROM temp.sync_counts WHERE space='' AND epoch=?2 AND domain='' AND state='send'),0) + "+
		"CASE WHEN pending_entry IS NOT NULL OR visible_seq<latest_seq THEN 1 ELSE 0 END,"+
		"(EXISTS(SELECT 1 FROM sync_outbox WHERE epoch=?2 AND status='blocked') OR "+
		"coalesce(json_array_length(CAST(held_entries AS TEXT)),0)>0 OR "+
		"EXISTS(SELECT 1 FROM temp.sync_counts WHERE space='' AND epoch='' AND domain='' AND state='attention' AND amount>0)),last_confirmed_at "+
		"FROM sync_cursor WHERE space_id=?1 AND epoch=?2", r.spaceID, epoch).
		Scan(&value.Pending, &value.Attention, &value.LastConfirmed)
	if errors.Is(err, sql.ErrNoRows) {
		return value, ErrIncompatible
	}
	if err == nil {
		err = tx.Commit()
	}
	return value, err
}
