package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"encoding/json/jsontext"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SyncRequest = syncv1.PushRequest

func (r *Root) SyncPush(ctx context.Context, peer syncv1.Peer, batch syncv1.Batch, hash string) (syncv1.Receipt, error) {
	replies, err := r.SyncPushGroup(ctx, peer, []SyncRequest{{Batch: batch, Hash: hash}})
	if len(replies) == 0 {
		return syncv1.Receipt{RequestID: batch.RequestID, Results: []syncv1.Result{}}, err
	}
	return replies[0], err
}

func (r *Root) SyncPushGroup(ctx context.Context, peer syncv1.Peer, requests []SyncRequest) ([]syncv1.Receipt, error) {
	return r.syncPushRequests(ctx, peer, requests, false)
}

func (r *Root) SyncPushWindow(ctx context.Context, peer syncv1.Peer, requests []SyncRequest) ([]syncv1.Receipt, error) {
	return r.syncPushRequests(ctx, peer, requests, true)
}

func (r *Root) syncPushRequests(ctx context.Context, peer syncv1.Peer, requests []SyncRequest, stopOnBlock bool) ([]syncv1.Receipt, error) {
	var accepted []syncv1.Receipt
	for len(requests) > 0 {
		var group syncGroup
		for _, req := range requests {
			if len(req.Batch.Units) != 1 {
				break
			}
			unit := &req.Batch.Units[0]
			ordered := ""
			if unit.Rule == "notes" {
				ordered = coldNoteTree
			}
			if !r.includeBoundedUnit(&group, unit, peer.Domains, 0, ordered) {
				break
			}
		}
		n := max(1, group.count)
		replies, err := r.pushGroup(ctx, peer, requests[:n], group.files, stopOnBlock)
		if err != nil {
			return accepted, err
		}
		accepted = append(accepted, replies...)
		if stopOnBlock && syncv1.StopsWindow(replies[len(replies)-1]) {
			break
		}
		requests = requests[n:]
	}
	return accepted, nil
}

func (r *Root) preparePush(ctx context.Context, peer syncv1.Peer, member syncv1.Member, batch syncv1.Batch, hash string, objects *[]syncv1.BlobRef) (syncv1.Receipt, error) {
	reply := syncv1.Receipt{RequestID: batch.RequestID, Results: []syncv1.Result{}}
	if len(batch.Units) != 1 || !contract.IsID(peer.DeviceID) || !syncv1.ValidDigest(hash) || batch.Epoch != peer.Epoch || batch.Validate() != nil {
		return reply, &syncv1.ProtocolError{Status: 400, Code: "invalid_request"}
	}
	past, err := r.syncReceipt(ctx, r.db["state"], peer.DeviceID, batch.RequestID, hash)
	if err != nil {
		return reply, err
	}
	var blobs []syncv1.BlobRef
	for _, unit := range batch.Units {
		if err := r.verifyTransaction(ctx, r.spaceID, batch.Epoch, peer.DeviceID, batch.RequestID, unit); err != nil {
			return reply, &syncv1.ProtocolError{Status: 400, Code: "invalid_transaction"}
		}
		if !bytes.Equal(member.PublicKey, unit.Transaction.PublicKey) || past == nil && unit.Transaction.MemberGeneration != member.Generation {
			return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
		}
		if choice := unit.FileResolution; choice != nil {
			if peer.Domains["platform"] != 1 || peer.Domains["content"] != 1 {
				return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied", RequestID: &batch.RequestID}
			}
			reply.Resolution = choice
			if choice.Blob != nil {
				blobs = append(blobs, *choice.Blob)
			}
		}
		if unit.WorkspaceClear != nil && peer.Domains["platform"] != 1 {
			return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied", RequestID: &batch.RequestID}
		}
		for _, change := range unit.Changes {
			if !syncAllowed(peer.Domains, change.Domain) {
				return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied", RequestID: &batch.RequestID}
			}
			if change.Wire() == "platform:managed-file" {
				var owner string
				err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner)
				if errors.Is(err, sql.ErrNoRows) {
					_ = json.Unmarshal(change.Fields["moduleKey"].Value, &owner)
				} else if err != nil {
					return reply, err
				}
				if syncFileDomain(owner) && (unit.Rule != owner || !syncAllowed(peer.Domains, owner)) {
					return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied", RequestID: &batch.RequestID}
				}
			}
			for _, ref := range change.Blobs {
				if len(blobs) == 0 || blobs[len(blobs)-1] != ref {
					blobs = append(blobs, ref)
				}
			}
		}
	}
	if past != nil {
		return *past, nil
	}
	missing, err := r.syncMissing(ctx, peer, blobs)
	if err != nil {
		return reply, err
	}
	if len(missing) > 0 {
		return reply, &syncv1.ProtocolError{Status: 409, Code: "missing_blob", RequestID: &batch.RequestID, Retryable: true, Details: map[string]any{"missing": missing}}
	}
	*objects = blobs
	return reply, nil
}

