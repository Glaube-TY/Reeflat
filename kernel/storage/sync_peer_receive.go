package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (peer *PeerSync) Prepare(ctx context.Context, request string, units []syncpeer.Mutation, now time.Time) ([]byte, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	return peer.prepare(ctx, request, units, now)
}

func (peer *PeerSync) prepare(ctx context.Context, request string, units []syncpeer.Mutation, now time.Time) ([]byte, error) {
	stream, writer := peer.binding.Local.StreamID, peer.binding.Local.DeviceID
	var prior syncv1.Sequence
	if found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "request:"+stream, request, &prior); err != nil || found {
		if err != nil {
			return nil, err
		}
		wire, found, err := peer.nextBatch(ctx, stream, prior)
		if err != nil {
			return nil, err
		}
		if !found || !peerSameOperations(wire, units) {
			return nil, syncpeer.ErrFork
		}
		return wire, nil
	}
	heads, err := peer.Heads(ctx)
	if err != nil {
		return nil, err
	}
	if heads[stream].Paused {
		return nil, syncpeer.ErrFork
	}
	refs, err := syncpeer.BatchReferences(units)
	if err != nil {
		return nil, err
	}
	if err := peer.retainOutgoing(ctx, refs); err != nil {
		return nil, err
	}
	batch := syncpeer.Batch{Scope: peer.binding.Trust.Scope, StreamID: stream, Writer: writer, Seq: heads[stream].Sequence + 1,
		RequestID: request, ObservedHeads: sortedHeads(heads), Units: units, Blobs: refs}
	wire, err := syncpeer.Seal(batch, func(source []byte) ([]byte, error) { return peer.root.signSyncBytes(ctx, source) })
	if err != nil {
		return nil, err
	}
	if err := peer.receive(ctx, wire, now, true); err != nil {
		return nil, err
	}
	return wire, nil
}

func (peer *PeerSync) Batch(ctx context.Context, stream string, seq syncv1.Sequence, now time.Time) ([]byte, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	var head PeerHead
	_, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "head", stream, &head)
	if err != nil {
		return nil, err
	}
	if head.Paused || seq < 1 || seq > head.Sequence {
		return nil, syncpeer.ErrWaiting
	}
	wire, found, err := peer.nextBatch(ctx, stream, seq)
	if err != nil {
		return nil, err
	}
	if !found {
		return nil, ErrNotFound
	}
	return wire, nil
}

func (peer *PeerSync) Receive(ctx context.Context, wire []byte, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	if err := peer.flush(ctx); err != nil {
		return err
	}
	if err := peer.drainDrafts(ctx, now); err != nil {
		return err
	}
	if err := peer.receive(ctx, wire, now, false); err != nil {
		return err
	}
	var batch syncpeer.SealedBatch
	if json.Unmarshal(wire, &batch) != nil {
		return ErrIncompatible
	}
	for {
		var head PeerHead
		_, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "head", batch.StreamID, &head)
		if err != nil {
			return err
		}
		next, found, err := peer.nextBatch(ctx, batch.StreamID, head.Sequence+1)
		if err != nil || !found {
			return err
		}
		if err := peer.receive(ctx, next, now, false); err != nil {
			return err
		}
	}
}

