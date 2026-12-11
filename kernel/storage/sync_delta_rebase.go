package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) replaySyncScalarIntents(ctx context.Context, tx *sql.Tx, epoch string, committed []syncv1.CommittedUnit) error {
	affected := map[syncv1.EntityKey]bool{}
	for _, unit := range committed {
		for _, change := range unit.Changes {
			if !strongSyncType(change.EntityKey) && !syncRecurringTask(change.Entity) {
				affected[change.EntityKey] = true
			}
		}
	}
	if len(affected) == 0 {
		return nil
	}
	rows, err := queryRows(ctx, tx, "SELECT request_id,status,body FROM sync_outbox WHERE epoch=? AND status IN ('queued','sent','blocked') ORDER BY local_order", epoch)
	if err != nil {
		return err
	}
	frozen := map[syncv1.EntityKey]bool{}
	for _, raw := range rows {
		row := raw.(map[string]any)
		var batch syncv1.Batch
		if syncv1.Decode(row["body"].([]byte), &batch) != nil || batch.Validate() != nil {
			return ErrIncompatible
		}
		status := row["status"].(string)
		if status == "blocked" {
			for _, key := range syncBatchKeys(batch) {
				frozen[key] = true
			}
			continue
		}
		changed := false
		for _, unit := range batch.Units {
			for index := range unit.Changes {
				change := &unit.Changes[index]
				if !affected[change.EntityKey] || frozen[change.EntityKey] {
					continue
				}
				taskFields := unit.Kind == "transaction" && unit.Rule == "tasks" && change.Wire() == "tasks:task"
				if unit.Kind != "entity" && !taskFields {
					frozen[change.EntityKey] = true
					continue
				}
				current, err := readSyncEntity(ctx, tx, change.EntityKey)
				if err != nil {
					return err
				}
				if current == nil {
					return ErrIncompatible
				}
				if taskFields && (syncRecurringTask(*current) || !canRebaseTaskFields(*current, *change)) {
					frozen[change.EntityKey] = true
					continue
				}
				if status == "queued" && !current.Deleted && change.Op == "upsert" &&
					change.BaseRevision != nil && current.Revision != *change.BaseRevision && (taskFields || syncFieldBasesCurrent(*current, *change)) {
					change.BaseRevision = &current.Revision
					changed = true
				}
				adapter := r.sharedRows[change.Wire()]
				known := func(name string) bool {
					return slices.ContainsFunc(adapter.columns, func(column rowColumn) bool { return column.field == name })
				}
				merged, outcome, err := syncv1.Merge(current, *change, r.localDeviceID, time.Now(), known)
				if err != nil {
					frozen[change.EntityKey] = true
					continue
				}
				if outcome == "unchanged" {
					continue
				}
				if err := r.installSyncEntity(ctx, tx, adapter, merged, change.Op, syncv1.Peer{Epoch: epoch}); err != nil {
					return err
				}
				if err := writeSyncEntity(ctx, tx, merged); err != nil {
					return err
				}
			}
		}
		if changed {
			body, err := json.Marshal(batch)
			if err != nil || len(body) > syncv1.MaxBatchBytes {
				return errors.Join(ErrBodyTooLarge, err)
			}
			if _, err := tx.ExecContext(ctx, "UPDATE sync_outbox SET body=?,body_sha256=? WHERE request_id=? AND status='queued'", body, digest(body), batch.RequestID); err != nil {
				return err
			}
		}
	}
	return nil
}

func syncFieldBasesCurrent(current syncv1.Entity, change syncv1.Change) bool {
	for name, field := range change.Fields {
		prior, found := current.Fields[name]
		if !found {
			prior, found = current.Opaque[name]
		}
		if found && (field.Base == nil || *field.Base != prior.Clock) || !found && field.Base != nil {
			return false
		}
	}
	return true
}

