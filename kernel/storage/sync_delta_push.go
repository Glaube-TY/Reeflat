package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) SyncPush(ctx context.Context, peer syncv1.Peer, batch syncv1.Batch, hash string) (syncv1.Receipt, error) {
	reply := syncv1.Receipt{RequestID: batch.RequestID, Results: []syncv1.Result{}}
	if !contract.IsID(peer.DeviceID) || !syncv1.ValidDigest(hash) || batch.Epoch != peer.Epoch || batch.Validate() != nil {
		return reply, &syncv1.ProtocolError{Status: 400, Code: "invalid_request"}
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return reply, err
	}
	if binding == nil || binding.Role != "hub" || binding.Epoch != peer.Epoch {
		return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	past, err := r.syncReceipt(ctx, r.db["state"], peer.DeviceID, batch.RequestID, hash)
	if err != nil {
		return reply, err
	}
	if past != nil {
		if err := r.PublishSyncPending(ctx, peer.Epoch); err != nil {
			return reply, syncPendingError(batch.RequestID, err)
		}
		return *past, nil
	}
	var blobs []syncv1.BlobRef
	for _, unit := range batch.Units {
		if choice := unit.FileResolution; choice != nil {
			if peer.Domains["platform"] != 1 || peer.Domains["notes"] != 1 {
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
			if peer.Domains[change.Domain] != 1 {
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
				if syncFileDomain(owner) && (unit.Rule != owner || peer.Domains[owner] != 1) {
					return reply, &syncv1.ProtocolError{Status: 403, Code: "scope_denied", RequestID: &batch.RequestID}
				}
			}
			blobs = append(blobs, change.Blobs...)
		}
	}
	missing, err := r.SyncMissing(ctx, peer, blobs)
	if err != nil {
		return reply, err
	}
	if len(missing) > 0 {
		return reply, &syncv1.ProtocolError{Status: 409, Code: "missing_blob", RequestID: &batch.RequestID, Retryable: true, Details: map[string]any{"missing": missing}}
	}
	if err := r.promoteSyncBlobs(ctx, peer, blobs); err != nil {
		return reply, err
	}
	if err := r.stageSyncFileObjects(ctx, batch); err != nil {
		return reply, err
	}
	markdown, err := r.prepareSyncMarkdown(ctx, batch)
	if errors.Is(err, ErrTypedRow) || errors.Is(err, ErrForbidden) {
		return reply, &syncv1.ProtocolError{Status: 400, Code: "invalid_file_change"}
	}
	if err != nil {
		return reply, err
	}
	accounting, err := r.prepareSyncAccounting(ctx, batch)
	if err != nil {
		return reply, err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return reply, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.publishSyncPendingLocked(ctx, peer.Epoch); err != nil {
		return reply, syncPendingError(batch.RequestID, err)
	}
	if peer.Generation != "" {
		member, err := r.SyncMember(ctx, peer.DeviceID)
		if err != nil || member.Generation != peer.Generation {
			return reply, &syncv1.ProtocolError{Status: 403, Code: "device_revoked"}
		}
		if time.Now().UnixMilli() >= peer.Expires {
			return reply, &syncv1.ProtocolError{Status: 401, Code: "unauthenticated"}
		}
	}
	return r.commitSyncPush(ctx, peer, batch, hash, reply, markdown, accounting)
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

func (r *Root) commitSyncPush(ctx context.Context, peer syncv1.Peer, batch syncv1.Batch, hash string, reply syncv1.Receipt, markdown map[string]syncMarkdownEdit, accounting map[int]syncAccountingCheck) (syncv1.Receipt, error) {
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return reply, err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return reply, err
	}
	if prior, err := r.syncReceipt(ctx, tx, peer.DeviceID, batch.RequestID, hash); err != nil {
		return reply, err
	} else if prior != nil {
		tx.Rollback()
		if err = r.publishSyncPendingLocked(ctx, peer.Epoch); err != nil {
			return reply, syncPendingError(batch.RequestID, err)
		}
		return *prior, nil
	}
	units := make([]syncv1.CommittedUnit, 0, len(batch.Units))
	domains := make(map[string]bool)
	pendingFiles := false
	for index, unit := range batch.Units {
		if _, err = tx.ExecContext(ctx, "SAVEPOINT sync_unit"); err != nil {
			return reply, err
		}
		check, isLedger := accounting[index]
		if isLedger {
			err := r.verifySyncAccounting(ctx, tx, check, true)
			if errors.Is(err, ErrConflict) {
				reply.Results = append(reply.Results, syncv1.Result{State: "rejected", Code: "invalid_domain_change", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}})
				if _, err = tx.ExecContext(ctx, "RELEASE sync_unit"); err != nil {
					return reply, err
				}
				continue
			}
			if err != nil {
				return reply, err
			}
		}
		accepted, result, changed, hasFiles, err := r.mergeSyncUnit(ctx, tx, peer, unit, markdown)
		if err == nil && isLedger && result.State != "rejected" {
			err = r.verifySyncAccounting(ctx, tx, check, false)
			if errors.Is(err, ErrConflict) || errors.Is(err, sql.ErrNoRows) {
				result = syncv1.Result{State: "rejected", Code: "invalid_domain_change", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
				err = nil
			}
		}
		if err != nil {
			return reply, err
		}
		if result.State == "rejected" {
			if _, err = tx.ExecContext(ctx, "ROLLBACK TO sync_unit"); err != nil {
				return reply, err
			}
		} else if len(accepted.Changes) > 0 || accepted.WorkspaceClear != nil {
			units = append(units, accepted)
			maps.Copy(domains, changed)
			pendingFiles = pendingFiles || hasFiles
		}
		if _, err = tx.ExecContext(ctx, "RELEASE sync_unit"); err != nil {
			return reply, err
		}
		reply.Results = append(reply.Results, result)
	}
	if len(units) > 0 {
		if err := r.observeSyncStamps(ctx, tx, peer.Epoch, units); err != nil {
			return reply, err
		}
		if err := advanceQueryDomains(ctx, tx, domains); err != nil {
			return reply, err
		}
		sequence, err := r.appendSyncLog(ctx, tx, peer.Epoch, peer.DeviceID, batch.RequestID, units, !pendingFiles)
		if err != nil {
			return reply, err
		}
		reply.ServerSeq = &sequence
	}
	source, err := json.Marshal(reply)
	if err != nil {
		return reply, err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_receipts(writer_id,request_id,body_sha256,result,server_seq) VALUES(?,?,?,?,?)", peer.DeviceID, batch.RequestID, hash, source, reply.ServerSeq); err != nil {
		return reply, err
	}
	if err := r.commitSharedState(tx); err != nil {
		return reply, err
	}
	if err := r.publishSyncPendingLocked(ctx, peer.Epoch); err != nil {
		return reply, syncPendingError(batch.RequestID, err)
	}
	if reply.ServerSeq != nil && !pendingFiles {
		r.publishSyncState(ctx, syncv1.Entry{Seq: *reply.ServerSeq, WriterID: peer.DeviceID, RequestID: batch.RequestID, Units: units})
	}
	return reply, nil
}

func (r *Root) mergeSyncUnit(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, unit syncv1.Unit, markdown map[string]syncMarkdownEdit) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {

	if unit.FileResolution != nil {
		accepted, hasFiles, err := r.applyFileResolution(ctx, tx, peer.Epoch, *unit.FileResolution)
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
	changes := slices.Clone(unit.Changes)
	slices.SortStableFunc(changes, func(x, y syncv1.Change) int { return syncRowRank(x.Wire()) - syncRowRank(y.Wire()) })
	replacedVersions := make(map[string]bool)
	for _, change := range changes {
		if change.Wire() == "platform:managed-file-version" {
			var fileID string
			if json.Unmarshal(change.Fields["fileId"].Value, &fileID) == nil {
				_, replacedVersions[change.ID] = markdown[fileID]
			}
		}
	}
	for _, change := range changes {
		if replacedVersions[change.ID] && (change.Wire() == "platform:managed-file-version" || change.Wire() == "platform:entity-ownership") {
			continue
		}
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
		strong := strongSyncType(change.EntityKey)
		if change.Wire() == "tasks:task" {
			for _, name := range []string{"seriesId", "recurrencePhaseId", "occurrenceKey"} {
				field := change.Fields[name].Value
				if len(field) > 0 && string(field) != "null" {
					strong = true
				}
			}
			strong = strong || current != nil && syncRecurringTask(*current)
		}
		if strong && unit.Kind != "transaction" {
			return reject("transaction_required")
		}
		_, markdownBody := change.Fields["body"]
		rebasedTask := false
		if (strong || unit.Kind == "transaction") && current != nil && (change.BaseRevision == nil || *change.BaseRevision != current.Revision) && !markdownBody &&
			(change.Op != "delete" || change.Wire() == "platform:managed-file") {
			rebasedTask = !strong && unit.Rule == "tasks" && canRebaseTaskFields(*current, change)
			if !rebasedTask {
				return reject("stale_revision")
			}
		}
		known := func(name string) bool {
			return change.Wire() == "platform:managed-file" && name == "body" || slices.ContainsFunc(adapter.columns, func(column rowColumn) bool { return column.field == name })
		}
		next, outcome, err := syncv1.Merge(current, change, peer.DeviceID, time.Now(), known)
		if err != nil {
			return reject(err.Error())
		}
		if edit, exists := markdown[change.ID]; exists && change.Wire() == "platform:managed-file" {
			committed, branch, err := r.commitSyncMarkdown(ctx, tx, peer.Epoch, edit, change, current)
			if err != nil {
				return accepted, result, domains, false, err
			}
			accepted.Changes = append(accepted.Changes, committed...)
			domains["platform"] = true
			if branch != "" {
				result.State = "conflict"
				result.ConflictIDs = append(result.ConflictIDs, branch)
			} else {
				hasFiles = true
				if result.State != "conflict" {
					result.State = "merged"
				}
			}
			for _, change := range committed {
				version := syncv1.EntityVersion{EntityKey: change.EntityKey, Revision: change.Revision, Clocks: map[string]syncv1.Stamp{}}
				for name, field := range change.Fields {
					version.Clocks[name] = field.Clock
				}
				result.Entities = append(result.Entities, version)
			}
			continue
		}
		if outcome == "unchanged" {
			continue
		}
		if rebasedTask {
			if err := r.stampMergedTask(ctx, tx, peer.Epoch, *current, &next); err != nil {
				if errors.Is(err, ErrTypedRow) {
					return reject("invalid_domain_change")
				}
				return accepted, result, domains, false, err
			}
			outcome = "merged"
		}
		if change.Wire() == "platform:managed-file" && change.Op == "delete" {
			if err := syncFileDeletion(&next, unit); err != nil {
				return reject("invalid_domain_change")
			}
		}
		if err := r.installSyncEntity(ctx, tx, adapter, next, change.Op, peer); err != nil {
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
	if err := r.validateSyncUnit(ctx, tx, unit, accepted.Changes); err != nil {
		return reject("invalid_domain_change")
	}
	return accepted, result, domains, hasFiles, nil
}

func canRebaseTaskFields(current syncv1.Entity, change syncv1.Change) bool {
	if change.Wire() != "tasks:task" || change.Op != "upsert" || current.Deleted || change.BaseRevision == nil ||
		*change.BaseRevision > current.Revision || len(change.Blobs) != 0 {
		return false
	}
	changed := false
	for name, field := range change.Fields {
		switch name {
		case "revision", "updatedAt":
			continue
		case "title", "priorityKey", "priorityOrder":
			prior, found := current.Fields[name]
			if !found || field.Base == nil || *field.Base != prior.Clock {
				return false
			}
			changed = true
		default:
			return false
		}
	}
	return changed
}

func (r *Root) stampMergedTask(ctx context.Context, tx *sql.Tx, epoch string, previous syncv1.Entity, merged *syncv1.Entity) error {
	var revision int64
	if json.Unmarshal(previous.Fields["revision"].Value, &revision) != nil || revision < 1 || revision == math.MaxInt64 {
		return ErrTypedRow
	}
	units := []syncv1.CommittedUnit{{Changes: []syncv1.CommittedChange{{Entity: *merged}}}}
	if err := r.observeSyncStamps(ctx, tx, epoch, units); err != nil {
		return err
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return err
	}
	stamp := syncv1.Stamp{TimeStamp: clock, Writer: r.localDeviceID}
	merged.Fields["revision"] = syncv1.Field{Value: strconv.AppendInt(nil, revision+1, 10), Clock: stamp}
	merged.Fields["updatedAt"] = syncv1.Field{Value: strconv.AppendQuote(nil, formatSQLTime(int64(clock.Millis)/1000)), Clock: stamp}
	return nil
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

func syncRecurringTask(entity syncv1.Entity) bool {
	if entity.Wire() != "tasks:task" {
		return false
	}
	for _, name := range []string{"seriesId", "recurrencePhaseId", "occurrenceKey"} {
		if raw := entity.Fields[name].Value; len(raw) > 0 && string(raw) != "null" {
			return true
		}
	}
	return false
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
func strongSyncType(key syncv1.EntityKey) bool {
	switch key.Domain {
	case "accounting", "calendar":
		return true
	case "tasks":
		return key.Type == "series" || key.Type == "phase" || key.Type == "series-reminder"
	case "platform":
		switch key.Type {
		case "workspace", "workspace-panel", "user-preferences", "entity-ownership", "managed-file", "managed-file-version", "file-object":
			return true
		}
	}
	return false
}

func (r *Root) installSyncEntity(ctx context.Context, tx *sql.Tx, adapter sharedRowAdapter, entity syncv1.Entity, _ string, peer syncv1.Peer) error {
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
	var prior map[string]any
	if current != nil {
		prior = current.Payload()
	}
	row := make(map[string]any, len(adapter.columns))
	for _, column := range adapter.columns {
		value, set := prior[column.field]
		if field, ok := entity.Fields[column.field]; ok {
			decoder := json.NewDecoder(strings.NewReader(string(field.Value)))
			decoder.UseNumber()
			if err := decoder.Decode(&value); err != nil {
				return ErrTypedRow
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
		if current == nil {
			return adapter.plan.save(ctx, tx, row, nil)
		}
		revision, ok := wireInteger(prior["revision"])
		if !ok {
			return ErrTypedRow
		}
		return adapter.plan.save(ctx, tx, row, revision)
	}
	columns, values, updates := []string{}, []any{}, []string{}
	for _, column := range adapter.columns {
		name := quoteSQL(column.name)
		columns = append(columns, name)
		values = append(values, row[column.name])
		if column.name != adapter.primaryKey {
			updates = append(updates, name+"=excluded."+name)
		}
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO "+quoteSQL(adapter.table)+"("+strings.Join(columns, ",")+") VALUES("+strings.TrimSuffix(strings.Repeat("?,", len(columns)), ",")+") ON CONFLICT("+quoteSQL(adapter.primaryKey)+") DO UPDATE SET "+strings.Join(updates, ","), values...)
	return dataConstraint(err)
}

func (r *Root) validateSyncUnit(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, accepted []syncv1.CommittedChange) error {
	workspace := false
	for _, change := range unit.Changes {
		if change.Wire() == "platform:workspace" || change.Wire() == "platform:workspace-panel" {
			workspace = true
		}
	}
	for _, change := range accepted {
		if change.Domain == "tasks" && !change.Deleted {
			if err := r.validateSyncRecurrence(ctx, tx, change.Entity); err != nil {
				return err
			}
		}
		if change.Wire() == "platform:entity-ownership" {
			var domain, kind string
			if json.Unmarshal(change.Fields["ownerDomainKey"].Value, &domain) != nil || json.Unmarshal(change.Fields["entityTypeKey"].Value, &kind) != nil {
				return ErrTypedRow
			}
			row, err := r.captureJournalRow(ctx, tx, domain+":"+kind, change.ID)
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
		if owner == "calendar" && !change.Deleted {
			body, err := r.fileObjectBytes(&head.control)
			if err != nil {
				return err
			}
			if err := validateSyncCalendar(head.control, body); err != nil {
				return err
			}
		}
		if field, exists := change.Fields["body"]; exists {
			var ref syncv1.TextRef
			if owner != "notes" || head.control.Extension != "md" || syncv1.Decode(field.Value, &ref) != nil ||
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

func validateSyncCalendar(control fileControl, body []byte) error {
	if control.Extension != "json" || control.MIME == nil || *control.MIME != "application/json" || control.Size > 16<<10 {
		return ErrTypedRow
	}
	var event struct {
		EventID, Title, StartAt, EndAt string
		ReminderAt                     *string
	}
	if syncv1.Decode(body, &event) != nil || event.EventID != control.FileID || strings.TrimSpace(event.Title) == "" || len([]rune(event.Title)) > 160 {
		return ErrConflict
	}
	start, first := contract.ParseUTCTime(event.StartAt)
	end, last := contract.ParseUTCTime(event.EndAt)
	if first != nil || last != nil || len(event.StartAt) != 24 || len(event.EndAt) != 24 || !start.Before(end) {
		return ErrConflict
	}
	if event.ReminderAt != nil {
		reminder, err := contract.ParseUTCTime(*event.ReminderAt)
		if err != nil || len(*event.ReminderAt) != 24 || reminder.UnixMilli() < 0 {
			return ErrConflict
		}
	}
	return nil
}

func (r *Root) validateSyncRecurrence(ctx context.Context, tx *sql.Tx, entity syncv1.Entity) error {
	var seriesID, phaseID, occurrence string
	switch entity.Type {
	case "task":
		if json.Unmarshal(entity.Fields["seriesId"].Value, &seriesID) != nil ||
			json.Unmarshal(entity.Fields["recurrencePhaseId"].Value, &phaseID) != nil ||
			json.Unmarshal(entity.Fields["occurrenceKey"].Value, &occurrence) != nil {
			return ErrTypedRow
		}
		if seriesID == "" && phaseID == "" && occurrence == "" {
			return nil
		}
		if _, err := time.Parse("2006-01-02T15:04", occurrence); err != nil {
			return ErrConflict
		}
	case "series":
		seriesID = entity.ID
		if json.Unmarshal(entity.Fields["activeRecurrencePhaseId"].Value, &phaseID) != nil {
			return ErrTypedRow
		}
	default:
		return nil
	}
	if !contract.IsID(seriesID) || !contract.IsID(phaseID) {
		return ErrConflict
	}
	phase, err := r.captureJournalRow(ctx, tx, "tasks:phase", phaseID)
	if err != nil || phase == nil || phase.Operation() == "delete" || phase.Payload()["seriesId"] != seriesID {
		return errors.Join(ErrConflict, err)
	}
	return nil
}