func (peer *PeerSync) receive(ctx context.Context, wire []byte, now time.Time, local bool) error {
	sealed, err := syncpeer.OpenBatch(wire, peer.binding.Trust.Scope, func(writer, stream string) (ed25519.PublicKey, error) {
		return peer.author(ctx, writer, stream)
	})
	if err != nil {
		return err
	}
	stream := sealed.StreamID
	var head PeerHead
	_, err = peerGet(ctx, peer.root.db["state"], peer.namespace(), "head", stream, &head)
	if err != nil {
		return err
	}
	if head.Paused {
		return syncpeer.ErrFork
	}
	prior, found, err := peer.nextBatch(ctx, stream, sealed.Seq)
	if err != nil {
		return err
	}
	if found && !bytes.Equal(prior, wire) {
		return peer.pauseFork(ctx, head, sealed, wire)
	}
	if found && sealed.Seq <= head.Sequence {
		return nil
	}
	var requestSequence syncv1.Sequence
	if exists, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "request:"+stream, sealed.RequestID, &requestSequence); err != nil {
		return err
	} else if exists && requestSequence != sealed.Seq {
		return peer.pauseFork(ctx, head, sealed, wire)
	}
	if err := sealed.CheckClock(now); err != nil {
		return err
	}
	var mutations []syncpeer.Operation
	advanced := head
	for count, sequence := 0, head.Sequence+1; count < syncv1.MaxChanges && sequence > 0; count, sequence = count+1, sequence+1 {
		if sequence == sealed.Seq {
			mutations = append(mutations, collectOperations(sealed)...)
		} else {
			source, exists, err := peer.nextBatch(ctx, stream, sequence)
			if err != nil {
				return err
			}
			if !exists {
				break
			}
			var prior syncpeer.SealedBatch
			if json.Unmarshal(source, &prior) != nil {
				return ErrIncompatible
			}
			mutations = append(mutations, collectOperations(prior)...)
		}
		advanced.Sequence = sequence
	}
	var plans []peerProjection
	generation := peer.root.StateGeneration()
	if len(mutations) > 0 {
		plans, err = peer.plan(ctx, mutations, nil, nil)
		if errors.Is(err, syncpeer.ErrFork) {
			return peer.pauseFork(ctx, head, sealed, wire)
		}
		if err != nil {
			return err
		}
	}
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		if peer.root.stateGeneration != generation {
			return ErrConflict
		}
		namespace := peer.namespace()
		if !found {
			if err := peerPut(ctx, tx, namespace, "batch:"+stream, peerSequence(sealed.Seq), json.RawMessage(wire)); err != nil {
				return err
			}
			if err := peerPut(ctx, tx, namespace, "request:"+stream, sealed.RequestID, sealed.Seq); err != nil {
				return err
			}
			for _, ref := range sealed.Blobs {
				if err := peerPut(ctx, tx, namespace, "blob", ref.SHA256, ref); err != nil {
					return err
				}
			}
		}
		if err := peerPut(ctx, tx, namespace, "head", stream, advanced); err != nil {
			return err
		}
		if local {
			if err := peerPut(ctx, tx, namespace, peer.outboxKind(), peerSequence(sealed.Seq), sealed.Digest); err != nil {
				return err
			}
			if err := peer.retirePeerDrafts(ctx, tx, sealed.Units); err != nil {
				return err
			}
		}
		if err := peer.storeMutations(ctx, tx, mutations); err != nil {
			return err
		}
		return peer.commitPlans(ctx, tx, sealed.RequestID, plans)
	}); err != nil {
		return err
	}
	return peer.flush(ctx)
}

func (peer *PeerSync) pauseFork(ctx context.Context, head PeerHead, batch syncpeer.SealedBatch, wire []byte) error {
	head.Paused = true
	head.State = "needs_attention"
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		if err := peerPut(ctx, tx, peer.namespace(), "fork:"+batch.StreamID, peerSequence(batch.Seq)+":"+batch.Digest, json.RawMessage(wire)); err != nil {
			return err
		}
		return peerPut(ctx, tx, peer.namespace(), "head", batch.StreamID, head)
	}); err != nil {
		return err
	}
	return syncpeer.ErrFork
}

func (peer *PeerSync) Pending(ctx context.Context, now time.Time) ([][]byte, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	if err := peer.flush(ctx); err != nil {
		return nil, err
	}
	if err := peer.drainDrafts(ctx, now); err != nil && !errors.Is(err, syncpeer.ErrWaiting) {
		return nil, err
	}
	stream := peer.binding.Local.StreamID
	var head PeerHead
	_, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "head", stream, &head)
	if err != nil {
		return nil, err
	}
	if head.Paused {
		return nil, syncpeer.ErrFork
	}
	rows, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), peer.outboxKind())
	if err != nil {
		return nil, err
	}
	var result [][]byte
	for _, row := range rows {
		if len(result) >= syncv1.MaxChanges {
			break
		}
		source, err := peer.readBatchKey(ctx, stream, row.Key)
		if err != nil {
			return nil, err
		}
		result = append(result, source)
	}
	return result, nil
}

func (peer *PeerSync) readBatchKey(ctx context.Context, stream, key string) ([]byte, error) {
	var raw json.RawMessage
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "batch:"+stream, key, &raw)
	if err == nil && !found {
		err = ErrNotFound
	}
	return raw, err
}

func (peer *PeerSync) ConfirmPublished(ctx context.Context, seq syncv1.Sequence, digest string, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	stream := peer.binding.Local.StreamID
	key := peerSequence(seq)
	source, err := peer.readBatchKey(ctx, stream, key)
	if err != nil {
		return err
	}
	var batch syncpeer.SealedBatch
	if json.Unmarshal(source, &batch) != nil || batch.Digest != digest {
		return syncpeer.ErrFork
	}
	return peer.commit(ctx, func(tx *sql.Tx) error { return peerRemove(ctx, tx, peer.namespace(), peer.outboxKind(), key) })
}

