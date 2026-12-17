package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) SyncPull(ctx context.Context, epoch string, after syncv1.Sequence, limit int) (syncv1.Page, error) {
	reply := syncv1.Page{Watermark: syncv1.Watermark{Epoch: epoch}, NextAfterSeq: after, Entries: []json.RawMessage{}}
	if after < 0 || limit < 1 || limit > 128 {
		return reply, &syncv1.ProtocolError{Status: 400, Code: "invalid_request"}
	}
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return reply, err
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return reply, err
	}
	defer tx.Rollback()
	if err = tx.QueryRowContext(ctx, "SELECT visible_seq,floor_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&reply.LatestSeq, &reply.FloorSeq); err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return reply, &syncv1.ProtocolError{Status: 409, Code: "epoch_mismatch"}
		}
		return reply, err
	}
	if after < reply.FloorSeq {
		return reply, nil
	}
	if after > reply.LatestSeq {
		return reply, &syncv1.ProtocolError{Status: 409, Code: "cursor_invalid"}
	}
	rows, err := tx.QueryContext(ctx, "SELECT server_seq,body FROM hub_sync_log WHERE server_seq>? AND server_seq<=? ORDER BY server_seq LIMIT ?", after, reply.LatestSeq, limit)
	if err != nil {
		return reply, err
	}
	defer rows.Close()
	total := 256
	for rows.Next() {
		var sequence syncv1.Sequence
		var body []byte
		if err := rows.Scan(&sequence, &body); err != nil {
			return reply, err
		}
		if sequence != reply.NextAfterSeq+1 {
			return reply, ErrIncompatible
		}
		total += len(body) + 1
		if total > syncv1.MaxPullBytes && len(reply.Entries) > 0 {
			break
		}
		reply.Entries = append(reply.Entries, body)
		reply.NextAfterSeq = sequence
	}
	reply.HasMore = reply.NextAfterSeq < reply.LatestSeq
	return reply, rows.Err()
}

func (r *Root) SyncCheckpoint(ctx context.Context, epoch string, sequence syncv1.Sequence, after string, limit int) (syncv1.BaselinePage, string, error) {
	reply := syncv1.BaselinePage{Epoch: epoch, CheckpointSeq: sequence, Entities: []syncv1.Entity{}}
	if limit < 1 || limit > 128 {
		return reply, "", &syncv1.ProtocolError{Status: 400, Code: "invalid_request"}
	}
	var domain, kind, id string
	if after != "" {
		parts := strings.Split(after, ":")
		if len(parts) != 3 {
			return reply, "", &syncv1.ProtocolError{Status: 400, Code: "invalid_request"}
		}
		domain, kind, id = parts[0], parts[1], parts[2]
	}
	mark, err := r.SyncWatermark(ctx, epoch)
	if err != nil {
		return reply, "", err
	}
	if sequence <= 0 || sequence > mark.FloorSeq {
		return reply, "", &syncv1.ProtocolError{Status: 410, Code: "baseline_expired"}
	}
	rows, err := r.db["state"].QueryContext(ctx, "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=? AND (domain,type,entity_id)>(?,?,?) ORDER BY domain,type,entity_id LIMIT ?", sequence, domain, kind, id, limit+1)
	if err != nil {
		return reply, "", err
	}
	defer rows.Close()
	bytes := 256
	for rows.Next() {
		var raw []byte
		if err := rows.Scan(&raw); err != nil {
			return reply, "", err
		}
		bytes += len(raw) + 1
		if len(reply.Entities) > 0 && (len(reply.Entities) == limit || bytes > syncv1.MaxPullBytes) {
			last := reply.Entities[len(reply.Entities)-1]
			return reply, last.Domain + ":" + last.Type + ":" + last.ID, nil
		}
		var entity syncv1.Entity
		if err := json.Unmarshal(raw, &entity); err != nil {
			return reply, "", ErrIncompatible
		}
		reply.Entities = append(reply.Entities, entity)
	}
	if err := rows.Err(); err != nil {
		return reply, "", err
	}
	if len(reply.Entities) == 0 && after == "" {
		return reply, "", &syncv1.ProtocolError{Status: 410, Code: "baseline_expired"}
	}
	return reply, "", nil
}

