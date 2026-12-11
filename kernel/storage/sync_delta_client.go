package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SyncOutgoing struct {
	RequestID string
	Body      []byte
	Batch     syncv1.Batch
}

func (r *Root) SyncAfterSeq(ctx context.Context, epoch string) (syncv1.Sequence, error) {
	var sequence syncv1.Sequence
	err := r.db["state"].QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&sequence)
	return sequence, err
}

type syncOutgoingPosition struct {
	sent  bool
	order int64
}

type syncOutgoingCandidate struct {
	SyncOutgoing
	syncOutgoingPosition
	hash   string
	status string
}

func (r *Root) NextSyncOutgoing(ctx context.Context, epoch string) (*SyncOutgoing, error) {
retry:
	for ctx.Err() == nil {
		position := syncOutgoingPosition{sent: true, order: -1}
		blocked := map[syncv1.EntityKey]bool{}
		var revision int64 = -1
		for {
			candidates, observed, err := r.readSyncOutgoing(ctx, epoch, position)
			if err != nil {
				return nil, err
			}
			if revision != -1 && revision != observed {
				continue retry
			}
			revision = observed
			if len(candidates) == 0 {
				return nil, nil
			}
			for _, candidate := range candidates {
				position = candidate.syncOutgoingPosition
				request := &candidate.SyncOutgoing
				if digest(request.Body) != candidate.hash || syncv1.Decode(request.Body, &request.Batch) != nil ||
					request.Batch.RequestID != request.RequestID || request.Batch.Epoch != epoch || request.Batch.Validate() != nil {
					return nil, ErrIncompatible
				}
				if !candidate.sent {
					keys := syncBatchKeys(request.Batch)
					ready := candidate.status == "queued" && (request.Batch.Units[0].FileResolution != nil ||
						!slices.ContainsFunc(keys, func(key syncv1.EntityKey) bool { return blocked[key] }))
					if ready {
						ready, err = r.syncOutgoingReady(ctx, request.Batch)
						if err != nil {
							return nil, err
						}
					}
					if !ready {
						for _, key := range keys {
							blocked[key] = true
						}
						continue
					}
				}
				marked, err := r.markSyncOutgoing(ctx, epoch, candidate, revision)
				if err != nil {
					return nil, err
				}
				if !marked {
					continue retry
				}
				return request, nil
			}
		}
	}
	return nil, ctx.Err()
}

func (r *Root) readSyncOutgoing(ctx context.Context, epoch string, position syncOutgoingPosition) ([]syncOutgoingCandidate, int64, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return nil, 0, err
	}
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return nil, 0, err
	}
	db := r.db["state"]
	var revision int64
	if err := db.QueryRowContext(ctx, "SELECT total_changes()").Scan(&revision); err != nil {
		return nil, 0, err
	}
	rows, err := db.QueryContext(ctx, `SELECT request_id,body,body_sha256,status,local_order
		FROM sync_outbox WHERE epoch=?1 AND status IN ('queued','sent','blocked')
		AND ((status='sent')<?2 OR ((status='sent')=?2 AND local_order>?3))
		ORDER BY (status='sent') DESC,local_order LIMIT 4`, epoch, position.sent, position.order)
	if err != nil {
		return nil, 0, err
	}
	defer rows.Close()
	var candidates []syncOutgoingCandidate
	for rows.Next() {
		var candidate syncOutgoingCandidate
		if err := rows.Scan(&candidate.RequestID, &candidate.Body, &candidate.hash, &candidate.status, &candidate.order); err != nil {
			return nil, 0, err
		}
		candidate.sent = candidate.status == "sent"
		candidates = append(candidates, candidate)
	}
	return candidates, revision, rows.Err()
}

