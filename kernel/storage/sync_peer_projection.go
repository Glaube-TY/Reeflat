package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type peerProjection struct {
	key        string
	operations []syncpeer.Operation
	logical    syncpeer.Projection
	deferred   string
	files      []peerFile
	previous   map[syncv1.EntityKey]syncv1.Entity
}

func peerEntityKey(key syncv1.EntityKey) string { return key.Wire() + ":" + key.ID }

func (peer *PeerSync) blobLocation(ctx context.Context, ref syncv1.BlobRef) (string, error) {
	if !ref.Valid() {
		return "", syncpeer.ErrInvalid
	}
	location := syncBlobDirectory + "/durable/" + ref.SHA256
	info, err := peer.root.dir.Lstat(location)
	if err == nil {
		if !info.Mode().IsRegular() || info.Size() != int64(ref.Bytes) {
			return "", ErrExternal
		}
		return location, nil
	}
	if !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	var relative string
	var size int64
	err = peer.root.db["state"].QueryRowContext(ctx, "SELECT relative_path,size FROM file_objects WHERE content_hash=? ORDER BY object_id LIMIT 1", ref.SHA256).Scan(&relative, &size)
	if errors.Is(err, sql.ErrNoRows) {
		return "", syncpeer.ErrWaiting
	}
	if err != nil {
		return "", err
	}
	if size != int64(ref.Bytes) {
		return "", ErrExternal
	}
	return "files/" + relative, nil
}

func (peer *PeerSync) readBlob(ctx context.Context, ref syncv1.BlobRef) ([]byte, error) {
	location, err := peer.blobLocation(ctx, ref)
	if err != nil {
		return nil, err
	}
	body, err := peer.root.read(location, int64(ref.Bytes))
	if err != nil {
		return nil, err
	}
	if int64(len(body)) != int64(ref.Bytes) || digest(body) != ref.SHA256 {
		return nil, ErrExternal
	}
	return body, nil
}

func (peer *PeerSync) retainOutgoing(ctx context.Context, refs []syncv1.BlobRef) error {
	if len(refs) == 0 {
		return nil
	}
	r := peer.root
	parent := syncBlobDirectory + "/durable"
	if err := r.ensureDirectory(syncBlobDirectory); err != nil {
		return err
	}
	if err := r.ensureDirectory(parent); err != nil {
		return err
	}
	for _, ref := range refs {
		source, err := peer.blobLocation(ctx, ref)
		if err != nil {
			return err
		}
		target := parent + "/" + ref.SHA256
		if source != target {
			if err := r.copyVerifiedSyncBlob(ctx, target, source, ref); err != nil {
				return err
			}
		}
	}
	return nil
}

func (peer *PeerSync) ReadBlob(ctx context.Context, ref syncv1.BlobRef, now time.Time) (io.ReadCloser, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	var approved syncv1.BlobRef
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "blob", ref.SHA256, &approved)
	if err != nil {
		return nil, err
	}
	if !found || approved != ref {
		return nil, ErrNotFound
	}
	location, err := peer.blobLocation(ctx, ref)
	if err != nil {
		return nil, err
	}
	if err := peer.root.check(location, false); err != nil {
		return nil, err
	}
	return peer.root.dir.Open(location)
}

func (peer *PeerSync) PutBlob(ctx context.Context, ref syncv1.BlobRef, source io.Reader, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	if !ref.Valid() {
		return syncpeer.ErrInvalid
	}
	parent := syncBlobDirectory + "/durable"
	if _, err := peer.root.receiveSyncBlob(ctx, parent, parent+"/"+ref.SHA256, ref, source); err != nil {
		return err
	}
	return peer.retry(ctx)
}

func (peer *PeerSync) retry(ctx context.Context) error {
	waiting, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "waiting")
	if err != nil {
		return err
	}
	if len(waiting) == 0 {
		return peer.flush(ctx)
	}
	retry := make([]string, 0, len(waiting))
	for _, row := range waiting {
		retry = append(retry, row.Key)
	}
	generation := peer.root.StateGeneration()
	plans, err := peer.plan(ctx, nil, retry, nil)
	if err != nil {
		return err
	}
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		if peer.root.stateGeneration != generation {
			return ErrConflict
		}
		return peer.commitPlans(ctx, tx, peer.binding.Trust.ModeEpoch, plans)
	}); err != nil {
		return err
	}
	return peer.flush(ctx)
}

