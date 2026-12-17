package storage

import (
	"bytes"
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

func (r *Root) SyncPosition(ctx context.Context, epoch string, hub bool) (syncv1.Sequence, syncv1.Sequence, error) {
	var persisted, published syncv1.Sequence
	query := "SELECT COALESCE(json_extract(CAST(pending_entry AS TEXT),'$.seq'),last_applied_seq),last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?"
	if hub {
		query = "SELECT latest_seq,visible_seq FROM sync_cursor WHERE space_id=? AND epoch=?"
	}
	err := r.db["state"].QueryRowContext(ctx, query, r.spaceID, epoch).Scan(&persisted, &published)
	return persisted, published, err
}

const sentOutgoingSQL = `SELECT request_id,body,body_sha256,status,local_order FROM sync_outbox INDEXED BY sync_outbox_status_order
 WHERE status='sent' AND epoch=?1 AND local_order>?2 ORDER BY local_order LIMIT 4`

const waitingOutgoingSQL = `SELECT request_id,body,body_sha256,status,local_order FROM sync_outbox INDEXED BY sync_outbox_status_order
 WHERE status='queued' AND epoch=?1 AND local_order>?2
 UNION ALL SELECT request_id,body,body_sha256,status,local_order FROM sync_outbox INDEXED BY sync_outbox_status_order
 WHERE status='blocked' AND epoch=?1 AND local_order>?2 ORDER BY local_order LIMIT 4`

const readyProjectionSQL = `SELECT EXISTS(SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=? AND phase='ready' AND json_extract(descriptor,'$.baseline.expectedRevision')+1>=?)`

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
	window, err := r.ClaimSyncWindow(ctx, epoch, 1)
	if len(window) == 0 {
		return nil, err
	}
	return &window[0], err
}

func (r *Root) ClaimSyncWindow(ctx context.Context, epoch string, limit int) ([]SyncOutgoing, error) {
	if limit < 1 || limit > syncv1.MaxPushFrames {
		return nil, ErrIncompatible
	}

	defer syncv1.Measure(ctx, "queue")()
retry:
	for ctx.Err() == nil {
		var selected []syncOutgoingCandidate
		size := 1
		position := syncOutgoingPosition{sent: true, order: -1}
		blocked := map[syncv1.EntityKey]bool{}
		var revision int64 = -1
	scan:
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
				break
			}
			for _, candidate := range candidates {
				if len(selected) > 0 && (candidate.sent != selected[0].sent || size+4+len(candidate.Body) > syncv1.MaxEnvelopeBytes) {
					break scan
				}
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

				selected = append(selected, candidate)
				size += 4 + len(candidate.Body)
				if len(selected) == limit {
					break scan
				}
			}
		}
		if len(selected) == 0 {
			return nil, nil
		}
		marked, err := r.claimOutgoing(ctx, epoch, selected, revision)
		if err != nil {
			return nil, err
		}
		if !marked {
			continue retry
		}
		window := make([]SyncOutgoing, len(selected))
		for i := range selected {
			window[i] = selected[i].SyncOutgoing
		}
		return window, nil
	}
	return nil, ctx.Err()
}

func (r *Root) readSyncOutgoing(ctx context.Context, epoch string, position syncOutgoingPosition) ([]syncOutgoingCandidate, int64, error) {
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	defer syncv1.Measure(ctx, "root.held")()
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
	if position.sent {
		sent, err := outgoingPage(ctx, db, sentOutgoingSQL, epoch, position.order)
		if err != nil || len(sent) != 0 {
			return sent, revision, err
		}
		position.order = -1
	}
	candidates, err := outgoingPage(ctx, db, waitingOutgoingSQL, epoch, position.order)
	return candidates, revision, err
}