func (r *Root) markSyncOutgoing(ctx context.Context, epoch string, candidate syncOutgoingCandidate, revision int64) (bool, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return false, err
	}
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return false, err
	}
	db := r.db["state"]
	if candidate.sent {
		var unchanged bool
		err := db.QueryRowContext(ctx, `SELECT total_changes()=? AND EXISTS (
			SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND status='sent' AND body_sha256=? AND body=?)`,
			revision, epoch, candidate.RequestID, candidate.hash, candidate.Body).Scan(&unchanged)
		return unchanged, err
	}
	result, err := db.ExecContext(ctx, `UPDATE sync_outbox SET status='sent'
		WHERE total_changes()=? AND epoch=? AND request_id=? AND status='queued' AND body_sha256=? AND body=?`,
		revision, epoch, candidate.RequestID, candidate.hash, candidate.Body)
	if err != nil {
		return false, err
	}
	count, err := result.RowsAffected()
	return count == 1, err
}

func syncBatchKeys(batch syncv1.Batch) []syncv1.EntityKey {
	var keys []syncv1.EntityKey
	for _, unit := range batch.Units {
		if choice := unit.FileResolution; choice != nil {
			keys = append(keys, syncv1.EntityKey{Domain: "platform", Type: "managed-file", ID: choice.FileID})
		}
		if clear := unit.WorkspaceClear; clear != nil {
			keys = append(keys, syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: clear.WorkspaceID})
			for _, panel := range clear.Panels {
				keys = append(keys, syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID})
			}
		}
		for _, change := range unit.Changes {
			keys = append(keys, change.EntityKey)
		}
	}
	return keys
}

func (r *Root) syncOutgoingReady(ctx context.Context, batch syncv1.Batch) (bool, error) {
	for _, unit := range batch.Units {
		for _, change := range unit.Changes {
			if change.Wire() != "platform:managed-file" {
				continue
			}
			var requested int64
			if raw := change.Fields["revision"].Value; len(raw) > 0 && json.Unmarshal(raw, &requested) != nil {
				return false, ErrIncompatible
			}
			if change.Op == "delete" {
				for _, version := range unit.Changes {
					var file string
					if version.Wire() == "platform:managed-file-version" && json.Unmarshal(version.Fields["fileId"].Value, &file) == nil && file == change.ID {
						if json.Unmarshal(version.Fields["revision"].Value, &requested) != nil {
							return false, ErrIncompatible
						}
					}
				}
			}
			var ready bool
			if err := r.db["runtime"].QueryRowContext(ctx,
				"SELECT EXISTS(SELECT 1 FROM plugin_file_projections WHERE file_id=? AND phase='ready' AND json_extract(descriptor,'$.baseline.expectedRevision')+1>=?)",
				change.ID, requested).Scan(&ready); err != nil || !ready {
				return false, err
			}
		}
	}
	return true, nil
}