func (peer *PeerSync) project(ctx context.Context, group []syncpeer.Operation, basis *peerBasis) (peerProjection, error) {
	plan := peerProjection{operations: group, previous: map[syncv1.EntityKey]syncv1.Entity{}}
	if len(group) == 0 {
		return plan, ErrIncompatible
	}
	ids := make([]string, 0, len(group))
	keys := map[syncv1.EntityKey]bool{}
	for _, operation := range group {
		ids = append(ids, operation.ID())
		if clear := operation.Unit.WorkspaceClear; clear != nil {
			for _, panel := range clear.Panels {
				keys[syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}] = true
			}
		}
		for _, change := range operation.Unit.Changes {
			keys[change.EntityKey] = true
		}
	}
	slices.Sort(ids)
	plan.key = ids[0]
	var err error
	if basis == nil {
		basis, err = peer.loadBasis(ctx)
		if err != nil {
			return plan, err
		}
	}
	baseline, textRoots := basis.forOperations(group)
	plan.logical, err = syncpeer.Reduce(ctx, peer.binding.Trust.Scope, group, syncpeer.Rules{
		ReadBlob:   func(ref syncv1.BlobRef) ([]byte, error) { return peer.readBlob(ctx, ref) },
		HasBlob:    func(ref syncv1.BlobRef) error { _, err := peer.blobLocation(ctx, ref); return err },
		Accounting: func(rows map[syncv1.EntityKey]syncv1.Entity) error { return peer.checkLedger(ctx, rows) },
		Baseline:   baseline, TextRoots: textRoots,
	})
	if errors.Is(err, syncpeer.ErrWaiting) || errors.Is(err, syncv1.ErrMarkdownLimit) || errors.Is(err, context.DeadlineExceeded) {
		plan.deferred = syncpeer.ErrWaiting.Error()
		return plan, nil
	}
	if errors.Is(err, syncpeer.ErrInvalid) {
		plan.deferred = syncpeer.ErrInvalid.Error()
		return plan, nil
	}
	if err != nil {
		return plan, err
	}
	if slices.ContainsFunc(plan.logical.Decisions, func(result syncpeer.Decision) bool { return result.State == "waiting" }) {
		plan.deferred = syncpeer.ErrWaiting.Error()
		return plan, nil
	}
	for key := range keys {
		var state syncv1.Entity
		found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "entity", peerEntityKey(key), &state)
		if err != nil {
			return plan, err
		}
		if found {
			plan.previous[key] = state
		}
	}
	for _, key := range slices.SortedFunc(maps.Keys(keys), syncpeer.EntityOrder) {
		if key.Wire() != "platform:managed-file" {
			continue
		}
		optimistic, err := peer.pendingNote(ctx, key, group)
		if err != nil {
			return plan, err
		}
		if optimistic {
			continue
		}
		entity, exists := plan.logical.Entities[key]
		if !exists {
			entity, exists = plan.previous[key]
			entity.Deleted = true
			if !exists {
				for _, operation := range group {
					for _, change := range operation.Unit.Changes {
						if change.EntityKey != key {
							continue
						}
						owner := change.Fields["moduleKey"]
						if len(owner.Value) == 0 {
							continue
						}
						entity = syncv1.Entity{EntityKey: key, Deleted: true, Fields: map[string]syncv1.Field{"moduleKey": {Value: owner.Value, Clock: operation.Clock(operation.Writer)}}}
						exists = true
					}
				}
			}
		}
		if !exists {
			continue
		}
		file, err := peer.prepareFile(ctx, entity, plan.logical)
		if errors.Is(err, syncpeer.ErrWaiting) {
			plan.deferred = syncpeer.ErrWaiting.Error()
			return plan, nil
		}
		if errors.Is(err, syncpeer.ErrConstraint) {
			plan.deferred = syncpeer.ErrConstraint.Error()
			return plan, nil
		}
		if err != nil {
			return plan, err
		}
		if file != nil {
			plan.files = append(plan.files, *file)
		}
	}
	maps.DeleteFunc(plan.logical.Entities, func(key syncv1.EntityKey, row syncv1.Entity) bool { return !keys[key] })
	return plan, nil
}