func outgoingPage(ctx context.Context, db *sql.DB, query, epoch string, after int64) ([]syncOutgoingCandidate, error) {
	rows, err := db.QueryContext(ctx, query, epoch, after)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var candidates []syncOutgoingCandidate
	for rows.Next() {
		var candidate syncOutgoingCandidate
		if err := rows.Scan(&candidate.RequestID, &candidate.Body, &candidate.hash, &candidate.status, &candidate.order); err != nil {
			return nil, err
		}
		candidate.sent = candidate.status == "sent"
		candidates = append(candidates, candidate)
	}
	return candidates, rows.Err()
}

func (r *Root) claimOutgoing(ctx context.Context, epoch string, selected []syncOutgoingCandidate, revision int64) (bool, error) {
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	defer syncv1.Measure(ctx, "root.held")()
	if err := r.RequireRuntime(); err != nil {
		return false, err
	}
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return false, err
	}
	db := r.db["state"]

	defer syncv1.Measure(ctx, "state.claim")()
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return false, err
	}
	defer tx.Rollback()
	var current int64
	if err = tx.QueryRowContext(ctx, "SELECT total_changes()").Scan(&current); err != nil || current != revision {
		return false, err
	}
	for _, candidate := range selected {
		if candidate.sent {
			var exists bool
			if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND status='sent' AND body_sha256=? AND body=?)", epoch, candidate.RequestID, candidate.hash, candidate.Body).Scan(&exists); err != nil || !exists {
				return false, err
			}
			continue
		}
		if err = requireOne(tx.ExecContext(ctx, "UPDATE sync_outbox SET status='sent' WHERE epoch=? AND request_id=? AND status='queued' AND body_sha256=? AND body=?", epoch, candidate.RequestID, candidate.hash, candidate.Body)); err != nil {
			return false, err
		}
	}
	return true, tx.Commit()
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
			var owner string
			if err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner); err != nil {
				if errors.Is(err, sql.ErrNoRows) {
					return false, nil
				}
				return false, err
			}
			var ready bool
			if err := r.db["runtime"].QueryRowContext(ctx, readyProjectionSQL, owner, change.ID, requested).Scan(&ready); err != nil || !ready {
				return false, err
			}
		}
	}
	return true, nil
}

func (r *Root) ConfirmSyncOutgoing(ctx context.Context, receipt syncv1.Receipt) error {
	return r.ConfirmSyncWindow(ctx, nil, []syncv1.Receipt{receipt})
}

func matchesLocalCommit(unit syncv1.Unit, result syncv1.Result, writer string) bool {
	if unit.Transaction == nil || unit.Transaction.WriterID != writer || unit.WorkspaceClear != nil || unit.FileResolution != nil || result.State != "accepted" || result.Code != "" || len(result.ConflictIDs) != 0 {
		return false
	}
	if mobileHomeFileID(unit) != "" {
		return len(result.Entities) == 0
	}
	versions := make(map[syncv1.EntityKey]syncv1.EntityVersion, len(result.Entities))
	for _, version := range result.Entities {
		versions[version.EntityKey] = version
	}
	if len(versions) != len(result.Entities) || len(versions) == 0 {
		return false
	}
	for _, change := range unit.Changes {
		if change.Op == "upsert" && len(change.Fields) == 0 {
			continue
		}
		revision := syncv1.Sequence(1)
		if change.BaseRevision != nil {
			revision += *change.BaseRevision
		}
		version, ok := versions[change.EntityKey]
		if !ok || version.Revision != revision || len(version.Clocks) != len(change.Fields) {
			return false
		}
		for name, field := range change.Fields {
			if version.Clocks[name] != (syncv1.Stamp{TimeStamp: field.Clock, Writer: writer}) {
				return false
			}
		}
		delete(versions, change.EntityKey)
	}
	return len(versions) == 0
}

