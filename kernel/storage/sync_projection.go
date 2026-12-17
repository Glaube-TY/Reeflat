package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func projectionRejected(err error) bool {
	return errors.Is(err, ErrForbidden) || errors.Is(err, ErrIncompatible) || errors.Is(err, ErrNotFound) || errors.Is(err, ErrConflict) || errors.Is(err, ErrTypedRow)
}

func (r *Root) projectTransaction(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, request string, unit syncv1.Unit) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {
	original := syncv1.CommittedUnit{Kind: unit.Kind, Rule: unit.Rule, Original: &unit}
	receipt := syncv1.Result{State: "received", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
	var ready transactionRecord
	state, err := r.receiveForProjection(ctx, tx, peer.Epoch, peer.DeviceID, request, unit, &ready)
	if err != nil {
		return original, receipt, nil, false, err
	}
	id := unit.Transaction.ID
	if state != "ready" && state != "concurrent" {
		if state == "conflict" {
			receipt.State = "conflict"
			receipt.ConflictIDs = []string{id}
		}
		return original, receipt, nil, false, nil
	}
	if fileID := mobileHomeFileID(unit); fileID != "" {
		return r.projectMobileHome(ctx, tx, unit, fileID)
	}
	if _, err = tx.ExecContext(ctx, "SAVEPOINT sync_unit"); err != nil {
		return original, receipt, nil, false, err
	}
	keepPlans := false
	finishPlans := r.stageRecordPlans()
	defer func() { finishPlans(keepPlans) }()
	var accepted syncv1.CommittedUnit
	var result syncv1.Result
	var domains map[string]bool
	var files bool
	if state == "concurrent" {
		accepted, result, domains, files, err = r.projectEdit(ctx, tx, peer, unit)
		if err == nil && (result.State == "merged" || result.State == "conflict") {
			_, err = tx.ExecContext(ctx, "RELEASE sync_unit")
			keepPlans = err == nil
			return accepted, result, domains, files, err
		}
	} else {
		written := make(projectionRows)
		accepted, result, domains, files, err = r.mergeSyncUnit(ctx, tx, peer, unit, written)
		if err == nil && result.State != "rejected" {
			err = r.validateProjection(ctx, tx, unit, written)
		}
		clear(written)
	}
	if err != nil || result.State == "rejected" || result.State == "conflict" {
		if _, rollback := tx.ExecContext(ctx, "ROLLBACK TO sync_unit"); rollback != nil {
			return original, receipt, nil, false, rollback
		}
		state = "invalid"
		if result.Code == "stale_revision" || result.State == "conflict" || errors.Is(err, ErrConflict) {
			state = "conflict"
			receipt.State = "conflict"
			receipt.ConflictIDs = []string{id}
		}
		if err != nil && !projectionRejected(err) {
			return original, receipt, nil, false, err
		}
		if state == "invalid" {
			receipt.Code = "projection_invalid"
		}
		accepted, result, domains, files = original, receipt, nil, false
	} else {
		keepPlans = true
		state = "applied"
		accepted.Original = &unit
	}
	if _, err = tx.ExecContext(ctx, "RELEASE sync_unit"); err != nil {
		return original, receipt, nil, false, err
	}
	if ready.Unit.Transaction != nil {
		return accepted, result, domains, files, finishTransaction(ctx, tx, ready, state)
	}
	return accepted, result, domains, files, r.markTransaction(ctx, tx, id, state)
}

func (r *Root) ReplayTransactions(ctx context.Context) error {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil {
		return err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err = r.guardSyncEpoch(ctx, binding.Epoch); err != nil {
		return err
	}
	if binding.Role == "hub" {
		if err = r.publishSyncPendingLocked(ctx, binding.Epoch); err != nil {
			return err
		}
	} else if err = r.finishSyncClientPublication(ctx, binding.Epoch); err != nil {
		return err
	}
	for {
		more, err := r.replayWaiting(ctx, binding.Epoch)
		if err != nil || !more {
			return err
		}
	}
}

func (r *Root) replayWaiting(ctx context.Context, epoch string) (bool, error) {
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return false, err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return false, err
	}
	changed := map[string]bool{}
	var applied []syncv1.CommittedUnit
	rows, err := queryRows(ctx, tx, "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*' AND json_extract(value,'$.State')='waiting' ORDER BY rowid")
	if err != nil {
		return false, err
	}

	for _, row := range rows {
		var record transactionRecord
		if err = json.Unmarshal([]byte(row.(map[string]any)["value"].(string)), &record); err != nil {
			return false, err
		}
		t := record.Unit.Transaction
		if t == nil {
			return false, ErrIncompatible
		}
		if t.Epoch != epoch || !r.canProject(record.Unit) {
			continue
		}
		peer := syncv1.Peer{DeviceID: t.WriterID, Epoch: t.Epoch}
		projected, result, domains, _, err := r.projectTransaction(ctx, tx, peer, t.RequestID, record.Unit)
		if err != nil {
			return false, err
		}
		if result.State == "received" && result.Code == "" {
			continue
		}

		maps.Copy(changed, domains)
		applied = append(applied, projected)
		if hasSyncFileChanges(applied) || len(applied) >= 16 {
			break
		}
	}
	if len(applied) == 0 {
		return false, nil
	}
	var after syncv1.Sequence
	if err = tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&after); err != nil {
		return false, err
	}
	return true, r.commitSyncClientUnits(ctx, tx, epoch, after, "", applied, changed)
}