func (r *Root) pushCreations(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, requests []SyncRequest) ([]syncv1.CommittedUnit, error) {
	page := make(SyncPage, len(requests))
	for i, req := range requests {
		unit := &req.Batch.Units[0]
		if !r.coldCreation(unit) {
			return nil, ErrConflict
		}
		for _, change := range unit.Changes {
			if change.Patch != nil {
				return nil, ErrConflict
			}
			if err := r.acceptRecordPlan(ctx, tx, change.EntityKey, change.Fields[recordSchemaField].Value); err != nil {
				return nil, err
			}
		}
		page[i].entry = syncv1.Entry{WriterID: peer.DeviceID, RequestID: req.Batch.RequestID, Units: []syncv1.CommittedUnit{{Original: unit}}}
	}
	prepared, err := r.prepareVerifiedCreations(ctx, peer.Epoch, page)
	if err != nil {
		return nil, err
	}
	defer syncv1.Measure(ctx, "push.derive")()
	return r.deriveCreations(ctx, tx, peer.Epoch, prepared, nil)
}

func (r *Root) pushGroup(ctx context.Context, peer syncv1.Peer, requests []SyncRequest, files, stopOnBlock bool) ([]syncv1.Receipt, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if binding == nil || binding.Role != "hub" || binding.Epoch != peer.Epoch {
		return nil, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	member, err := r.SyncMember(ctx, peer.DeviceID)
	if peer.Generation != "" && (err != nil || peer.Generation != member.Generation) {
		return nil, &syncv1.ProtocolError{Status: 403, Code: "device_revoked"}
	}
	if err != nil {
		return nil, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	replies := make([]syncv1.Receipt, len(requests))
	objects := make([][]syncv1.BlobRef, len(requests))
	queueFiles := files && len(requests) > 1
	independent := queueFiles
	seen := map[string]int{}
	for i, req := range requests {
		reply, err := r.preparePush(ctx, peer, member, req.Batch, req.Hash, &objects[i])
		if err != nil {
			return nil, err
		}
		replies[i] = reply
		for _, ref := range objects[i] {
			if previous, ok := seen[ref.SHA256]; ok && previous != i {
				independent = false
			}
			seen[ref.SHA256] = i
		}
	}
	if err := r.stageObjects(ctx, len(objects), independent, func(work context.Context, index int) error {
		if len(objects[index]) == 0 {
			return nil
		}
		if err := r.promoteSyncBlobs(work, peer, objects[index]); err != nil {
			return err
		}
		return r.stageSyncFileObjects(work, requests[index].Batch)
	}); err != nil {
		return nil, err
	}
	if err := syncv1.Timed(ctx, "shared.wait", func() error { return r.beginSharedWrite(ctx) }); err != nil {
		return nil, err
	}
	defer r.sharedWrites.Unlock()
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	ctx, finish := r.measureSyncWrite(ctx, peer.Epoch, len(requests), files)
	defer finish()
	defer syncv1.Measure(ctx, "root.held")()
	if err := r.publishSyncPendingLocked(ctx, peer.Epoch); err != nil {
		return nil, syncPendingError(requests[0].Batch.RequestID, err)
	}
	if peer.Generation != "" {
		member, err := r.SyncMember(ctx, peer.DeviceID)
		if err != nil || member.Generation != peer.Generation {
			return nil, &syncv1.ProtocolError{Status: 403, Code: "device_revoked"}
		}
		if time.Now().UnixMilli() >= peer.Expires {
			return nil, &syncv1.ProtocolError{Status: 401, Code: "unauthenticated"}
		}
	}

	begin := syncv1.Measure(ctx, "state.begin")
	tx, err := r.db["state"].BeginTx(ctx, nil)
	begin()
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	keepPlans := false
	finishPlans := r.stageRecordPlans()
	defer func() { finishPlans(keepPlans) }()

	if err = r.guardState(ctx, tx); err != nil {
		return nil, err
	}

	var entries []syncv1.Entry
	if len(requests) > 1 && !slices.ContainsFunc(replies, func(reply syncv1.Receipt) bool { return reply.ServerSeq != nil }) {
		if err := r.checkSyncWrite(ctx, tx, peer.Epoch); err != nil {
			return nil, err
		}
		if _, err := tx.ExecContext(ctx, "SAVEPOINT creations"); err != nil {
			return nil, err
		}
		restore := r.stageRecordPlans()
		created, attempt := r.pushCreations(ctx, tx, peer, requests)
		restore(attempt == nil)
		if attempt != nil {
			if !projectionRejected(attempt) && !errors.Is(attempt, ErrDeclaration) {
				return nil, attempt
			}
			if _, err := tx.ExecContext(ctx, "ROLLBACK TO creations"); err != nil {
				return nil, err
			}
			syncv1.Count(ctx, "push.fallback", len(requests))
		} else {
			for i, unit := range created {
				slices.SortStableFunc(unit.Changes, func(x, y syncv1.CommittedChange) int { return syncRowRank(x.Wire()) - syncRowRank(y.Wire()) })
				result := syncv1.Result{State: "accepted", ConflictIDs: []string{}}
				for _, change := range unit.Changes {
					version := syncv1.EntityVersion{EntityKey: change.EntityKey, Revision: change.Revision, Clocks: map[string]syncv1.Stamp{}}
					for name, field := range change.Fields {
						version.Clocks[name] = field.Clock
					}
					for name, field := range change.Opaque {
						version.Clocks[name] = field.Clock
					}
					result.Entities = append(result.Entities, version)
				}
				replies[i].Results = []syncv1.Result{result}
				replies[i], err = r.storePushResult(ctx, tx, peer, requests[i].Hash, replies[i], &entries, []syncv1.CommittedUnit{unit}, files)
				if err != nil {
					return nil, err
				}
			}
			syncv1.Count(ctx, "push.batched", len(created))
		}
		if _, err := tx.ExecContext(ctx, "RELEASE creations"); err != nil {
			return nil, err
		}
	}
	for i := len(entries); i < len(requests); i++ {
		req := requests[i]
		if err = syncItem(ctx, tx, func() error {
			reply, err := r.commitSyncPush(ctx, tx, peer, req.Batch, req.Hash, replies[i], &entries, queueFiles)
			replies[i] = reply
			return err
		}); err != nil {
			return nil, err
		}
		if stopOnBlock && syncv1.StopsWindow(replies[i]) {
			replies = replies[:i+1]
			break
		}
	}
	if len(entries) == 0 {
		return replies, nil
	}
	pending := queueFiles || slices.ContainsFunc(entries, func(entry syncv1.Entry) bool { return hasSyncFileChanges(entry.Units) })
	if pending {
		var before syncv1.Sequence
		if err = tx.QueryRowContext(ctx, "SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, peer.Epoch).Scan(&before); err != nil {
			return nil, err
		}
		if err = r.queuePublication(ctx, tx, peer.Epoch, before, entries, true); err != nil {
			return nil, err
		}
	}
	if err = syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) }); err != nil {
		return nil, err
	}
	keepPlans = true
	if pending {
		if err = r.finishSyncClientPublication(ctx, peer.Epoch); err != nil {
			return nil, syncPendingError(entries[0].RequestID, err)
		}
	} else {
		for _, entry := range entries {
			r.publishSyncState(ctx, entry)
		}
	}
	syncv1.Count(ctx, "push.groups", 1)
	syncv1.Count(ctx, "push.entries", len(entries))
	return replies, nil
}