func (r *Root) ConfirmSyncWindow(ctx context.Context, window []SyncOutgoing, receipts []syncv1.Receipt) error {
	if len(receipts) == 0 || len(receipts) > syncv1.MaxPushFrames || window != nil && (len(receipts) > len(window) || len(receipts) < len(window) && !syncv1.StopsWindow(receipts[len(receipts)-1])) {
		return ErrIncompatible
	}
	for i, receipt := range receipts {
		if !contract.IsID(receipt.RequestID) || window != nil && (receipt.RequestID != window[i].RequestID || i+1 < len(receipts) && syncv1.StopsWindow(receipt)) {
			return ErrIncompatible
		}
	}
	if window == nil && len(receipts) != 1 {
		return ErrIncompatible
	}
	if err := syncv1.Timed(ctx, "shared.wait", func() error { return r.beginSharedWrite(ctx) }); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	defer syncv1.Measure(ctx, "root.held")()
	if r.syncSwitch.Load() != nil {
		return ErrSyncSwitchPending
	}
	begin := syncv1.Measure(ctx, "state.begin")
	tx, err := r.db["state"].BeginTx(ctx, nil)
	begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	invalid := false
	for i, receipt := range receipts {
		var source []byte
		if err := tx.QueryRowContext(ctx, "SELECT body FROM sync_outbox WHERE request_id=? AND status='sent'", receipt.RequestID).Scan(&source); err != nil {
			if window == nil && errors.Is(err, sql.ErrNoRows) {
				return nil
			}
			return err
		}
		if window != nil && !bytes.Equal(window[i].Body, source) {
			return ErrConflict
		}
		var sent syncv1.Batch
		if syncv1.Decode(source, &sent) != nil || len(sent.Units) != len(receipt.Results) {
			return ErrIncompatible
		}
		if err := r.guardSyncEpoch(ctx, sent.Epoch); err != nil {
			return err
		}
		status := "terminal"
		for index, result := range receipt.Results {
			if result.State == "received" && result.Code == "projection_invalid" {
				if receipt.ServerSeq == nil || *receipt.ServerSeq == 0 || len(result.Entities) != 0 || len(result.ConflictIDs) != 0 {
					return ErrIncompatible
				}
				if err := r.retireInvalidCreation(ctx, tx, sent); err != nil {
					return err
				}
				invalid = true
				status = "blocked"
			}
			switch result.State {
			case "accepted", "unchanged", "merged", "received":
				if sent.Units[index].FileResolution != nil && result.State != "accepted" {
					status = "blocked"
				}
			case "conflict":
				contract := r.projection.Load()
				if sent.Units[index].FileResolution != nil || contract != nil && contract.BlockDependents != nil && contract.BlockDependents(sent.Units[index]) {
					status = "blocked"
				}
			case "rejected":
				status = "blocked"
			default:
				return ErrIncompatible
			}
		}
		if _, err := tx.ExecContext(ctx, "UPDATE sync_outbox SET status=?,server_seq=? WHERE request_id=? AND status='sent'", status, receipt.ServerSeq, receipt.RequestID); err != nil {
			return err
		}
		if status == "terminal" {
			if window != nil && receipt.ServerSeq != nil && len(sent.Units) == 1 && matchesLocalCommit(sent.Units[0], receipt.Results[0], r.localDeviceID) {
				if err := r.verifyTransaction(ctx, r.spaceID, sent.Epoch, r.localDeviceID, receipt.RequestID, sent.Units[0]); err != nil {
					return err
				}
				applied, err := tx.ExecContext(ctx, `UPDATE sync_cursor SET last_applied_seq=?1,last_confirmed_at=?2
					WHERE space_id=?3 AND epoch=?4 AND last_applied_seq=?1-1 AND pending_entry IS NULL
					AND coalesce(json_array_length(CAST(held_entries AS TEXT)),0)=0
					AND EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?5 AND json_extract(value,'$.State')='applied')`,
					*receipt.ServerSeq, time.Now().UnixMilli(), r.spaceID, sent.Epoch, "v2tx:"+sent.Units[0].Transaction.ID)
				if err != nil {
					return err
				}
				if n, err := applied.RowsAffected(); err != nil {
					return err
				} else if n == 1 {
					syncv1.Count(ctx, "window.local", 1)
					continue
				}
			}
			if _, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET last_confirmed_at=? WHERE space_id=? AND epoch=?", time.Now().UnixMilli(), r.spaceID, sent.Epoch); err != nil {
				return err
			}
		}
	}
	if len(window) > len(receipts) {
		for _, unexecuted := range window[len(receipts):] {
			if err = requireOne(tx.ExecContext(ctx, "UPDATE sync_outbox SET status='queued' WHERE status='sent' AND request_id=? AND body=?", unexecuted.RequestID, unexecuted.Body)); err != nil {
				return err
			}
		}
	}
	if err := syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) }); err != nil {
		return err
	}
	if invalid {
		r.publishState()
	}
	return nil
}

