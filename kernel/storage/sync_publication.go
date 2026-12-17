package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type publicationTarget struct {
	File, Version, Object, Hash, Previous string
}

type publicationItem struct {
	Sequence        syncv1.Sequence
	Writer, Request string
	End             int
	Targets         []publicationTarget
}

type syncPublication struct {
	syncv1.Entry
	ID     string
	Epoch  string
	Before syncv1.Sequence
	Items  []publicationItem
	Hub    bool
	Hashes []string `json:"hashes,omitempty"`
}

func requireOne(result sql.Result, err error) error {
	if err != nil {
		return err
	}
	n, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if n != 1 {
		return ErrConflict
	}
	return nil
}

func (r *Root) publicationTargets(ctx context.Context, db stateReader, units []syncv1.CommittedUnit) ([]publicationTarget, error) {
	var targets []publicationTarget
	for _, unit := range units {
		for _, change := range unit.Changes {
			if change.Wire() != "platform:managed-file" {
				continue
			}
			t := publicationTarget{File: change.ID}
			if err := db.QueryRowContext(ctx, `SELECT v.version_id,v.object_id,o.content_hash,coalesce(v.previous_version_id,'')
FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND f.revision=v.revision
JOIN file_objects o ON o.object_id=v.object_id WHERE f.file_id=?`, change.ID).Scan(&t.Version, &t.Object, &t.Hash, &t.Previous); err != nil {
				return nil, err
			}
			targets = append(targets, t)
		}
	}
	return targets, nil
}

func (r *Root) queuePublication(ctx context.Context, tx *sql.Tx, epoch string, before syncv1.Sequence, entries []syncv1.Entry, hub bool) error {
	id, err := contract.NewID()
	if err != nil {
		return err
	}
	queue := syncPublication{ID: id, Epoch: epoch, Before: before, Hub: hub}
	for _, entry := range entries {
		targets, err := r.publicationTargets(ctx, tx, entry.Units)
		if err != nil {
			return err
		}
		queue.Seq = entry.Seq
		queue.Units = append(queue.Units, entry.Units...)
		queue.Items = append(queue.Items, publicationItem{entry.Seq, entry.WriterID, entry.RequestID, len(queue.Units), targets})
	}
	stored := queue
	span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan)
	if hub && span != nil && len(span.bodies) == len(entries) {
		for _, entry := range entries {
			body := span.bodies[entry.Seq]
			if len(body) == 0 || entry.WriterID == r.localDeviceID {
				break
			}
			stored.Hashes = append(stored.Hashes, digest(body))
		}
		if len(stored.Hashes) == len(entries) {
			stored.Units = nil
			queue.Hashes = stored.Hashes
		} else {
			stored.Hashes = nil
		}
	}
	raw, err := marshalSyncValue(stored)
	if err != nil {
		return err
	}
	if span != nil {
		span.raw, span.pending = raw, queue
	}
	return requireOne(tx.ExecContext(ctx, "UPDATE sync_cursor SET pending_entry=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry IS NULL", raw, r.spaceID, epoch, before))
}

func (r *Root) publicationEntries(ctx context.Context, db stateReader, q syncPublication, epoch string, before syncv1.Sequence) ([]syncv1.Entry, error) {
	if q.ID == "" && q.Items == nil && !q.Hub && q.Seq > 0 && q.Seq >= before {
		return []syncv1.Entry{q.Entry}, nil
	}
	if !contract.IsID(q.ID) || q.Epoch != epoch || q.Before != before || len(q.Items) == 0 || !q.Hub && q.Seq < before {
		return nil, ErrConflict
	}
	var entries []syncv1.Entry
	start := 0
	for i, item := range q.Items {
		if item.End < start || item.End > len(q.Units) || i > 0 && item.Sequence != q.Items[i-1].Sequence+1 {
			return nil, ErrIncompatible
		}
		units := q.Units[start:item.End]
		targets, err := r.publicationTargets(ctx, db, units)
		if err != nil {
			return nil, err
		}
		if !reflect.DeepEqual(item.Targets, targets) {
			return nil, ErrConflict
		}
		entries = append(entries, syncv1.Entry{Seq: item.Sequence, WriterID: item.Writer, RequestID: item.Request, Units: units})
		start = item.End
	}
	if start != len(q.Units) || entries[len(entries)-1].Seq != q.Seq {
		return nil, ErrIncompatible
	}
	return entries, nil
}