func (r *Root) ConfirmSyncOutgoing(ctx context.Context, receipt syncv1.Receipt) error {
	if !contract.IsID(receipt.RequestID) {
		return ErrIncompatible
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.syncSwitch.Load() != nil {
		return ErrSyncSwitchPending
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	var source []byte
	if err := tx.QueryRowContext(ctx, "SELECT body FROM sync_outbox WHERE request_id=? AND status='sent'", receipt.RequestID).Scan(&source); err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return nil
		}
		return err
	}
	var sent syncv1.Batch
	if syncv1.Decode(source, &sent) != nil || len(sent.Units) != len(receipt.Results) {
		return ErrIncompatible
	}
	if err := r.guardSyncEpoch(ctx, sent.Epoch); err != nil {
		return err
	}
	status := "terminal"
	advanced := map[string]bool{}
	frozen := map[syncv1.EntityKey]bool{}
	type acknowledgement struct {
		before syncv1.Change
		after  syncv1.EntityVersion
	}
	confirmed := map[syncv1.EntityKey]acknowledgement{}
	for index, result := range receipt.Results {
		unit := sent.Units[index]
		changes := unit.Changes
		if clear := unit.WorkspaceClear; clear != nil {
			changes = []syncv1.Change{{EntityKey: syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: clear.WorkspaceID}, BaseRevision: &clear.WorkspaceRevision}}
			for _, panel := range clear.Panels {
				changes = append(changes, syncv1.Change{EntityKey: syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}, BaseRevision: &panel.Revision})
			}
		}
		switch result.State {
		case "conflict", "rejected":
			status = "blocked"
			for _, change := range changes {
				frozen[change.EntityKey] = true
				if result.State == "rejected" {
					if err := r.preserveRejectedSyncCreation(ctx, tx, sent.Epoch, receipt.RequestID, change, advanced); err != nil {
						return err
					}
				}
			}
		case "accepted", "merged", "unchanged":
			versions := make(map[syncv1.EntityKey]syncv1.EntityVersion, len(result.Entities))
			for _, version := range result.Entities {
				versions[version.EntityKey] = version
			}
			for _, change := range changes {
				if version, found := versions[change.EntityKey]; found {
					confirmed[change.EntityKey] = acknowledgement{change, version}
				}
			}
		default:
			return ErrIncompatible
		}
	}
	if _, err := tx.ExecContext(ctx, "UPDATE sync_outbox SET status=?,server_seq=? WHERE request_id=? AND status='sent'", status, receipt.ServerSeq, receipt.RequestID); err != nil {
		return err
	}
	if status == "terminal" {
		if _, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET last_confirmed_at=? WHERE space_id=? AND epoch=?", time.Now().UnixMilli(), r.spaceID, sent.Epoch); err != nil {
			return err
		}
	}
	queued, err := queryRows(ctx, tx, "SELECT request_id,body FROM sync_outbox WHERE epoch=? AND status='queued' ORDER BY local_order", sent.Epoch)
	if err != nil {
		return err
	}
	for _, item := range queued {
		row := item.(map[string]any)
		var candidate syncv1.Batch
		if syncv1.Decode(row["body"].([]byte), &candidate) != nil {
			return ErrIncompatible
		}
		changed, blocked := false, false
		for _, unit := range candidate.Units {
			if clear := unit.WorkspaceClear; clear != nil {
				workbench := syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: clear.WorkspaceID}
				blocked = blocked || frozen[workbench]
				if ack, open := confirmed[workbench]; open && clear.WorkspaceRevision == provisionalSyncRevision(ack.before) {
					clear.WorkspaceRevision, changed = ack.after.Revision, true
				}
				for index := range clear.Panels {
					panel := &clear.Panels[index]
					key := syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}
					blocked = blocked || frozen[key]
					if ack, open := confirmed[key]; open && panel.Revision == provisionalSyncRevision(ack.before) {
						panel.Revision, changed = ack.after.Revision, true
					}
				}
			}
			for index := range unit.Changes {
				change := &unit.Changes[index]
				if frozen[change.EntityKey] {
					blocked = true
				}
				ack, ok := confirmed[change.EntityKey]
				if !ok {
					continue
				}
				if change.BaseRevision != nil && *change.BaseRevision == provisionalSyncRevision(ack.before) {
					change.BaseRevision = &ack.after.Revision
					changed = true
				}
				for name, field := range change.Fields {
					prior, hadChange := ack.before.Fields[name]
					terminal, retained := ack.after.Clocks[name]
					if !hadChange || !retained || field.Base == nil || field.Base.Writer != r.localDeviceID || field.Base.TimeStamp != prior.Clock {
						continue
					}
					field.Base = &terminal
					change.Fields[name] = field
					changed = true
				}
			}
		}
		if blocked {
			for _, unit := range candidate.Units {
				if clear := unit.WorkspaceClear; clear != nil {
					frozen[syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: clear.WorkspaceID}] = true
					for _, panel := range clear.Panels {
						frozen[syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}] = true
					}
				}
				for _, change := range unit.Changes {
					frozen[change.EntityKey] = true
					if err := r.preserveRejectedSyncCreation(ctx, tx, candidate.Epoch, candidate.RequestID, change, advanced); err != nil {
						return err
					}
				}
			}
			if _, err := tx.ExecContext(ctx, "UPDATE sync_outbox SET status='blocked' WHERE request_id=? AND status='queued'", candidate.RequestID); err != nil {
				return err
			}
		} else if changed {
			body, err := json.Marshal(candidate)
			if err != nil || len(body) > syncv1.MaxBatchBytes {
				return errors.Join(ErrBodyTooLarge, err)
			}
			if _, err := tx.ExecContext(ctx, "UPDATE sync_outbox SET body=?,body_sha256=? WHERE request_id=? AND status='queued'", body, digest(body), candidate.RequestID); err != nil {
				return err
			}
		}
	}
	if err := advanceQueryDomains(ctx, tx, advanced); err != nil {
		return err
	}
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	if len(advanced) > 0 {
		r.publishState()
	}
	return nil
}