func (r *Root) ReceiveSyncEntry(ctx context.Context, epoch string, raw []byte, expected syncv1.Sequence, domains map[string]int, fetch func([]syncv1.BlobRef) error) error {
	_, err := r.ReceiveSyncPage(ctx, epoch, []json.RawMessage{raw}, expected, domains, func(_ context.Context, refs []syncv1.BlobRef) error { return fetch(refs) })
	return err
}

func syncEntryBlobs(entry syncv1.Entry) []syncv1.BlobRef {

	var refs []syncv1.BlobRef
	seen := map[syncv1.BlobRef]bool{}
	add := func(values ...syncv1.BlobRef) {
		for _, ref := range values {
			if !seen[ref] {
				refs = append(refs, ref)
				seen[ref] = true
			}
		}
	}
	for _, unit := range entry.Units {
		if original := unit.Original; original != nil {
			for _, change := range original.Changes {
				add(change.Blobs...)
			}
			if choice := original.FileResolution; choice != nil && choice.Blob != nil {
				add(*choice.Blob)
			}
			continue
		}
		for _, change := range unit.Changes {
			add(change.References()...)
		}
	}
	return refs
}

func (r *Root) ApplySyncEntry(ctx context.Context, epoch string, raw []byte, domains map[string]int) error {
	var entry syncv1.Entry
	if len(raw) > syncv1.MaxPullBytes || syncv1.Timed(ctx, "decode", func() error { return json.Unmarshal(raw, &entry) }) != nil || entry.Seq < 1 {
		return ErrIncompatible
	}
	return r.applySyncEntries(ctx, epoch, &entry, raw, domains, false)
}

