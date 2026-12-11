package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"maps"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (peer *PeerSync) Checkpoint(ctx context.Context, pageSize int, now time.Time) (syncpeer.Checkpoint, [][]byte, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	if err := peer.drainDrafts(ctx, now); err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	if err := peer.flush(ctx); err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	heads, err := peer.Heads(ctx)
	if err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	for _, head := range heads {
		if head.Paused {
			return syncpeer.Checkpoint{}, nil, syncpeer.ErrFork
		}
	}
	waits, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "waiting")
	if err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	if len(waits) != 0 {
		return syncpeer.Checkpoint{}, nil, syncpeer.ErrWaiting
	}
	stored, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "")
	if err != nil {
		return syncpeer.Checkpoint{}, nil, err
	}
	var records []json.RawMessage
	for _, row := range stored {
		switch {
		case row.Kind == "author":
			if heads[row.Key].Sequence == 0 {
				continue
			}
		case row.Kind == "entity", row.Kind == "note", row.Kind == "decision", row.Kind == "base":
		case strings.HasPrefix(row.Kind, "batch:"):
			stream := strings.TrimPrefix(row.Kind, "batch:")
			if row.Key > peerSequence(heads[stream].Sequence) {
				continue
			}
		default:
			continue
		}
		raw, err := json.Marshal(row)
		if err != nil {
			return syncpeer.Checkpoint{}, nil, err
		}
		records = append(records, raw)
	}
	header := syncpeer.Checkpoint{Scope: peer.binding.Trust.Scope, Writer: peer.binding.Local.DeviceID, StreamID: peer.binding.Local.StreamID, Heads: sortedHeads(heads)}
	return syncpeer.SealCheckpoint(header, records, pageSize, func(source []byte) ([]byte, error) { return peer.root.signSyncBytes(ctx, source) })
}