func provisionalSyncRevision(change syncv1.Change) syncv1.Sequence {
	if change.BaseRevision == nil {
		return 1
	}
	return *change.BaseRevision + 1
}

func (r *Root) ApplySyncEntry(ctx context.Context, epoch string, raw []byte, domains map[string]int) error {
	var entry syncv1.Entry
	if len(raw) > syncv1.MaxPullBytes || json.Unmarshal(raw, &entry) != nil || entry.Seq < 1 {
		return ErrIncompatible
	}
	return r.applySyncEntries(ctx, epoch, &entry, raw, domains, false)
}

func (r *Root) ApplySyncBaseline(ctx context.Context, epoch string, sequence syncv1.Sequence, changes []syncv1.Entity, domains map[string]int) error {
	committed := syncv1.CommittedUnit{Kind: "transaction", Rule: "checkpoint"}
	deferred := map[string]string{}
	if domains["platform"] == 1 {
		for _, entity := range changes {
			if domains[entity.Domain] != 1 {
				deferred[entity.ID] = entity.Domain
			}
			if entity.Wire() == "platform:managed-file" {
				var owner string
				if json.Unmarshal(entity.Fields["moduleKey"].Value, &owner) == nil && syncFileDomain(owner) && domains[owner] != 1 {
					deferred[entity.ID] = owner
				}
			}
		}
		if len(deferred) > 0 {
			for _, entity := range changes {
				if entity.Wire() == "platform:managed-file-version" {
					var fileID string
					if json.Unmarshal(entity.Fields["fileId"].Value, &fileID) == nil && deferred[fileID] != "" {
						deferred[entity.ID] = deferred[fileID]
					}
				}
			}
		}
	}
	groups := map[string][]syncv1.CommittedChange{}
	for _, entity := range changes {
		op := "upsert"
		if entity.Deleted {
			op = "delete"
		}
		change := syncv1.CommittedChange{Entity: entity, Op: op}
		if domain := deferred[entity.ID]; domain != "" {
			groups[domain] = append(groups[domain], change)
		} else {
			committed.Changes = append(committed.Changes, change)
		}
	}
	entry := &syncv1.Entry{Seq: sequence}
	if len(committed.Changes) > 0 {
		entry.Units = append(entry.Units, committed)
	}
	for _, domain := range slices.Sorted(maps.Keys(groups)) {
		rule := "checkpoint"
		if syncFileDomain(domain) {
			rule = domain
		}
		entry.Units = append(entry.Units, syncv1.CommittedUnit{Kind: "transaction", Rule: rule, Changes: groups[domain]})
	}
	return r.applySyncEntries(ctx, epoch, entry, nil, domains, true)
}

