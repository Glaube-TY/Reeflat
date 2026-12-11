package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) clearWorkspacePanels(ctx context.Context, tx *sql.Tx, request WorkspaceChange, now int64) (bool, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return false, err
	}
	var peer *peerBinding
	var epoch string
	if binding == nil && r.syncSwitch.Load() == nil {
		peer, err = readPeerBinding(ctx, tx, r.spaceID)
		if err != nil {
			return false, err
		}
	} else if binding != nil {
		epoch = binding.Epoch
	}
	if peer != nil {
		epoch = peer.Trust.ModeEpoch
	}
	if epoch == "" {
		result, err := tx.ExecContext(ctx,
			"UPDATE workspace_panels SET updated_at=MAX(updated_at,?),deleted_at=MAX(updated_at,?) WHERE workspace_id=? AND deleted_at IS NULL", now, now, request.WorkspaceID)
		if err != nil {
			return false, err
		}
		count, err := result.RowsAffected()
		return count > 0, err
	}
	clear, err := readWorkspaceClearBasis(ctx, tx, request.WorkspaceID)
	if err != nil || len(clear.Panels) == 0 {
		return false, err
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return false, err
	}
	clear.Stamp = syncv1.Stamp{TimeStamp: clock, Writer: r.localDeviceID}
	if err := applyWorkspaceClear(ctx, tx, clear); err != nil {
		return false, err
	}
	unit := syncv1.Unit{Kind: "transaction", Rule: syncv1.WorkspaceClearRule, Changes: []syncv1.Change{}, WorkspaceClear: &clear}
	if peer != nil {
		return true, r.queuePeerUnit(ctx, tx, peer, request.RequestID, unit)
	}
	return true, r.persistLocalSyncUnit(ctx, tx, *binding, request.RequestID, unit, committedWorkspaceClear(&clear))
}

func committedWorkspaceClear(clear *syncv1.WorkspaceClear) syncv1.CommittedUnit {
	return syncv1.CommittedUnit{Kind: "transaction", Rule: syncv1.WorkspaceClearRule, WorkspaceClear: clear}
}

func readWorkspaceClearBasis(ctx context.Context, tx *sql.Tx, workspace string) (syncv1.WorkspaceClear, error) {
	clear := syncv1.WorkspaceClear{WorkspaceID: workspace}
	err := tx.QueryRowContext(ctx, `
SELECT c.revision
FROM workspaces w
JOIN entity_ownerships o ON o.entity_id=w.workspace_id
JOIN sync_entity_clock c ON c.entity_id=w.workspace_id AND c.domain='platform' AND c.type='workspace'
WHERE w.workspace_id=? AND w.deleted_at IS NULL AND c.deleted=0
 AND COALESCE(json_array_length(CAST(c.conflicts AS TEXT)),0)=0
 AND o.owner_domain_key='platform' AND o.entity_type_key='workspace' AND o.data_class='platform'
 AND o.container_entity_id IS NULL AND o.purged_at IS NULL`, workspace).Scan(&clear.WorkspaceRevision)
	if errors.Is(err, sql.ErrNoRows) {
		return clear, ErrConflict
	}
	if err != nil {
		return clear, err
	}
	rows, err := tx.QueryContext(ctx, `
SELECT p.panel_id, c.revision
FROM workspace_panels p
LEFT JOIN entity_ownerships o ON o.entity_id=p.panel_id
 AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.data_class='platform'
 AND o.container_entity_id IS NULL AND o.purged_at IS NULL
LEFT JOIN sync_entity_clock c ON c.entity_id=o.entity_id AND c.domain='platform' AND c.type='workspace-panel'
 AND c.deleted=0 AND COALESCE(json_array_length(CAST(c.conflicts AS TEXT)),0)=0
WHERE p.workspace_id=? AND p.deleted_at IS NULL
ORDER BY p.panel_id LIMIT ?`, workspace, panelCapacity+1)
	if err != nil {
		return clear, err
	}
	defer rows.Close()
	for rows.Next() {
		var panel syncv1.WorkspacePanelBasis
		var revision sql.NullInt64
		if err := rows.Scan(&panel.PanelID, &revision); err != nil {
			return clear, err
		}
		if !revision.Valid || revision.Int64 < 1 || len(clear.Panels) == panelCapacity {
			return clear, ErrConflict
		}
		panel.Revision = syncv1.Sequence(revision.Int64)
		clear.Panels = append(clear.Panels, panel)
	}
	return clear, rows.Err()
}

func applyWorkspaceClear(ctx context.Context, tx *sql.Tx, clear syncv1.WorkspaceClear) error {
	if !clear.Valid() {
		return ErrTypedRow
	}
	members, err := json.Marshal(clear.Panels)
	if err != nil {
		return err
	}
	stamp, err := json.Marshal(clear.Stamp)
	if err != nil {
		return err
	}
	updated, err := tx.ExecContext(ctx, `
WITH members(id,revision) AS (
 SELECT json_extract(value,'$.panelId'), CAST(json_extract(value,'$.revision') AS INTEGER) FROM json_each(?)
)
UPDATE sync_entity_clock SET revision=members.revision+1,deleted=1,tombstone_stamp=?
FROM members JOIN workspace_panels p ON p.panel_id=members.id
JOIN entity_ownerships o ON o.entity_id=p.panel_id
WHERE sync_entity_clock.entity_id=members.id AND sync_entity_clock.domain='platform' AND sync_entity_clock.type='workspace-panel'
 AND p.workspace_id=? AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.data_class='platform'
 AND o.container_entity_id IS NULL AND o.purged_at IS NULL`, string(members), stamp, clear.WorkspaceID)
	if err != nil {
		return err
	}
	count, err := updated.RowsAffected()
	if err != nil {
		return err
	}
	if count != int64(len(clear.Panels)) {
		return ErrConflict
	}
	deletedAt := int64(clear.Stamp.Millis) / 1000
	_, err = tx.ExecContext(ctx, `
UPDATE workspace_panels SET updated_at=MAX(updated_at,?),deleted_at=MAX(updated_at,?)
WHERE workspace_id=? AND panel_id IN (SELECT json_extract(value,'$.panelId') FROM json_each(?))`,
		deletedAt, deletedAt, clear.WorkspaceID, string(members))
	return err
}

func mergeWorkspaceClear(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, clear *syncv1.WorkspaceClear) (syncv1.Result, error) {
	result := syncv1.Result{State: "rejected", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
	if peer.DeviceID != clear.Stamp.Writer {
		result.Code = "invalid_writer"
		return result, nil
	}
	if clear.Stamp.Millis > syncv1.Sequence(time.Now().Add(5*time.Second).UnixMilli()) {
		result.Code = "clock_skew"
		return result, nil
	}
	current, err := readWorkspaceClearBasis(ctx, tx, clear.WorkspaceID)
	if errors.Is(err, ErrConflict) || err == nil &&
		(current.WorkspaceRevision != clear.WorkspaceRevision || !slices.Equal(current.Panels, clear.Panels)) {
		result.Code = "stale_revision"
		return result, nil
	}
	if err != nil {
		return result, err
	}
	if err := applyWorkspaceClear(ctx, tx, *clear); err != nil {
		return result, err
	}
	result.State = "accepted"
	for _, panel := range clear.Panels {
		key := syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}
		result.Entities = append(result.Entities, syncv1.EntityVersion{EntityKey: key, Revision: panel.Revision + 1, Clocks: map[string]syncv1.Stamp{}})
	}
	return result, nil
}