func (peer *PeerSync) pendingNote(ctx context.Context, key syncv1.EntityKey, group []syncpeer.Operation) (bool, error) {
	var draft syncpeer.TextResult
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), peer.binding.draftNoteKind(), key.ID, &draft)
	if err != nil || !found {
		return false, err
	}
	if len(draft.Heads) != 1 {
		return false, ErrIncompatible
	}
	for _, op := range group {
		if _, ok := op.Text[key.ID]; !ok {
			continue
		}
		for _, change := range op.Unit.Changes {
			if change.EntityKey != key {
				continue
			}
			branch, err := syncpeer.Branch(peer.binding.Trust.Scope, op.Writer, op.Mutation, change)
			if err != nil {
				return false, err
			}
			if branch.ID == draft.Heads[0] {
				return false, nil
			}
		}
	}
	return true, nil
}

func peerEqualRows(a, b syncv1.Entity) bool {
	left, _ := json.Marshal(a)
	right, _ := json.Marshal(b)
	return bytes.Equal(left, right)
}

func peerFileRow(row syncv1.Entity) bool {
	switch row.Wire() {
	case "platform:managed-file", "platform:managed-file-version", "platform:file-object":
		return true
	case "platform:entity-ownership":
		switch string(row.Fields["entityTypeKey"].Value) {
		case "\"managed-file\"", "\"managed-file-version\"", "\"file-object\"":
			return true
		}
	}
	return false
}

func (peer *PeerSync) commitPlans(ctx context.Context, tx *sql.Tx, request string, plans []peerProjection) error {
	if len(plans) == 0 {
		return nil
	}
	r := peer.root
	namespace := peer.namespace()
	advanced := map[string]bool{}
	var changes []syncv1.CommittedChange
	for _, plan := range plans {
		for _, operation := range plan.operations {
			if err := peerRemove(ctx, tx, namespace, "waiting", operation.ID()); err != nil {
				return err
			}
		}
		if plan.deferred != "" {
			for _, op := range plan.operations {
				id := op.ID()
				var previous syncpeer.Decision
				found, err := peerGet(ctx, tx, namespace, "decision", id, &previous)
				if err != nil {
					return err
				}
				if found && previous.State != "waiting" {
					continue
				}
				state := "waiting"
				if plan.deferred == syncpeer.ErrInvalid.Error() || plan.deferred == syncpeer.ErrConstraint.Error() {
					state = "needs_attention"
				}
				if err := peerPut(ctx, tx, namespace, "decision", id, syncpeer.Decision{Operation: id, Writer: op.Writer, RequestID: op.RequestID, State: state, Code: plan.deferred}); err != nil {
					return err
				}
			}
			if err := peerPut(ctx, tx, namespace, "waiting", plan.key, true); err != nil {
				return err
			}
			continue
		}
		for _, decision := range plan.logical.Decisions {
			if err := peerPut(ctx, tx, namespace, "decision", decision.Operation, decision); err != nil {
				return err
			}
		}
		rows := plan.logical.Rows()
		slices.SortStableFunc(rows, func(a, b syncv1.Entity) int { return syncRowRank(a.Wire()) - syncRowRank(b.Wire()) })
		var validated []syncv1.CommittedChange
		for _, row := range rows {
			if peerEqualRows(row, plan.previous[row.EntityKey]) {
				continue
			}
			if err := peerPut(ctx, tx, namespace, "entity", peerEntityKey(row.EntityKey), row); err != nil {
				return err
			}
			if peerFileRow(row) {
				continue
			}
			adapter, ok := r.sharedRows[row.Wire()]
			if !ok || adapter.table == "shared_state_schema_identity" {
				return syncpeer.ErrInvalid
			}
			if err := r.installSyncEntity(ctx, tx, adapter, row, "upsert", syncv1.Peer{}); err != nil {
				return fmt.Errorf("peer projection %s: %w", row.Wire(), err)
			}
			if err := writeSyncEntity(ctx, tx, row); err != nil {
				return err
			}
			advanced[row.Domain] = true
			change := syncv1.CommittedChange{Entity: row, Op: "upsert"}
			changes = append(changes, change)
			validated = append(validated, change)
		}
		for key, old := range plan.previous {
			if _, ok := plan.logical.Entities[key]; ok {
				continue
			}
			if err := peerRemove(ctx, tx, namespace, "entity", peerEntityKey(key)); err != nil {
				return err
			}
			if peerFileRow(old) {
				continue
			}
			if old.Wire() == "platform:entity-ownership" {
				continue
			}
			adapter := r.sharedRows[key.Wire()]
			if slices.ContainsFunc(adapter.columns, func(column rowColumn) bool { return column.name == "deleted_at" }) {
				var stamp syncv1.Stamp
				for _, field := range old.Fields {
					if field.Clock.After(stamp) {
						stamp = field.Clock
					}
				}
				old.Deleted, old.Tombstone = true, &stamp
				if err := r.installSyncEntity(ctx, tx, adapter, old, "delete", syncv1.Peer{}); err != nil {
					return err
				}
				if err := writeSyncEntity(ctx, tx, old); err != nil {
					return err
				}
				advanced[old.Domain] = true
				changes = append(changes, syncv1.CommittedChange{Entity: old, Op: "delete"})
			}
		}
		for id, note := range plan.logical.Notes {
			if err := peerPut(ctx, tx, namespace, "note", id, note); err != nil {
				return err
			}
			if note.Body != nil {
				if err := peerPut(ctx, tx, namespace, "blob", note.Body.SHA256, *note.Body); err != nil {
					return err
				}
			}
		}
		for _, file := range plan.files {
			change, err := peer.applyFile(ctx, tx, file)
			if err != nil {
				return err
			}
			changes = append(changes, change)
			advanced["platform"] = true
		}
		var inputs []syncv1.Change
		for _, op := range plan.operations {
			inputs = append(inputs, op.Unit.Changes...)
		}
		if err := r.validateSyncUnit(ctx, tx, syncv1.Unit{Changes: inputs}, validated); err != nil {
			return fmt.Errorf("peer projection validation: %w", err)
		}
	}
	if len(changes) == 0 {
		return nil
	}
	if err := r.observeSyncStamps(ctx, tx, peer.binding.Trust.ModeEpoch, []syncv1.CommittedUnit{{Changes: changes}}); err != nil {
		return err
	}
	if err := advanceQueryDomains(ctx, tx, advanced); err != nil {
		return err
	}
	if slices.ContainsFunc(changes, func(change syncv1.CommittedChange) bool { return change.Wire() == "platform:managed-file" }) {
		if err := bumpFileQueryRevision(ctx, tx); err != nil {
			return err
		}
	}
	return peerPut(ctx, tx, namespace, "publication", request, syncv1.Entry{RequestID: request, Units: []syncv1.CommittedUnit{{Changes: changes}}})
}