func (r *Root) applySyncEntries(ctx context.Context, epoch string, entry *syncv1.Entry, raw []byte, domains map[string]int, baseline bool) error {
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	if err := r.finishSyncClientPublication(ctx, epoch); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	var after syncv1.Sequence
	if err = tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&after); err != nil {
		return err
	}
	if entry.Seq <= after {
		return nil
	}
	if !baseline && entry.Seq != after+1 {
		return ErrConflict
	}
	advanced := map[string]bool{}
	committed := []syncv1.CommittedUnit{}
	var held []heldSyncEntry
	if err := r.readHeldSyncEntries(ctx, tx, epoch, &held); err != nil {
		return err
	}
	heldChanged := baseline && len(held) != 0
	if baseline {
		held = nil
	}
	blocked := map[string]bool{}
	for _, entry := range held {
		var unit syncv1.CommittedUnit
		if err := syncv1.Decode(entry.Body, &unit); err != nil {
			return ErrIncompatible
		}
		blockSyncUnit(unit, blocked)
	}
	var envelope struct{ Units []json.RawMessage }
	if len(raw) != 0 {
		if err := json.Unmarshal(raw, &envelope); err != nil || len(envelope.Units) != len(entry.Units) {
			return ErrIncompatible
		}
	}
	for index, unit := range entry.Units {
		if clear := unit.WorkspaceClear; clear != nil && (clear.Stamp.Writer != entry.WriterID || len(entry.Units) != 1) {
			return ErrIncompatible
		}
		if syncUnitUnavailable(unit, domains, blocked) {
			var body []byte
			if len(raw) != 0 {
				body = envelope.Units[index]
			} else {
				body, err = syncv1.Encode(unit)
				if err != nil {
					return err
				}
			}
			held = append(held, heldSyncEntry{Sequence: entry.Seq, Body: body})
			heldChanged = true
			blockSyncUnit(unit, blocked)
			continue
		}
		if err := r.installCommittedSyncUnit(ctx, tx, epoch, entry.Seq, unit, advanced); err != nil {
			return err
		}
		committed = append(committed, unit)
	}
	if heldChanged {
		if err := r.writeHeldSyncEntries(ctx, tx, epoch, held); err != nil {
			return err
		}
	}
	if err := r.replaySyncScalarIntents(ctx, tx, epoch, committed); err != nil {
		return err
	}
	return r.commitSyncClientUnits(ctx, tx, epoch, entry.Seq, entry.RequestID, committed, advanced)
}

type heldSyncEntry struct {
	Sequence syncv1.Sequence
	Body     []byte
}

func (r *Root) readHeldSyncEntries(ctx context.Context, db stateReader, epoch string, entries *[]heldSyncEntry) error {
	var source []byte
	if err := db.QueryRowContext(ctx, "SELECT held_entries FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&source); err != nil {
		return err
	}
	if len(source) > 0 && json.Unmarshal(source, entries) != nil {
		return ErrIncompatible
	}
	return nil
}

func (r *Root) writeHeldSyncEntries(ctx context.Context, tx *sql.Tx, epoch string, entries []heldSyncEntry) error {
	total := 0
	for _, entry := range entries {
		total += len(entry.Body)
	}
	if total > syncv1.MaxHeldBytes {
		return ErrBodyTooLarge
	}
	var body []byte
	if len(entries) > 0 {
		var err error
		body, err = json.Marshal(entries)
		if err != nil {
			return err
		}
	}
	_, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET held_entries=? WHERE space_id=? AND epoch=?", body, r.spaceID, epoch)
	return err
}

func (r *Root) ReplayHeldSyncEntries(ctx context.Context, epoch string, domains map[string]int) error {
	var held []heldSyncEntry
	if err := r.readHeldSyncEntries(ctx, r.db["state"], epoch, &held); err != nil || len(held) == 0 {
		return err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	if err := r.finishSyncClientPublication(ctx, epoch); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	held = nil
	if err := r.readHeldSyncEntries(ctx, tx, epoch, &held); err != nil {
		return err
	}
	committed := []syncv1.CommittedUnit{}
	retained := []heldSyncEntry{}
	blocked := map[string]bool{}
	advanced := map[string]bool{}
	for _, entry := range held {
		var unit syncv1.CommittedUnit
		if err := syncv1.Decode(entry.Body, &unit); err != nil {
			return ErrIncompatible
		}
		if syncUnitUnavailable(unit, domains, blocked) {
			blockSyncUnit(unit, blocked)
			retained = append(retained, entry)
			continue
		}
		if err := r.installCommittedSyncUnit(ctx, tx, epoch, entry.Sequence, unit, advanced); err != nil {
			return err
		}
		committed = append(committed, unit)
	}
	if len(committed) == 0 {
		return nil
	}
	if err := r.writeHeldSyncEntries(ctx, tx, epoch, retained); err != nil {
		return err
	}
	var seq syncv1.Sequence
	if err := tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&seq); err != nil {
		return err
	}
	if err := r.replaySyncScalarIntents(ctx, tx, epoch, committed); err != nil {
		return err
	}
	return r.commitSyncClientUnits(ctx, tx, epoch, seq, "", committed, advanced)
}