func (r *Root) CompactSync(ctx context.Context, epoch string, now time.Time) error {
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	var visible, latest, floor syncv1.Sequence
	if err = tx.QueryRowContext(ctx, "SELECT visible_seq,latest_seq,floor_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&visible, &latest, &floor); err != nil {
		return err
	}
	cleaned, err := tx.ExecContext(ctx, "DELETE FROM hub_sync_checkpoint WHERE replaced_at<=?", now.Add(-10*time.Minute).Unix())
	if err != nil {
		return err
	}
	count, err := cleaned.RowsAffected()
	if err != nil {
		return err
	}
	finish := func() error {
		if count == 0 {
			return nil
		}
		return r.commitSharedState(tx)
	}
	if visible != latest || visible == floor {
		return finish()
	}
	var signedHistory bool
	if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*')").Scan(&signedHistory); err != nil {
		return err
	}
	if signedHistory {
		return finish()
	}
	var oldEnough bool
	if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM hub_sync_log WHERE server_seq>? AND created_at<=?)", floor, now.Add(-30*24*time.Hour).Unix()).Scan(&oldEnough); err != nil {
		return err
	}
	if !oldEnough && visible-floor < 100000 {
		return finish()
	}
	rows, err := queryRows(ctx, tx, "SELECT domain,type,entity_id FROM sync_entity_clock ORDER BY domain,type,entity_id")
	if err != nil {
		return err
	}
	if len(rows) == 0 {
		return finish()
	}
	for _, value := range rows {
		row := value.(map[string]any)
		key := syncv1.EntityKey{Domain: row["domain"].(string), Type: row["type"].(string), ID: row["entity_id"].(string)}
		entity, err := readSyncEntity(ctx, tx, key)
		if err != nil {
			return err
		}
		if entity == nil {
			return ErrIncompatible
		}
		body, err := syncv1.Encode(entity)
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(?,?,?,?,?)", visible, key.Domain, key.Type, key.ID, body); err != nil {
			return err
		}
	}
	if _, err = tx.ExecContext(ctx, "UPDATE hub_sync_checkpoint SET replaced_at=? WHERE checkpoint_seq=? AND replaced_at IS NULL", now.Unix(), floor); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "DELETE FROM hub_sync_log WHERE server_seq<=?", visible); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "UPDATE sync_cursor SET floor_seq=? WHERE space_id=? AND epoch=?", visible, r.spaceID, epoch); err != nil {
		return err
	}
	return r.commitSharedState(tx)
}

func (r *Root) seedSyncCheckpoint(ctx context.Context, tx *sql.Tx, epoch string) error {
	var seeded bool
	if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq>0)").Scan(&seeded); err != nil {
		return err
	}
	if seeded {
		return nil
	}
	adapters, err := platformSharedAdapters(r.definition)
	if err != nil {
		return err
	}
	records, err := captureSharedRows(ctx, tx, adapters)
	if err != nil {
		return err
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return err
	}
	winner := syncv1.Stamp{TimeStamp: clock, Writer: r.localDeviceID}
	count := 0
	for _, record := range records {
		if record.EntityType() == "platform:schema-identity" {
			continue
		}
		domain, kind, _ := strings.Cut(record.EntityType(), ":")
		key := syncv1.EntityKey{Domain: domain, Type: kind, ID: record.EntityID()}
		entity := syncv1.Entity{EntityKey: key, Revision: 1, Fields: map[string]syncv1.Field{}}
		payload := r.recordSyncPayload(record)
		for name, value := range payload {
			raw, err := contract.CanonicalJSON(value)
			if err != nil {
				return err
			}
			entity.Fields[name] = syncv1.Field{Value: raw, Clock: winner}
		}
		if key.Type == attachmentCollection && key.Domain != "platform" {
			ref, err := attachmentBlob(entity.Fields["valuesJson"].Value, key.ID)
			if err != nil {
				return err
			}
			entity.Blobs = []syncv1.BlobRef{ref}
		}
		if record.Operation() == "delete" {
			entity.Deleted, entity.Tombstone = true, &winner
			if text, ok := payload["deletedAt"].(string); ok {
				if deletedAt, err := parseSQLTime(text); err == nil {
					deleted := syncv1.Stamp{TimeStamp: syncv1.TimeStamp{Millis: syncv1.Sequence(deletedAt * 1000)}, Writer: r.localDeviceID}
					entity.Tombstone = &deleted
				}
			}
		}
		if record.EntityType() == "platform:file-object" {
			hash, _ := payload["contentHash"].(string)
			size, _ := wireInteger(payload["size"])
			blob := syncv1.BlobRef{SHA256: hash, Bytes: syncv1.Sequence(size)}
			if !blob.Valid() {
				return ErrIncompatible
			}
			entity.Blobs = []syncv1.BlobRef{blob}
		}
		if err := writeSyncEntity(ctx, tx, entity); err != nil {
			return err
		}
		body, err := syncv1.Encode(entity)
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(1,?,?,?,?)", domain, kind, key.ID, body); err != nil {
			return err
		}
		count++
	}
	if count == 0 {
		return nil
	}
	_, err = tx.ExecContext(ctx, "UPDATE sync_cursor SET latest_seq=1,visible_seq=1,floor_seq=1,last_confirmed_at=? WHERE space_id=? AND epoch=?", time.Now().UnixMilli(), r.spaceID, epoch)
	return err
}