func (r *Root) preserveRejectedSyncCreation(ctx context.Context, tx *sql.Tx, epoch, requestID string, change syncv1.Change, domains map[string]bool) error {
	if change.Op != "upsert" || change.BaseRevision != nil {
		return nil
	}
	if change.Domain == "platform" && change.Type != "workspace" && change.Type != "workspace-panel" && change.Type != "user-preferences" ||
		change.Domain != "platform" && r.definition.modules[change.Domain] == nil {
		return nil
	}
	entity, err := readSyncEntity(ctx, tx, change.EntityKey)
	if err != nil || entity == nil || entity.Deleted {
		return err
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return err
	}
	stamp := syncv1.Stamp{TimeStamp: clock, Writer: r.localDeviceID}
	entity.Deleted, entity.Tombstone = true, &stamp
	entity.Revision++
	if len(entity.Conflicts) < 32 {
		entity.Conflicts = append(entity.Conflicts, syncv1.Conflict{
			ID: requestID, Kind: "rejected_creation", Theirs: maps.Clone(change.Fields), Mine: entity.Fields, Blobs: entity.Blobs,
		})
	}
	if change.Wire() == "platform:user-preferences" {
		if _, err := tx.ExecContext(ctx, "DELETE FROM platform_user_preferences WHERE preference_id=?", entity.ID); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='user-preferences'", int64(clock.Millis)/1000, entity.ID); err != nil {
			return err
		}
	} else if err := r.installSyncEntity(ctx, tx, r.sharedRows[change.Wire()], *entity, "delete", syncv1.Peer{Epoch: epoch}); err != nil {
		return err
	}
	if err := writeSyncEntity(ctx, tx, *entity); err != nil {
		return err
	}
	domains[entity.Domain] = true
	return nil
}

func (r *Root) retainDisplacedSyncFileVersions(ctx context.Context, tx *sql.Tx, unit syncv1.CommittedUnit) error {
	type fileHead struct {
		revision int64
		owner    string
	}
	heads := map[string]fileHead{}
	versions := map[string]map[int64]string{}
	for _, change := range unit.Changes {
		switch change.Wire() {
		case "platform:managed-file":
			var head fileHead
			if json.Unmarshal(change.Fields["revision"].Value, &head.revision) != nil || head.revision < 1 ||
				json.Unmarshal(change.Fields["moduleKey"].Value, &head.owner) != nil || !machineKey(head.owner) {
				return ErrTypedRow
			}
			heads[change.ID] = head
		case "platform:managed-file-version":
			var file string
			var revision int64
			if json.Unmarshal(change.Fields["fileId"].Value, &file) != nil ||
				json.Unmarshal(change.Fields["revision"].Value, &revision) != nil || revision < 1 {
				return ErrTypedRow
			}
			if versions[file] == nil {
				versions[file] = map[int64]string{}
			}
			if versions[file][revision] != "" {
				return ErrConflict
			}
			versions[file][revision] = change.ID
		}
	}
	for file, head := range heads {
		body, err := json.Marshal(versions[file])
		if err != nil {
			return err
		}
		rows, err := queryRows(ctx, tx, `
SELECT v.version_id,v.request_id,v.object_id
FROM managed_file_versions v
WHERE v.file_id=? AND (
 v.revision>? OR EXISTS(
  SELECT 1 FROM json_each(?) incoming WHERE CAST(incoming.key AS INTEGER)=v.revision AND incoming.value<>v.version_id
 )
)`, file, head.revision, string(body))
		if err != nil {
			return err
		}
		for _, raw := range rows {
			row := raw.(map[string]any)
			version, request := row["version_id"].(string), row["request_id"].(string)
			receipt, err := r.journalFileRecord(ctx, tx, head.owner, request)
			if err != nil || receipt.control.FileID != file || receipt.control.VersionID != version ||
				receipt.control.ObjectID != row["object_id"].(string) {
				return errors.Join(ErrConflict, err)
			}
			if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_versions WHERE version_id=?", version); err != nil {
				return err
			}
			_, err = tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='managed-file-version' AND purged_at IS NULL", time.Now().Unix(), version)
			if err != nil {
				return err
			}
		}
	}
	return nil
}