func blockSyncUnit(unit syncv1.CommittedUnit, blocked map[string]bool) {
	if unit.WorkspaceClear != nil {
		blocked["platform"] = true
	}
	fileRule := syncFileDomain(unit.Rule)
	if fileRule {
		blocked[unit.Rule] = true
	}
	for _, change := range unit.Changes {
		if change.Wire() != "platform:entity-ownership" && (!fileRule || change.Domain != "platform") {
			blocked[change.Domain] = true
		}
	}
}

func syncUnitUnavailable(unit syncv1.CommittedUnit, domains map[string]int, blocked map[string]bool) bool {
	fileRule := syncFileDomain(unit.Rule)
	return unit.WorkspaceClear != nil && (domains["platform"] != 1 || blocked["platform"]) ||
		fileRule && (domains[unit.Rule] != 1 || blocked[unit.Rule]) ||
		slices.ContainsFunc(unit.Changes, func(change syncv1.CommittedChange) bool {
			return domains[change.Domain] != 1 || blocked[change.Domain] &&
				change.Wire() != "platform:entity-ownership" && (!fileRule || change.Domain != "platform")
		})
}

func (r *Root) installCommittedSyncUnit(ctx context.Context, tx *sql.Tx, epoch string, sequence syncv1.Sequence, unit syncv1.CommittedUnit, advanced map[string]bool) error {
	if unit.WorkspaceClear != nil || unit.Rule == syncv1.WorkspaceClearRule {
		if unit.Kind != "transaction" || unit.Rule != syncv1.WorkspaceClearRule || len(unit.Changes) != 0 || unit.WorkspaceClear == nil {
			return ErrIncompatible
		}
		advanced["platform"] = true
		return applyWorkspaceClear(ctx, tx, *unit.WorkspaceClear)
	}
	if err := r.retainDisplacedSyncFileVersions(ctx, tx, unit); err != nil {
		return err
	}
	slices.SortStableFunc(unit.Changes, func(x, y syncv1.CommittedChange) int { return syncRowRank(x.Wire()) - syncRowRank(y.Wire()) })
	for _, change := range unit.Changes {
		adapter, known := r.sharedRows[change.Wire()]
		if !known || adapter.table == "shared_state_schema_identity" || !change.EntityKey.Valid() {
			return ErrIncompatible
		}
		if err := r.installSyncEntity(ctx, tx, adapter, change.Entity, change.Op, syncv1.Peer{Epoch: epoch}); err != nil {
			return err
		}
		if err := writeSyncEntity(ctx, tx, change.Entity); err != nil {
			return err
		}
		if change.Wire() == "platform:managed-file" && string(change.Fields["moduleKey"].Value) == `"notes"` && len(change.Conflicts) == 0 {
			if err := settleResolvedNoteRequests(ctx, tx, epoch, sequence, change.ID); err != nil {
				return err
			}
		}
		advanced[change.Domain] = true
	}
	return nil
}

func settleResolvedNoteRequests(ctx context.Context, tx *sql.Tx, epoch string, sequence syncv1.Sequence, fileID string) error {
	_, err := tx.ExecContext(ctx, `UPDATE sync_outbox SET status='terminal',server_seq=?1
		WHERE epoch=?2 AND status='blocked' AND server_seq<?1 AND json_array_length(CAST(body AS TEXT),'$.units')=1
		AND json_extract(CAST(body AS TEXT),'$.units[0].rule')='notes' AND EXISTS (
			SELECT 1 FROM json_each(CAST(body AS TEXT),'$.units[0].changes') c WHERE c.value->>'type'='managed-file' AND c.value->>'entityId'=?3
		) AND NOT EXISTS (
			SELECT 1 FROM json_each(CAST(body AS TEXT),'$.units[0].changes') c WHERE c.value->>'type'='managed-file' AND c.value->>'entityId'<>?3
		)`, sequence, epoch, fileID)
	return err
}