type ProjectionStatus struct {
	Key       string `json:"key"`
	Received  int    `json:"received"`
	Pending   int    `json:"pendingMaterialization"`
	Conflicts int    `json:"conflicts"`
}
type TransactionStatus struct {
	Protocol       int                `json:"protocol"`
	Received       int                `json:"received"`
	Pending        int                `json:"pendingMaterialization"`
	Materialized   int                `json:"materialized"`
	Conflicts      int                `json:"conflicts"`
	Failed         int                `json:"validationFailed"`
	PendingSend    int                `json:"pendingSend"`
	PendingReceive int                `json:"pendingReceive"`
	Owners         []ProjectionStatus `json:"owners"`
}

func (r *Root) TransactionStatus(ctx context.Context) (TransactionStatus, error) {
	status := TransactionStatus{Protocol: syncv1.CurrentProtocol, Owners: []ProjectionStatus{}}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return status, err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return status, err
	}
	defer tx.Rollback()
	epoch := ""
	if binding != nil {
		epoch = binding.Epoch
	} else if peer, err := readPeerBinding(ctx, tx, r.spaceID); err != nil {
		return status, err
	} else if peer != nil {
		epoch = peer.Trust.ModeEpoch
	}
	if err = syncCounts.ensure(ctx, tx); err != nil {
		return status, err
	}
	rows, err := tx.QueryContext(ctx, "SELECT domain,state,amount FROM temp.sync_counts WHERE space IN ('',?) AND epoch=?", r.spaceID, epoch)
	if err != nil {
		return status, err
	}
	defer rows.Close()
	owners := map[string]ProjectionStatus{}
	for rows.Next() {
		var key sql.NullString
		var state string
		var count int
		if err := rows.Scan(&key, &state, &count); err != nil {
			return status, err
		}
		if count < 0 {
			return status, ErrIncompatible
		}
		switch state {
		case "attention":
			continue
		case "send":
			status.PendingSend += count
			continue
		case "receive":
			status.PendingReceive += count
			continue
		}
		state = strings.TrimPrefix(state, "tx:")
		name := key.String
		if !syncFileDomain(name) {
			name = "platform"
		}
		item := owners[name]
		item.Key = name
		item.Received += count
		status.Received += count
		switch state {
		case "waiting":
			status.Pending += count
			item.Pending += count
		case "applied":
			status.Materialized += count
		case "conflict":
			status.Conflicts += count
			item.Conflicts += count
		case "invalid":
			status.Failed += count
		}
		owners[name] = item
	}
	for _, owner := range slices.Sorted(maps.Keys(owners)) {
		status.Owners = append(status.Owners, owners[owner])
	}
	if err := rows.Err(); err != nil {
		return status, err
	}
	return status, tx.Commit()
}