func (r *Root) finishSyncClientPublication(ctx context.Context, epoch string) error {
	if r.publicationIO != nil {
		return ErrConflict
	}
	var pending []byte
	var before syncv1.Sequence
	db := r.db["state"]
	err := db.QueryRowContext(ctx, "SELECT pending_entry,last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&pending, &before)
	if errors.Is(err, sql.ErrNoRows) {
		return nil
	}
	if err != nil || pending == nil {
		return err
	}
	var queue syncPublication
	var bodies map[syncv1.Sequence][]byte
	if span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan); span != nil && span.raw != nil && bytes.Equal(pending, span.raw) {
		queue = span.pending
		bodies = span.bodies
		span.raw, span.pending = nil, syncPublication{}
	} else if json.Unmarshal(pending, &queue) != nil {
		return ErrIncompatible
	}
	if len(queue.Hashes) != 0 {
		if !queue.Hub || len(queue.Hashes) != len(queue.Items) {
			return ErrIncompatible
		}
		if bodies == nil {
			if len(queue.Units) != 0 {
				return ErrIncompatible
			}
			bodies = make(map[syncv1.Sequence][]byte)
			for i, item := range queue.Items {
				var raw []byte
				if err := db.QueryRowContext(ctx, "SELECT body FROM hub_sync_log WHERE server_seq=? AND published=0 AND writer_id=? AND request_id=?", item.Sequence, item.Writer, item.Request).Scan(&raw); err != nil {
					return err
				}
				var entry syncv1.Entry
				if digest(raw) != queue.Hashes[i] || json.Unmarshal(raw, &entry) != nil || entry.Seq != item.Sequence || entry.WriterID != item.Writer || entry.RequestID != item.Request || len(entry.Units) == 0 || len(queue.Units)+len(entry.Units) != item.End {
					return ErrIncompatible
				}
				queue.Units = append(queue.Units, entry.Units...)
				bodies[item.Sequence] = raw
			}
		}
	}
	entries, err := r.publicationEntries(ctx, db, queue, epoch, before)
	if err != nil {
		return err
	}
	if err = r.fileWriteCheckpoint(ctx, "before-sync-file-publication"); err != nil {
		return err
	}
	if span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan); span != nil {
		span.queued = true
		defer func() { span.queued = false }()
	}
	if err = r.publishSyncFiles(ctx, queue.Units); err != nil {
		return err
	}
	if err = r.fileWriteCheckpoint(ctx, "sync-before-watermark"); err != nil {
		return err
	}
	begin := syncv1.Measure(ctx, "state.begin")
	tx, err := db.BeginTx(ctx, nil)
	begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	if _, err = r.publicationEntries(ctx, tx, queue, epoch, before); err != nil {
		return err
	}
	after := queue.Seq
	if queue.Hub {
		after = before
		for _, entry := range entries {
			body := bodies[entry.Seq]
			if body == nil {
				body, err = syncv1.Encode(entry)
				if err != nil {
					return err
				}
			}
			if err = markPublished(ctx, tx, entry.Seq, body); err != nil {
				return err
			}
		}
		if err = r.advanceSyncVisible(ctx, tx, epoch); err != nil {
			return err
		}
	}
	if err = requireOne(tx.ExecContext(ctx, "UPDATE sync_cursor SET last_applied_seq=?,pending_entry=NULL,last_confirmed_at=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry=?", after, time.Now().UnixMilli(), r.spaceID, epoch, before, pending)); err != nil {
		return err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	if err = syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) }); err != nil {
		return err
	}
	for _, entry := range entries {
		r.publishSyncState(ctx, entry)
	}
	return nil
}

func markPublished(ctx context.Context, tx *sql.Tx, seq syncv1.Sequence, body []byte) error {
	return requireOne(tx.ExecContext(ctx, "UPDATE hub_sync_log SET published=1 WHERE server_seq=? AND published=0 AND body=?", seq, body))
}