func (r *Root) ApplySyncBaseline(ctx context.Context, epoch string, sequence syncv1.Sequence, changes []syncv1.Entity, domains map[string]int) error {
	committed := syncv1.CommittedUnit{Kind: "transaction", Rule: "checkpoint"}
	deferred := map[string]string{}
	if domains["platform"] == 1 {
		for _, entity := range changes {
			if !syncAllowed(domains, entity.Domain) {
				deferred[entity.ID] = entity.Domain
			}
			if entity.Wire() == "platform:managed-file" {
				var owner string
				if json.Unmarshal(entity.Fields["moduleKey"].Value, &owner) == nil && syncFileDomain(owner) && !syncAllowed(domains, owner) {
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
	return r.applyReceived(ctx, epoch, []syncInput{{*entry, raw}}, domains, baseline, hasSyncFileChanges(entry.Units))
}

func (r *Root) applyReceived(ctx context.Context, epoch string, inputs []syncInput, domains map[string]int, baseline, files bool) error {
	if err := syncv1.Timed(ctx, "shared.wait", func() error { return r.beginSharedWrite(ctx) }); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	ctx, finish := r.measureSyncWrite(ctx, epoch, len(inputs), files)
	defer finish()
	defer syncv1.Measure(ctx, "root.held")()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	if err := r.finishSyncClientPublication(ctx, epoch); err != nil {
		return err
	}
	begin := syncv1.Measure(ctx, "state.begin")
	tx, err := r.db["state"].BeginTx(ctx, nil)
	begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	keepPlans := false
	finishPlans := r.stageRecordPlans()
	defer func() { finishPlans(keepPlans) }()
	var after syncv1.Sequence
	if err = tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&after); err != nil {
		return err
	}
	entries := make([]syncv1.Entry, 0, len(inputs))
	var view heldSyncView
	for _, input := range inputs {
		if input.entry.Seq <= after {
			continue
		}
		if !baseline && input.entry.Seq != after+1+syncv1.Sequence(len(entries)) {
			return ErrConflict
		}
		if err := syncItem(ctx, tx, func() error {
			entry, err := r.projectReceived(ctx, tx, epoch, &input.entry, input.raw, domains, baseline, &view)
			if err == nil {
				entries = append(entries, entry)
			}
			return err
		}); err != nil {
			return err
		}
	}
	if len(entries) == 0 {
		return nil
	}
	if err = r.commitReceived(ctx, tx, epoch, after, entries); err != nil {
		return err
	}
	keepPlans = true
	syncv1.Count(ctx, "pull.groups", 1)
	syncv1.Count(ctx, "pull.entries", len(entries))
	if len(entries) > 1 {
		syncv1.Count(ctx, "pull.grouped", len(entries))
	}
	return nil
}

type heldSyncView struct {
	entries []heldSyncEntry
	blocked map[string]bool
}

func (r *Root) projectReceived(ctx context.Context, tx *sql.Tx, epoch string, entry *syncv1.Entry, raw []byte, domains map[string]int, baseline bool, view *heldSyncView) (result syncv1.Entry, err error) {
	advanced := map[string]bool{}
	committed := []syncv1.CommittedUnit{}
	if view.blocked == nil {
		if err := r.readHeldSyncEntries(ctx, tx, epoch, &view.entries); err != nil {
			return result, err
		}
		view.blocked = map[string]bool{}
		if !baseline {
			for _, pending := range view.entries {
				var unit syncv1.CommittedUnit
				if err := syncv1.Decode(pending.Body, &unit); err != nil {
					return result, ErrIncompatible
				}
				blockSyncUnit(unit, view.blocked)
			}
		}
	}
	held, blocked := view.entries, view.blocked
	heldChanged := baseline && len(held) != 0
	if baseline {
		held = nil
	}
	var envelope struct{ Units []json.RawMessage }
	for index, unit := range entry.Units {
		if original := unit.Original; original != nil {
			signed := original.Transaction
			if signed == nil || signed.WriterID != entry.WriterID || signed.RequestID != entry.RequestID {
				return result, ErrForbidden
			}
		}
		if clear := unit.WorkspaceClear; clear != nil && (clear.Stamp.Writer != entry.WriterID || len(entry.Units) != 1) {
			return result, ErrIncompatible
		}
		if syncUnitUnavailable(unit, domains, blocked) {
			if original := unit.Original; original != nil {
				if err := r.verifyTransaction(ctx, r.spaceID, epoch, entry.WriterID, entry.RequestID, *original); err != nil {
					return result, err
				}
			}
			var body []byte
			if len(raw) != 0 {
				if envelope.Units == nil {
					if err := json.Unmarshal(raw, &envelope); err != nil || len(envelope.Units) != len(entry.Units) {
						return result, ErrIncompatible
					}
				}
				body = envelope.Units[index]
			} else {
				body, err = syncv1.Encode(unit)
				if err != nil {
					return result, err
				}
			}
			held = append(held, heldSyncEntry{Sequence: entry.Seq, Body: body})
			heldChanged = true
			blockSyncUnit(unit, blocked)
			continue
		}
		unit, err = r.projectSyncEntry(ctx, tx, epoch, entry.Seq, unit, advanced, baseline, domains)
		if err != nil {
			return result, err
		}
		committed = append(committed, unit)
	}
	if heldChanged {
		*view = heldSyncView{}
		if err := r.writeHeldSyncEntries(ctx, tx, epoch, held); err != nil {
			return result, err
		}
	}
	if err = r.observeSyncStamps(ctx, tx, epoch, committed); err != nil {
		return result, err
	}
	result = syncv1.Entry{Seq: entry.Seq, WriterID: entry.WriterID, RequestID: entry.RequestID, Units: committed}
	return result, advanceQueryDomains(ctx, tx, advanced)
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
	var pending bool
	if err := r.db["state"].QueryRowContext(ctx, "SELECT pending_entry IS NOT NULL OR held_entries IS NOT NULL FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&pending); err != nil || !pending {
		return err
	}
	if err := syncv1.Timed(ctx, "shared.wait", func() error { return r.beginSharedWrite(ctx) }); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	defer syncv1.Measure(ctx, "root.held")()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	if err := r.finishSyncClientPublication(ctx, epoch); err != nil {
		return err
	}
	for {
		more, err := r.replayHeldGroup(ctx, epoch, domains)
		if err != nil || !more {
			return err
		}
	}
}

func (r *Root) replayHeldGroup(ctx context.Context, epoch string, domains map[string]int) (bool, error) {
	begin := syncv1.Measure(ctx, "state.begin")
	tx, err := r.db["state"].BeginTx(ctx, nil)
	begin()
	if err != nil {
		return false, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return false, err
	}
	var held []heldSyncEntry
	if err := r.readHeldSyncEntries(ctx, tx, epoch, &held); err != nil {
		return false, err
	}
	committed := []syncv1.CommittedUnit{}
	retained := []heldSyncEntry{}
	blocked := map[string]bool{}
	advanced := map[string]bool{}
	for i, entry := range held {
		var unit syncv1.CommittedUnit
		if err := syncv1.Decode(entry.Body, &unit); err != nil {
			return false, ErrIncompatible
		}
		if syncUnitUnavailable(unit, domains, blocked) {
			blockSyncUnit(unit, blocked)
			retained = append(retained, entry)
			continue
		}
		unit, err = r.projectSyncEntry(ctx, tx, epoch, entry.Sequence, unit, advanced, false, domains)
		if err != nil {
			return false, err
		}
		committed = append(committed, unit)
		if hasSyncFileChanges(committed) || len(committed) >= 8 {
			retained = append(retained, held[i+1:]...)
			break
		}
	}
	if len(committed) == 0 {
		return false, nil
	}
	if err := r.writeHeldSyncEntries(ctx, tx, epoch, retained); err != nil {
		return false, err
	}
	var seq syncv1.Sequence
	if err := tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&seq); err != nil {
		return false, err
	}
	return len(retained) > 0, r.commitSyncClientUnits(ctx, tx, epoch, seq, "", committed, advanced)
}

func (r *Root) projectSyncEntry(ctx context.Context, tx *sql.Tx, epoch string, seq syncv1.Sequence, unit syncv1.CommittedUnit, advanced map[string]bool, baseline bool, domains map[string]int) (syncv1.CommittedUnit, error) {
	if unit.Original == nil {
		return unit, r.installCommittedSyncUnit(ctx, tx, epoch, seq, unit, advanced, baseline)
	}
	signed := unit.Original.Transaction
	if signed == nil {
		return unit, ErrIncompatible
	}
	peer := syncv1.Peer{DeviceID: signed.WriterID, Epoch: epoch, Domains: domains}
	projected, _, changed, _, err := r.projectTransaction(ctx, tx, peer, signed.RequestID, *unit.Original)
	maps.Copy(advanced, changed)
	return projected, err
}

func blockSyncUnit(unit syncv1.CommittedUnit, blocked map[string]bool) {
	if unit.Original != nil {
		blocked[transactionOwner(*unit.Original)] = true
		return
	}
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
	if original := unit.Original; original != nil {
		owner := transactionOwner(*original)
		return blocked[owner] || !syncAllowed(domains, owner) || slices.ContainsFunc(original.Changes, func(change syncv1.Change) bool {
			return !syncAllowed(domains, change.Domain)
		})
	}
	fileRule := syncFileDomain(unit.Rule)
	return unit.WorkspaceClear != nil && (domains["platform"] != 1 || blocked["platform"]) ||
		fileRule && (!syncAllowed(domains, unit.Rule) || blocked[unit.Rule]) ||
		slices.ContainsFunc(unit.Changes, func(change syncv1.CommittedChange) bool {
			return !syncAllowed(domains, change.Domain) || blocked[change.Domain] &&
				change.Wire() != "platform:entity-ownership" && (!fileRule || change.Domain != "platform")
		})
}

func (r *Root) installCommittedSyncUnit(ctx context.Context, tx *sql.Tx, epoch string, sequence syncv1.Sequence, unit syncv1.CommittedUnit, advanced map[string]bool, baseline bool) error {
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
	for _, change := range unit.Changes {
		if err := r.acceptRecordPlan(ctx, tx, change.EntityKey, change.Fields[recordSchemaField].Value); err != nil {
			return err
		}
	}
	slices.SortStableFunc(unit.Changes, func(x, y syncv1.CommittedChange) int { return syncRowRank(x.Wire()) - syncRowRank(y.Wire()) })
	for _, change := range unit.Changes {
		adapter, known := r.sharedRows[change.Wire()]
		if !known || adapter.table == "shared_state_schema_identity" || !change.EntityKey.Valid() {
			return ErrIncompatible
		}
		if err := r.installSyncEntity(ctx, tx, adapter, change.Entity, baseline, syncv1.Peer{Epoch: epoch}, nil); err != nil {
			return err
		}
		if err := writeSyncEntity(ctx, tx, change.Entity); err != nil {
			return err
		}
		if change.Wire() == "platform:managed-file" && len(change.Conflicts) == 0 {
			if err := settleResolvedFileRequests(ctx, tx, epoch, sequence, change.ID); err != nil {
				return err
			}
		}
		advanced[change.Domain] = true
	}
	if baseline {
		return r.validateMobileHomeBaseline(ctx, tx)
	}
	return nil
}

func settleResolvedFileRequests(ctx context.Context, tx *sql.Tx, epoch string, sequence syncv1.Sequence, fileID string) error {
	_, err := tx.ExecContext(ctx, `UPDATE sync_outbox SET status='terminal',server_seq=?1
		WHERE epoch=?2 AND status='blocked' AND server_seq<?1 AND json_array_length(CAST(body AS TEXT),'$.units')=1
		AND EXISTS (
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
	var before syncv1.Sequence
	if err := tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&before); err != nil {
		return err
	}
	return r.commitReceived(ctx, tx, epoch, before, []syncv1.Entry{entry})
}

func (r *Root) commitReceived(ctx context.Context, tx *sql.Tx, epoch string, before syncv1.Sequence, entries []syncv1.Entry) error {
	files := slices.ContainsFunc(entries, func(entry syncv1.Entry) bool { return hasSyncFileChanges(entry.Units) })
	if files {
		if err := r.queuePublication(ctx, tx, epoch, before, entries, false); err != nil {
			return err
		}
	} else if err := requireOne(tx.ExecContext(ctx, "UPDATE sync_cursor SET last_applied_seq=?,last_confirmed_at=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry IS NULL", entries[len(entries)-1].Seq, time.Now().UnixMilli(), r.spaceID, epoch, before)); err != nil {
		return err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	if err := syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) }); err != nil {
		return err
	}
	if files {
		return r.finishSyncClientPublication(ctx, epoch)
	}
	for _, entry := range entries {
		r.publishSyncState(ctx, entry)
	}
	return nil
}

func (r *Root) StageSyncCommitted(ctx context.Context, epoch string, raw []byte) error {
	var entry syncv1.Entry
	if len(raw) > syncv1.MaxPullBytes || syncv1.Timed(ctx, "decode", func() error { return json.Unmarshal(raw, &entry) }) != nil {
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
		if unit.Original != nil {
			stage.Units = append(stage.Units, *unit.Original)
			continue
		}
		input := syncv1.Unit{}
		for _, change := range unit.Changes {
			if change.Wire() != "platform:file-object" && change.Type != attachmentCollection {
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