func syncPendingError(id string, err error) error {
	if err == nil {
		return nil
	}
	return &syncv1.ProtocolError{Status: 503, Code: "publication_pending", RequestID: &id, Retryable: true}
}

func (r *Root) syncReceipt(ctx context.Context, db stateReader, writer, request, hash string) (*syncv1.Receipt, error) {
	var prior string
	var raw []byte
	err := db.QueryRowContext(ctx, "SELECT body_sha256,result FROM hub_sync_receipts WHERE writer_id=? AND request_id=?", writer, request).Scan(&prior, &raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if prior != hash {
		return nil, &syncv1.ProtocolError{Status: 409, Code: "request_id_reused", RequestID: &request}
	}
	receipt := new(syncv1.Receipt)
	if err = json.Unmarshal(raw, receipt); err != nil {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return receipt, nil
}

func (r *Root) commitSyncPush(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, batch syncv1.Batch, hash string, reply syncv1.Receipt, entries *[]syncv1.Entry, queueFiles bool) (syncv1.Receipt, error) {
	if prior, err := r.syncReceipt(ctx, tx, peer.DeviceID, batch.RequestID, hash); err != nil {
		return reply, err
	} else if prior != nil {
		return *prior, nil
	}
	if reply.ServerSeq != nil {
		return reply, ErrConflict
	}
	units := make([]syncv1.CommittedUnit, 0, len(batch.Units))
	domains := make(map[string]bool)
	pendingFiles := queueFiles
	if err := r.checkSyncWrite(ctx, tx, peer.Epoch); err != nil {
		return reply, err
	}
	for _, unit := range batch.Units {
		accepted, result, changed, files, err := r.projectTransaction(ctx, tx, peer, batch.RequestID, unit)
		if err != nil {
			return reply, err
		}
		units = append(units, accepted)
		maps.Copy(domains, changed)
		pendingFiles = pendingFiles || files
		reply.Results = append(reply.Results, result)
	}
	if len(units) > 0 {
		if err := r.observeSyncStamps(ctx, tx, peer.Epoch, units); err != nil {
			return reply, err
		}
		if err := advanceQueryDomains(ctx, tx, domains); err != nil {
			return reply, err
		}
	}
	return r.storePushResult(ctx, tx, peer, hash, reply, entries, units, pendingFiles)
}

func (r *Root) storePushResult(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, hash string, reply syncv1.Receipt, entries *[]syncv1.Entry, units []syncv1.CommittedUnit, pendingFiles bool) (syncv1.Receipt, error) {
	defer syncv1.Measure(ctx, "push.log")()
	if len(units) > 0 {
		sequence, err := r.appendSyncLog(ctx, tx, peer.Epoch, peer.DeviceID, reply.RequestID, units, !pendingFiles)
		if err != nil {
			return reply, err
		}
		reply.ServerSeq = &sequence
		*entries = append(*entries, syncv1.Entry{Seq: sequence, WriterID: peer.DeviceID, RequestID: reply.RequestID, Units: units})
	}
	source, err := json.Marshal(reply)
	if err != nil {
		return reply, err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_receipts(writer_id,request_id,body_sha256,result,server_seq) VALUES(?,?,?,?,?)", peer.DeviceID, reply.RequestID, hash, source, reply.ServerSeq); err != nil {
		return reply, err
	}
	return reply, nil
}

func (r *Root) mergeSyncUnit(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, unit syncv1.Unit, written projectionRows) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {

	if unit.FileResolution != nil {
		accepted, hasFiles, err := r.applyFileResolution(ctx, tx, unit.Transaction, *unit.FileResolution)
		result := syncv1.Result{State: "accepted", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
		if errors.Is(err, ErrConflict) || errors.Is(err, ErrTypedRow) || errors.Is(err, ErrForbidden) || errors.Is(err, ErrNotFound) {
			result.State, result.Code, err = "rejected", "conflict_resolution_changed", nil
		}
		return accepted, result, map[string]bool{"platform": true}, hasFiles, err
	}
	if clear := unit.WorkspaceClear; clear != nil {
		result, err := mergeWorkspaceClear(ctx, tx, peer, clear)
		return committedWorkspaceClear(clear), result, map[string]bool{"platform": true}, false, err
	}
	accepted := syncv1.CommittedUnit{Kind: unit.Kind, Rule: unit.Rule, Changes: []syncv1.CommittedChange{}}
	result := syncv1.Result{State: "unchanged", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
	domains := map[string]bool{}
	hasFiles := false
	reject := func(code string) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {
		return syncv1.CommittedUnit{}, syncv1.Result{State: "rejected", Code: code, Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}, nil, false, nil
	}
	if unit.Rule == syncv1.WorkspaceOrderRule {
		var count int
		if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM workspaces WHERE deleted_at IS NULL").Scan(&count); err != nil {
			return accepted, result, domains, false, err
		}
		if count != len(unit.Changes) {
			return reject("stale_revision")
		}
	}
	for _, change := range unit.Changes {
		if err := r.acceptRecordPlan(ctx, tx, change.EntityKey, change.Fields[recordSchemaField].Value); err != nil {
			return reject("invalid_domain_change")
		}
	}
	changes := slices.Clone(unit.Changes)
	slices.SortStableFunc(changes, func(x, y syncv1.Change) int { return syncRowRank(x.Wire()) - syncRowRank(y.Wire()) })
	for _, change := range changes {
		adapter, ok := r.sharedRows[change.Wire()]
		if !ok || adapter.table == "shared_state_schema_identity" {
			return reject("invalid_domain_change")
		}
		current, err := readSyncEntity(ctx, tx, change.EntityKey)
		if err != nil {
			return accepted, result, domains, false, err
		}
		if change.Op == "upsert" && len(change.Fields) == 0 {
			if unit.Kind != "transaction" || len(change.Blobs) != 0 || current == nil || current.Deleted ||
				change.BaseRevision == nil || *change.BaseRevision != current.Revision {
				return reject("stale_revision")
			}
			continue
		}
		if unit.Rule == syncv1.WorkspaceOrderRule && (current == nil || current.Deleted) {
			return reject("stale_revision")
		}
		if change.Patch == nil && ((current == nil) != (change.BaseRevision == nil) || current != nil && *change.BaseRevision != current.Revision) {
			return reject("stale_revision")
		}
		known := func(name string) bool {
			return adapter.plan != nil && name == recordSchemaField || change.Wire() == "platform:managed-file" && name == "body" || slices.ContainsFunc(adapter.columns, func(column rowColumn) bool { return column.field == name })
		}
		var next syncv1.Entity
		var outcome string
		if change.Patch != nil {
			next, outcome, err = adapter.plan.mergePatch(ctx, tx, current, change, peer.DeviceID)
			if errors.Is(err, ErrConflict) {
				return reject("stale_revision")
			}
		} else {
			next, outcome, err = syncv1.Merge(current, change, peer.DeviceID, time.Now(), known)
		}
		if err != nil {
			return reject(err.Error())
		}
		if change.Type == attachmentCollection {
			ref, err := attachmentBlob(next.Fields["valuesJson"].Value, change.ID)
			if err != nil || len(change.Blobs) != 1 || change.Blobs[0] != ref || change.Op != "upsert" {
				return reject("invalid_domain_change")
			}
			next.Blobs = []syncv1.BlobRef{ref}
		}
		if outcome == "unchanged" {
			continue
		}
		if change.Wire() == "platform:managed-file" && change.Op == "delete" {
			if err := syncFileDeletion(&next, unit); err != nil {
				return reject("invalid_domain_change")
			}
		}
		if err := r.installSyncEntity(ctx, tx, adapter, next, false, peer, written); err != nil {
			if errors.Is(err, ErrConflict) || errors.Is(err, ErrIncompatible) || errors.Is(err, ErrForbidden) || errors.Is(err, ErrTypedRow) || errors.Is(err, ErrBodyTooLarge) {
				return reject("invalid_domain_change")
			}
			return accepted, result, domains, false, err
		}
		if err := writeSyncEntity(ctx, tx, next); err != nil {
			return accepted, result, domains, false, err
		}
		domains[change.Domain] = true
		hasFiles = hasFiles || change.Wire() == "platform:managed-file"
		accepted.Changes = append(accepted.Changes, syncv1.CommittedChange{Entity: next, Op: change.Op})
		versions := syncv1.EntityVersion{EntityKey: change.EntityKey, Revision: next.Revision, Clocks: map[string]syncv1.Stamp{}}
		for field := range change.Fields {
			if value, found := next.Fields[field]; found {
				versions.Clocks[field] = value.Clock
			}
			if value, found := next.Opaque[field]; found {
				versions.Clocks[field] = value.Clock
			}
		}
		result.Entities = append(result.Entities, versions)
		if outcome == "conflict" {
			result.State = "conflict"
			result.ConflictIDs = append(result.ConflictIDs, next.Conflicts[len(next.Conflicts)-1].ID)
		} else if result.State != "conflict" && (outcome == "merged" || result.State == "unchanged") {
			result.State = outcome
		}
	}
	if err := r.validateSyncUnit(ctx, tx, unit, accepted.Changes, written); err != nil {
		return reject("invalid_domain_change")
	}
	return accepted, result, domains, hasFiles, nil
}

func syncFileDeletion(entity *syncv1.Entity, unit syncv1.Unit) error {
	if entity.Tombstone == nil {
		return ErrTypedRow
	}
	var revision int64
	if json.Unmarshal(entity.Fields["revision"].Value, &revision) != nil {
		return ErrTypedRow
	}
	for _, version := range unit.Changes {
		if version.Wire() != "platform:managed-file-version" || version.Op != "upsert" || version.BaseRevision != nil {
			continue
		}
		var file string
		var declaredRevision int64
		var deleted bool
		if json.Unmarshal(version.Fields["fileId"].Value, &file) != nil || file != entity.ID ||
			json.Unmarshal(version.Fields["revision"].Value, &declaredRevision) != nil || declaredRevision != revision+1 ||
			json.Unmarshal(version.Fields["contentDeleted"].Value, &deleted) != nil || !deleted {
			continue
		}
		entity.Fields["revision"] = syncv1.Field{Value: version.Fields["revision"].Value, Clock: *entity.Tombstone}
		stamp := syncv1.Field{Value: version.Fields["createdAt"].Value, Clock: *entity.Tombstone}
		entity.Fields["deletedAt"], entity.Fields["updatedAt"] = stamp, stamp
		return nil
	}
	return ErrConflict
}

func syncRowRank(wire string) int {
	switch wire {
	case "platform:entity-ownership":
		return 0
	case "platform:workspace", "platform:file-object":
		return 1
	case "platform:workspace-panel", "platform:managed-file":
		return 2
	case "platform:managed-file-version":
		return 3
	default:
		return 4
	}
}
func (r *Root) installSyncEntity(ctx context.Context, tx *sql.Tx, adapter sharedRowAdapter, entity syncv1.Entity, baseline bool, peer syncv1.Peer, written projectionRows) error {
	if adapter.table != "entity_ownerships" {
		var domain, kind, classes string
		var container, purged sql.NullString
		err := tx.QueryRowContext(ctx, "SELECT owner_domain_key,entity_type_key,data_class,container_entity_id,purged_at FROM entity_ownerships WHERE entity_id=?", entity.ID).Scan(&domain, &kind, &classes, &container, &purged)
		if err != nil || domain != entity.Domain || kind != entity.Type || container.Valid || purged.Valid ||
			(domain == "platform" && classes != "platform") || (domain != "platform" && classes != "module") {
			return errors.Join(ErrForbidden, err)
		}
	}
	current, err := r.captureJournalRow(ctx, tx, adapter.wireType, entity.ID)
	if err != nil {
		return err
	}
	return r.installSyncRow(ctx, tx, tx, adapter, entity, baseline, peer, written, current)
}

func (r *Root) installSyncRow(ctx context.Context, tx *sql.Tx, writer stateWriter, adapter sharedRowAdapter, entity syncv1.Entity, baseline bool, peer syncv1.Peer, written projectionRows, current *contract.Mutation) error {
	var prior map[string]any
	if current != nil {
		prior = current.Payload()
	}
	row := make(map[string]any, len(adapter.columns))
	for _, column := range adapter.columns {
		value, set := prior[column.field]
		if field, ok := entity.Fields[column.field]; ok {
			raw := jsontext.Value(field.Value)
			switch raw.Kind() {
			case '"', 'n', 't', 'f':
				if err := json.Unmarshal(raw, &value); err != nil {
					return ErrTypedRow
				}
			case '0':
				if !json.Valid(raw) {
					return ErrTypedRow
				}
				value = json.Number(strings.TrimSpace(string(raw)))
			default:
				decoder := json.NewDecoder(bytes.NewReader(raw))
				decoder.UseNumber()
				if err := decoder.Decode(&value); err != nil {
					return ErrTypedRow
				}
			}
			set = true
		}
		if column.name == "deleted_at" && entity.Deleted && adapter.table != "managed_files" {
			if entity.Tombstone == nil {
				return ErrTypedRow
			}
			stamp := int64(entity.Tombstone.Millis) / 1000
			if before, ok := prior["updatedAt"].(string); ok {
				if parsed, err := parseSQLTime(before); err == nil && parsed > stamp {
					stamp = parsed
				}
			}
			value = formatSQLTime(stamp)
			set = true
		}
		if !set {
			return ErrTypedRow
		}
		decoded, err := column.decode(value)
		if err != nil {
			return err
		}
		row[column.name] = decoded
	}
	if row[adapter.primaryKey] != entity.ID {
		return ErrForbidden
	}
	if adapter.table == "managed_files" && row["module_key"] == "platform" {
		path, _ := row["logical_path"].(string)
		if strings.EqualFold(path, mobileHomePath) && (!baseline || path != mobileHomePath || entity.Deleted || row["deleted_at"] != nil || row["file_extension"] != "json") {
			return ErrForbidden
		}
	}
	if adapter.table == "managed_file_versions" && !baseline {
		var home bool
		if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM managed_files WHERE file_id=? AND module_key='platform' AND logical_path=? COLLATE NOCASE)", row["file_id"], mobileHomePath).Scan(&home); err != nil {
			return err
		}
		if home {
			return ErrForbidden
		}
	}
	if deleted, ok := row["deleted_at"].(int64); ok {
		if updated, _ := sqlInteger(row["updated_at"]); deleted > updated {
			row["updated_at"] = deleted
		}
	}
	if plan := r.definition.modules[entity.Domain]; plan != nil {
		if typed, exists := plan.rows[entity.Type]; exists {
			if _, err := typed.EncodeRow(row); err != nil {
				return err
			}
		}
	}
	if _, exists := row["created_at"]; exists && !validRecordTimes(row) {
		return ErrTypedRow
	}
	if current != nil {
		for _, column := range adapter.columns {
			immutable := adapter.plan != nil && (column.name == "created_at" || adapter.plan.spec.reference != nil && column.field != "" && column.name != "updated_at" && column.name != "deleted_at" && column.name != "revision") || adapter.table == "file_objects" || adapter.table == "managed_file_versions" ||
				adapter.table == "managed_files" && (column.name == "module_key" || column.name == "logical_path" || column.name == "file_extension") ||
				adapter.table == "workspace_panels" && (column.name == "workspace_id" || column.name == "module_key" || column.name == "view_key")
			if !immutable {
				continue
			}
			before, err := column.decode(prior[column.field])
			if err != nil || !equalDataValue(before, row[column.name]) {
				return ErrConflict
			}
		}
	}
	if adapter.table == "workspace_panels" && peer.DeviceID != "" && !entity.Deleted && (current == nil || prior["deletedAt"] != nil) {
		workspace, workspaceOK := row["workspace_id"].(string)
		module, moduleOK := row["module_key"].(string)
		view, viewOK := row["view_key"].(string)
		if !workspaceOK || !moduleOK || !viewOK || !contract.IsID(workspace) || !contract.PluginKey(module) || !contract.PluginKey(view) {
			return ErrTypedRow
		}
		var active bool
		if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM workspaces WHERE workspace_id=? AND deleted_at IS NULL)", workspace).Scan(&active); err != nil {
			return err
		}
		if !active {
			return ErrConflict
		}
		if err := r.admitNewPanel(ctx, tx, r.localDeviceID, workspace, module, view); err != nil {
			return err
		}
	}
	if adapter.table == "platform_user_preferences" && current == nil && peer.DeviceID != "" && peer.DeviceID != r.localDeviceID {
		if err := r.replaceInvalidPreference(ctx, tx, peer.Epoch); err != nil {
			return err
		}
	}
	if adapter.table == "file_objects" {
		if err := r.installSyncFileObject(ctx, tx, peer, row); err != nil {
			return err
		}
	}
	if adapter.table == "entity_ownerships" {
		domain, ok := row["owner_domain_key"].(string)
		kind, isKind := row["entity_type_key"].(string)
		if !ok || !isKind || r.sharedRows[domain+":"+kind].table == "" || row["container_entity_id"] != nil ||
			(domain == "platform" && row["data_class"] != "platform") || (domain != "platform" && row["data_class"] != "module") {
			return ErrForbidden
		}
		if purged := row["purged_at"]; purged != nil {
			stamp, valid := sqlInteger(purged)
			if peer.DeviceID != "" || domain != "platform" || kind != "file-object" && kind != "managed-file-version" && kind != "user-preferences" || !valid || stamp < 0 || stamp > maxSQLTime {
				return ErrForbidden
			}
		}
		if current != nil {
			if !equalDataValue(prior["ownerDomainKey"], row["owner_domain_key"]) || !equalDataValue(prior["entityTypeKey"], row["entity_type_key"]) {
				return ErrForbidden
			}
			if prior["purgedAt"] != nil && row["purged_at"] == nil {
				if peer.DeviceID != "" || kind != "managed-file-version" {
					return ErrForbidden
				}
				var durable bool
				err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM local_command_receipts WHERE device_id=? AND json_extract(result_json,'$.fileVersion.control.VersionID')=?)",
					r.localDeviceID, entity.ID).Scan(&durable)
				if err != nil || !durable {
					return errors.Join(ErrForbidden, err)
				}
			}
		}
	}
	if adapter.plan != nil {
		var revision any
		if current != nil {
			var ok bool
			revision, ok = wireInteger(prior["revision"])
			if !ok {
				return ErrTypedRow
			}
		}
		if adapter.plan.open {
			var fields map[string]any
			if contract.Decode(row["values_json"].([]byte), &fields) != nil {
				return ErrTypedRow
			}
			if _, err := adapter.plan.expandFields(ctx, nil, tx, RecordMutation{Values: fields}, nil); err != nil {
				return err
			}
		}
		if err := adapter.plan.save(ctx, writer, row, revision); err != nil {
			return err
		}
		if written != nil {
			value, err := adapter.mutation(row)
			if err != nil {
				return err
			}
			written[[2]string{adapter.wireType, entity.ID}] = value
		}
		return nil
	}
	if _, cold := writer.(*coldInserts); cold && written != nil && adapter.table != "entity_ownerships" {
		mutation, err := adapter.mutation(row)
		if err != nil {
			return err
		}
		written[[2]string{adapter.wireType, entity.ID}] = mutation
	}
	values := make([]any, len(adapter.columns))
	for i, column := range adapter.columns {
		values[i] = row[column.name]
	}
	_, err := writer.ExecContext(ctx, adapter.upsertSQL, values...)
	return dataConstraint(err)
}