func (r *Root) commitSyncClientUnits(ctx context.Context, tx *sql.Tx, epoch string, sequence syncv1.Sequence, requestID string, units []syncv1.CommittedUnit, advanced map[string]bool) error {
	if err := r.observeSyncStamps(ctx, tx, epoch, units); err != nil {
		return err
	}
	if err := advanceQueryDomains(ctx, tx, advanced); err != nil {
		return err
	}
	entry := syncv1.Entry{Seq: sequence, RequestID: requestID, Units: units}
	hasFiles := hasSyncFileChanges(units)
	if hasFiles {
		pending, err := syncv1.Encode(entry)
		if err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET pending_entry=? WHERE space_id=? AND epoch=?", pending, r.spaceID, epoch); err != nil {
			return err
		}
	} else if _, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET last_applied_seq=?,last_confirmed_at=? WHERE space_id=? AND epoch=?", sequence, time.Now().UnixMilli(), r.spaceID, epoch); err != nil {
		return err
	}
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	if hasFiles {
		return r.finishSyncClientPublication(ctx, epoch)
	}
	r.publishSyncState(ctx, entry)
	return nil
}

func (r *Root) finishSyncClientPublication(ctx context.Context, epoch string) error {
	var pending []byte
	if err := r.db["state"].QueryRowContext(ctx, "SELECT pending_entry FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&pending); err != nil {
		return err
	}
	if len(pending) == 0 {
		return nil
	}
	var entry syncv1.Entry
	if err := json.Unmarshal(pending, &entry); err != nil || entry.Seq < 1 {
		return ErrIncompatible
	}
	if err := r.publishSyncFiles(ctx, entry.Units); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET last_applied_seq=?,pending_entry=NULL,last_confirmed_at=? WHERE space_id=? AND epoch=?", entry.Seq, time.Now().UnixMilli(), r.spaceID, epoch); err != nil {
		return err
	}
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	r.publishSyncState(ctx, entry)
	return nil
}

func (r *Root) StageSyncCommitted(ctx context.Context, epoch string, raw []byte) error {
	var entry syncv1.Entry
	if len(raw) > syncv1.MaxPullBytes || json.Unmarshal(raw, &entry) != nil {
		return ErrIncompatible
	}
	return r.stageSyncCommitted(ctx, epoch, entry.Units)
}
func (r *Root) StageSyncBaseline(ctx context.Context, epoch string, entities []syncv1.Entity) error {
	unit := syncv1.CommittedUnit{}
	for _, entity := range entities {
		unit.Changes = append(unit.Changes, syncv1.CommittedChange{Entity: entity, Op: "upsert"})
	}
	return r.stageSyncCommitted(ctx, epoch, []syncv1.CommittedUnit{unit})
}
func (r *Root) stageSyncCommitted(ctx context.Context, epoch string, units []syncv1.CommittedUnit) error {
	stage := syncv1.Batch{Epoch: epoch}
	for _, unit := range units {
		input := syncv1.Unit{}
		for _, change := range unit.Changes {
			if change.Wire() != "platform:file-object" {
				continue
			}
			fields := map[string]syncv1.FieldChange{}
			for k, v := range change.Fields {
				fields[k] = syncv1.FieldChange{Value: v.Value}
			}
			input.Changes = append(input.Changes, syncv1.Change{EntityKey: change.EntityKey, Fields: fields, Blobs: change.Blobs})
		}
		stage.Units = append(stage.Units, input)
	}
	return r.stageSyncFileObjects(ctx, stage)
}