func (peer *PeerSync) RestoreCheckpoint(ctx context.Context, checkpoint syncpeer.Checkpoint, pages [][]byte, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	public, err := peer.author(ctx, checkpoint.Writer, checkpoint.StreamID)
	if err != nil {
		return err
	}
	records, err := syncpeer.VerifyCheckpoint(checkpoint, pages, peer.binding.Trust.Scope, public)
	if err != nil {
		return err
	}
	heads, err := peer.Heads(ctx)
	if err != nil {
		return err
	}
	for stream, head := range heads {
		if head.Paused || head.Sequence > checkpoint.Heads[stream] {
			return ErrConflict
		}
	}
	for _, kind := range []string{peer.binding.draftKind(), peer.outboxKind(), "publication"} {
		items, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), kind)
		if err != nil {
			return err
		}
		if len(items) != 0 {
			return ErrConflict
		}
	}
	var snapshots []peerRow
	var mutations []syncpeer.Operation
	var batches []syncpeer.SealedBatch
	next := map[string]syncv1.Sequence{}
	expected := map[string]json.RawMessage{}
	baseRows := map[syncv1.EntityKey]syncv1.Entity{}
	verifiedBlobs := map[syncv1.BlobRef]bool{}
	digestBuffer := make([]byte, 64<<10)
	verifyBlobs := func(refs []syncv1.BlobRef) error {
		for _, ref := range refs {
			if verifiedBlobs[ref] {
				continue
			}
			location, err := peer.blobLocation(ctx, ref)
			if err != nil {
				return err
			}
			if err := peer.root.check(location, false); err != nil {
				return err
			}
			if err := verifyImmutableObject(peer.root.dir, location, int64(ref.Bytes), ref.SHA256, digestBuffer); err != nil {
				return err
			}
			verifiedBlobs[ref] = true
		}
		return nil
	}
	authors := map[string]syncpeer.SignedMember{}
	priorKey := ""
	for _, record := range records {
		var row peerRow
		if syncv1.Decode(record, &row) != nil {
			return syncpeer.ErrInvalid
		}
		key := row.Kind + "\x00" + row.Key
		if priorKey != "" && key <= priorKey {
			return syncpeer.ErrInvalid
		}
		priorKey = key
		switch {
		case row.Kind == "author":
			var author syncpeer.SignedMember
			if syncv1.Decode(row.Body, &author) != nil || author.StreamID != row.Key || author.Revoked ||
				peer.binding.Trust.VerifyMember(author) != nil || checkpoint.Heads[row.Key] == 0 {
				return syncpeer.ErrDenied
			}
			authors[row.Key] = author
		case row.Kind == "entity", row.Kind == "note", row.Kind == "decision":
			expected[key] = row.Body
		case row.Kind == "base":
			var entity syncv1.Entity
			if !bytes.Equal(public, peer.binding.Trust.Administrator) || syncv1.Decode(row.Body, &entity) != nil ||
				!entity.EntityKey.Valid() || row.Key != peerEntityKey(entity.EntityKey) || entity.Revision < 1 {
				return syncpeer.ErrInvalid
			}
			if err := verifyBlobs(entity.Blobs); err != nil {
				return err
			}
			baseRows[entity.EntityKey] = entity
		case strings.HasPrefix(row.Kind, "batch:"):
			batch, err := syncpeer.OpenBatch(row.Body, peer.binding.Trust.Scope, func(writer, stream string) (ed25519.PublicKey, error) {
				author, found := authors[stream]
				if !found || author.DeviceID != writer {
					return nil, syncpeer.ErrDenied
				}
				return author.PublicKey, nil
			})
			if err != nil {
				return err
			}
			if row.Kind != "batch:"+batch.StreamID || row.Key != peerSequence(batch.Seq) || batch.Seq != next[batch.StreamID]+1 || batch.Seq > checkpoint.Heads[batch.StreamID] {
				return syncpeer.ErrInvalid
			}
			next[batch.StreamID] = batch.Seq
			existing, found, err := peer.nextBatch(ctx, batch.StreamID, batch.Seq)
			if err != nil {
				return err
			}
			if found && !bytes.Equal(existing, row.Body) {
				return peer.pauseFork(ctx, heads[batch.StreamID], batch, row.Body)
			}
			if err := verifyBlobs(batch.Blobs); err != nil {
				return err
			}
			mutations = append(mutations, collectOperations(batch)...)
			snapshots = append(snapshots, row)
			batches = append(batches, batch)
		default:
			return syncpeer.ErrInvalid
		}
	}
	if !maps.Equal(next, checkpoint.Heads) {
		return syncpeer.ErrInvalid
	}
	base, err := buildPeerBasis(peer.binding.Trust.Scope, baseRows)
	if err != nil {
		return err
	}
	current, err := peer.loadBasis(ctx)
	if err != nil {
		return err
	}
	if len(current.rows) != 0 && current.digest != base.digest {
		return syncpeer.ErrFork
	}
	generation := peer.root.StateGeneration()
	plans, err := peer.plan(ctx, mutations, nil, base)
	if err != nil {
		return err
	}
	if err := compareCheckpointPlans(plans, expected, base); err != nil {
		return err
	}
	if len(base.rows) != 0 && len(current.rows) == 0 {
		if err := peer.installBasis(ctx, base, generation); err != nil {
			return err
		}
		generation = peer.root.StateGeneration()
	}
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		if peer.root.stateGeneration != generation {
			return ErrConflict
		}
		namespace := peer.namespace()
		for stream, author := range authors {
			var previous syncpeer.SignedMember
			found, err := peerGet(ctx, tx, namespace, "author", stream, &previous)
			if err != nil {
				return err
			}
			if found && !bytes.Equal(previous.Signature, author.Signature) {
				return syncpeer.ErrFork
			}
			if !found {
				if err := peerPut(ctx, tx, namespace, "author", stream, author); err != nil {
					return err
				}
			}
		}
		for index, row := range snapshots {
			if err := peerPut(ctx, tx, namespace, row.Kind, row.Key, row.Body); err != nil {
				return err
			}
			batch := batches[index]
			if err := peerPut(ctx, tx, namespace, "request:"+batch.StreamID, batch.RequestID, batch.Seq); err != nil {
				return err
			}
			for _, ref := range batch.Blobs {
				if err := peerPut(ctx, tx, namespace, "blob", ref.SHA256, ref); err != nil {
					return err
				}
			}
		}
		for stream, seq := range checkpoint.Heads {
			if err := peerPut(ctx, tx, namespace, "head", stream, PeerHead{Sequence: seq}); err != nil {
				return err
			}
		}
		if err := peer.storeMutations(ctx, tx, mutations); err != nil {
			return err
		}
		return peer.commitPlans(ctx, tx, checkpoint.ModeEpoch, plans)
	}); err != nil {
		return err
	}
	return peer.flush(ctx)
}

func compareCheckpointPlans(plans []peerProjection, expected map[string]json.RawMessage, base *peerBasis) error {
	compare := func(kind, key string, value any) error {
		index := kind + "\x00" + key
		raw, err := json.Marshal(value)
		if err != nil || !bytes.Equal(expected[index], raw) {
			return syncpeer.ErrInvalid
		}
		delete(expected, index)
		return nil
	}
	for _, plan := range plans {
		if plan.deferred != "" {
			return syncpeer.ErrWaiting
		}
		for _, row := range plan.logical.Rows() {
			if err := compare("entity", peerEntityKey(row.EntityKey), row); err != nil {
				return err
			}
		}
		for _, id := range slices.Sorted(maps.Keys(plan.logical.Notes)) {
			if err := compare("note", id, plan.logical.Notes[id]); err != nil {
				return err
			}
		}
		for _, decision := range plan.logical.Decisions {
			if err := compare("decision", decision.Operation, decision); err != nil {
				return err
			}
		}
	}
	for key, row := range base.rows {
		if _, found := expected["entity\x00"+peerEntityKey(key)]; found {
			if err := compare("entity", peerEntityKey(key), row); err != nil {
				return err
			}
		}
		if note, ok := base.notes[key]; ok {
			if _, found := expected["note\x00"+key.ID]; found {
				if err := compare("note", key.ID, syncpeer.TextResult{Body: note.Body, Heads: []string{note.ID}}); err != nil {
					return err
				}
			}
		}
	}
	if len(expected) != 0 {
		return syncpeer.ErrInvalid
	}
	return nil
}