func (r *Root) validateSyncUnit(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, accepted []syncv1.CommittedChange, written projectionRows) error {
	workspace := false
	for _, change := range unit.Changes {
		if change.Wire() == "platform:workspace" || change.Wire() == "platform:workspace-panel" {
			workspace = true
		}
	}
	for _, change := range accepted {
		if change.Wire() == "platform:entity-ownership" {
			var domain, kind string
			if json.Unmarshal(change.Fields["ownerDomainKey"].Value, &domain) != nil || json.Unmarshal(change.Fields["entityTypeKey"].Value, &kind) != nil {
				return ErrTypedRow
			}
			row, err := written.read(ctx, r, tx, domain+":"+kind, change.ID)
			if err != nil || row == nil {
				return errors.Join(ErrForbidden, err)
			}
		}
		if change.Wire() != "platform:managed-file" {
			continue
		}
		var owner string
		if json.Unmarshal(change.Fields["moduleKey"].Value, &owner) != nil {
			return ErrTypedRow
		}
		head, err := r.managedFileRecord(ctx, tx, owner, "f.file_id=? AND v.revision=f.revision", change.ID)
		if err != nil {
			return err
		}
		if head.control.Size > managedProjectionLimit(&head.control) {
			return ErrBodyTooLarge
		}
		if head.control.ContentDeleted != change.Deleted {
			return ErrConflict
		}
		if field, exists := change.Fields["body"]; exists {
			var ref syncv1.TextRef
			if head.control.Extension != "md" || syncv1.Decode(field.Value, &ref) != nil ||
				head.control.ContentHash != ref.SHA256 || head.control.Size != int64(ref.Bytes) {
				return ErrConflict
			}
		}
	}
	if workspace {
		return r.validateManagedGraph(tx)
	}
	return nil
}
