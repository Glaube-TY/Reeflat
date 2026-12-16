package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) retireInvalidCreation(ctx context.Context, tx *sql.Tx, sent syncv1.Batch) error {
	if len(sent.Units) != 1 {
		return nil
	}
	unit := sent.Units[0]
	signed := unit.Transaction
	if signed == nil || len(unit.Changes) == 0 || len(signed.Dependencies) != len(unit.Changes) {
		return nil
	}
	if err := r.verifyTransaction(ctx, r.spaceID, sent.Epoch, r.localDeviceID, sent.RequestID, unit); err != nil {
		return err
	}
	var record transactionRecord
	key := "v2tx:" + signed.ID
	found, err := graphValue(ctx, tx, key, &record)
	if err != nil || !found || record.State != "applied" || len(record.Branches) != 0 {
		return err
	}
	if record.Unit.Transaction == nil {
		return ErrIncompatible
	}
	original, err := transactionDigest(record.Unit)
	if err != nil || original != signed.ID {
		return errors.Join(ErrIncompatible, err)
	}
	for _, dep := range signed.Dependencies {
		if !dep.Write || dep.Head != "" || len(dep.Readers) != 0 {
			return nil
		}
		var head dependencyHead
		if _, err := graphValue(ctx, tx, headName(sent.Epoch, dep.Key), &head); err != nil || head.Writer != signed.ID || len(head.Readers) != 0 {
			return err
		}
	}
	var rows []*syncv1.Entity
	for _, change := range unit.Changes {
		if change.Op != "upsert" || change.BaseRevision != nil {
			return nil
		}
		switch change.Wire() {
		case "platform:entity-ownership":
			continue
		case "platform:workspace":
			var active bool
			if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM workspace_panels WHERE workspace_id=? AND deleted_at IS NULL)", change.ID).Scan(&active); err != nil || active {
				return err
			}
		case "platform:workspace-panel", "platform:user-preferences":
		default:
			plan := r.sharedRows[change.Wire()].plan
			if plan == nil || len(plan.spec.activeUnique) == 0 {
				return nil
			}
			var referenced bool
			if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_record_references WHERE target_id=?)", change.ID).Scan(&referenced); err != nil || referenced {
				return err
			}
		}
		current, err := readSyncEntity(ctx, tx, change.EntityKey)
		if err != nil || current == nil || current.Deleted || current.Revision != 1 || len(current.Conflicts) != 0 {
			return err
		}
		rows = append(rows, current)
	}
	if len(rows)*2 != len(unit.Changes) {
		return nil
	}
	changed := map[string]bool{}
	for _, entity := range rows {
		if entity.Wire() == "platform:user-preferences" {
			continue
		}
		stamp := entity.Fields["createdAt"].Clock
		if stamp.Writer != r.localDeviceID || stamp.Millis == 0 {
			return ErrIncompatible
		}
		entity.Deleted, entity.Tombstone = true, &stamp
		if err := r.installSyncEntity(ctx, tx, r.sharedRows[entity.Wire()], *entity, false, syncv1.Peer{}, nil); err != nil {
			return err
		}
		if err := writeSyncEntity(ctx, tx, *entity); err != nil {
			return err
		}
		changed[entity.Domain] = true
	}
	record.State = "invalid"
	if err := saveGraphValue(ctx, tx, key, record); err != nil {
		return err
	}
	return advanceQueryDomains(ctx, tx, changed)
}

func (r *Root) replaceInvalidPreference(ctx context.Context, tx *sql.Tx, epoch string) error {
	current, err := readWorkspacePreferences(ctx, tx)
	if err != nil || current.ID == nil || current.Revision != 1 {
		return err
	}
	var head dependencyHead
	if _, err := graphValue(ctx, tx, headName(epoch, "platform:user-preferences/"+*current.ID), &head); err != nil || head.Writer == "" || len(head.Readers) != 0 {
		return err
	}
	var record transactionRecord
	if _, err := graphValue(ctx, tx, "v2tx:"+head.Writer, &record); err != nil || record.State != "invalid" {
		return err
	}
	signed := record.Unit.Transaction
	if signed == nil || signed.WriterID != r.localDeviceID || signed.Epoch != epoch || signed.ID != head.Writer {
		return nil
	}
	result, err := tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=unixepoch() WHERE entity_id=? AND entity_type_key='user-preferences' AND purged_at IS NULL", *current.ID)
	if err != nil {
		return err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	result, err = tx.ExecContext(ctx, "DELETE FROM platform_user_preferences WHERE preference_id=? AND revision=1", *current.ID)
	if err != nil {
		return err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	return nil
}