func (peer *PeerSync) flush(ctx context.Context) error {
	r := peer.root
	pending, err := peerRows(ctx, r.db["state"], peer.namespace(), "publication")
	if err != nil {
		return err
	}
	for _, row := range pending {
		var entry syncv1.Entry
		if json.Unmarshal(row.Body, &entry) != nil {
			return ErrIncompatible
		}
		if err := r.beginSharedWrite(ctx); err != nil {
			return err
		}
		err = func() error {
			defer r.sharedWrites.Unlock()
			r.mu.Lock()
			defer r.mu.Unlock()
			if err := r.publishSyncFiles(ctx, entry.Units); err != nil {
				return err
			}
			tx, err := r.db["state"].BeginTx(ctx, nil)
			if err != nil {
				return err
			}
			defer tx.Rollback()
			if err := peerRemove(ctx, tx, peer.namespace(), "publication", row.Key); err != nil {
				return err
			}
			if err := r.commitSharedState(tx); err != nil {
				return err
			}
			r.publishSyncState(ctx, entry)
			return nil
		}()
		if err != nil {
			return err
		}
	}
	return nil
}

func (peer *PeerSync) Decision(ctx context.Context, writer, request string) (syncpeer.Decision, error) {
	var result syncpeer.Decision
	id := (syncpeer.Operation{Writer: writer, Mutation: syncpeer.Mutation{RequestID: request}}).ID()
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "decision", id, &result)
	if err == nil && !found {
		err = ErrNotFound
	}
	return result, err
}

func (peer *PeerSync) Note(ctx context.Context, fileID string) (syncpeer.TextResult, error) {
	var result syncpeer.TextResult
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "note", fileID, &result)
	if err == nil && !found {
		err = ErrNotFound
	}
	return result, err
}

func peerJSONField[T any](row syncv1.Entity, key string) (T, error) {
	var value T
	if json.Unmarshal(row.Fields[key].Value, &value) != nil {
		return value, syncpeer.ErrInvalid
	}
	return value, nil
}

func peerPathKind(path string) string { kind, _, _ := strings.Cut(path, "/"); return kind }