func scopeKeys(op syncpeer.Operation) []string {
	keys := []string{}
	if op.Unit.Rule == "accounting" {
		keys = append(keys, "accounting")
	}
	if clear := op.Unit.WorkspaceClear; clear != nil {
		keys = append(keys, "workbench", clear.WorkspaceID)
		for _, panel := range clear.Panels {
			keys = append(keys, panel.PanelID)
		}
	}
	for _, change := range op.Unit.Changes {
		keys = append(keys, change.ID)
		if change.Wire() == "platform:workspace" || change.Wire() == "platform:workspace-panel" {
			keys = append(keys, "workbench")
		}
		for _, name := range []string{"workspaceId", "seriesId", "recurrencePhaseId", "activeRecurrencePhaseId", "fileId", "objectId", "scheduleId"} {
			if field, exists := change.Fields[name]; exists {
				var id string
				if json.Unmarshal(field.Value, &id) == nil && contract.IsID(id) {
					keys = append(keys, id)
				}
			}
		}
	}
	return uniquePeerKeys(keys)
}

func (peer *PeerSync) storeMutations(ctx context.Context, tx *sql.Tx, operations []syncpeer.Operation) error {
	namespace := peer.namespace()
	for _, operation := range operations {
		id := operation.ID()
		if err := peerPut(ctx, tx, namespace, "mutation", id, operation); err != nil {
			return err
		}
		for _, key := range scopeKeys(operation) {
			if err := peerPut(ctx, tx, namespace, "link:"+key, id, true); err != nil {
				return err
			}
		}
	}
	return nil
}

func (peer *PeerSync) operation(ctx context.Context, id string) (syncpeer.Operation, error) {
	var operation syncpeer.Operation
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "mutation", id, &operation)
	if err == nil && !found {
		err = ErrIncompatible
	}
	return operation, err
}

func (peer *PeerSync) neighbors(ctx context.Context, keys []string) ([]string, error) {
	types := make([]string, len(keys))
	for index, key := range keys {
		types[index] = "link:" + key
	}
	raw, _ := json.Marshal(types)
	rows, err := peer.root.db["state"].QueryContext(ctx, "SELECT DISTINCT entity_id FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type IN (SELECT value FROM json_each(?))", peer.namespace(), string(raw))
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var ids []string
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			return nil, err
		}
		ids = append(ids, id)
	}
	return ids, rows.Err()
}

func (peer *PeerSync) plan(ctx context.Context, operations []syncpeer.Operation, retry []string, basis *peerBasis) ([]peerProjection, error) {
	pending := map[string]syncpeer.Operation{}
	links := map[string][]string{}
	for _, operation := range operations {
		id := operation.ID()
		var prior syncpeer.Operation
		found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "mutation", id, &prior)
		if err != nil {
			return nil, err
		}
		if duplicate, exists := pending[id]; exists {
			found, prior = true, duplicate
		}
		if found {
			saved, _ := json.Marshal(prior)
			incoming, _ := json.Marshal(operation)
			if !bytes.Equal(saved, incoming) {
				return nil, syncpeer.ErrFork
			}
		}
		pending[id] = operation
		for _, key := range scopeKeys(operation) {
			links[key] = append(links[key], id)
		}
	}
	search := uniquePeerKeys(append(slices.Collect(maps.Keys(pending)), retry...))
	seen := map[string]bool{}
	var result []peerProjection
	for _, start := range search {
		if seen[start] {
			continue
		}
		queue := []string{start}
		keysSeen := map[string]bool{}
		var group []syncpeer.Operation
		for len(queue) > 0 {
			var keys []string
			for _, id := range queue {
				if seen[id] {
					continue
				}
				seen[id] = true
				op, found := pending[id]
				if !found {
					var err error
					op, err = peer.operation(ctx, id)
					if err != nil {
						return nil, err
					}
				}
				group = append(group, op)
				for _, key := range scopeKeys(op) {
					if !keysSeen[key] {
						keys = append(keys, key)
						keysSeen[key] = true
					}
				}
			}
			if len(keys) == 0 {
				break
			}
			var err error
			queue, err = peer.neighbors(ctx, keys)
			if err != nil {
				return nil, err
			}
			for _, key := range keys {
				queue = append(queue, links[key]...)
			}
		}
		plan, err := peer.project(ctx, group, basis)
		if err != nil {
			return nil, err
		}
		result = append(result, plan)
	}
	return result, nil
}
