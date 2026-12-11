package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"maps"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type peerBasis struct {
	rows      map[syncv1.EntityKey]syncv1.Entity
	byID      map[string][]syncv1.Entity
	notes     map[syncv1.EntityKey]syncpeer.TextBranch
	ledger    []syncv1.Entity
	workbench []syncv1.Entity
	digest    string
}

func buildPeerBasis(scope syncpeer.Scope, rows map[syncv1.EntityKey]syncv1.Entity) (*peerBasis, error) {
	base := &peerBasis{rows: rows, byID: map[string][]syncv1.Entity{}, notes: map[syncv1.EntityKey]syncpeer.TextBranch{}}
	var record bytes.Buffer
	for _, key := range slices.SortedFunc(maps.Keys(rows), syncpeer.EntityOrder) {
		row := rows[key]
		source, err := json.Marshal(row)
		if err != nil {
			return nil, err
		}
		record.Write(source)
		record.WriteByte('\n')
		base.byID[row.ID] = append(base.byID[row.ID], row)
		for _, name := range []string{"fileId", "objectId", "workspaceId"} {
			var reference string
			if json.Unmarshal(row.Fields[name].Value, &reference) == nil && reference != row.ID && contract.IsID(reference) {
				base.byID[reference] = append(base.byID[reference], row)
			}
		}
		if row.Domain == "accounting" {
			base.ledger = append(base.ledger, row)
		}
		if row.Wire() == "platform:workspace" || row.Wire() == "platform:workspace-panel" {
			base.workbench = append(base.workbench, row)
		}
		if key.Wire() != "platform:managed-file" || row.Deleted {
			continue
		}
		if field, ok := row.Fields["body"]; ok {
			var text syncv1.TextRef
			if syncv1.Decode(field.Value, &text) != nil {
				return nil, ErrIncompatible
			}
			ref := syncv1.BlobRef{SHA256: text.SHA256, Bytes: text.Bytes}
			if !ref.Valid() {
				return nil, ErrIncompatible
			}
			seed, _ := json.Marshal([]any{"reeflat-peer-baseline-note", scope, key, ref})
			base.notes[key] = syncpeer.TextBranch{ID: syncpeer.Digest(seed), Body: &ref}
		}
	}
	base.digest = syncpeer.Digest(record.Bytes())
	return base, nil
}

func (peer *PeerSync) loadBasis(ctx context.Context) (*peerBasis, error) {
	if current := peer.basis.Load(); current != nil {
		return current, nil
	}
	records, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "base")
	if err != nil {
		return nil, err
	}
	rows := make(map[syncv1.EntityKey]syncv1.Entity, len(records))
	for _, record := range records {
		var row syncv1.Entity
		if syncv1.Decode(record.Body, &row) != nil || record.Key != peerEntityKey(row.EntityKey) {
			return nil, ErrIncompatible
		}
		rows[row.EntityKey] = row
	}
	base, err := buildPeerBasis(peer.binding.Trust.Scope, rows)
	if err == nil {
		peer.basis.CompareAndSwap(nil, base)
	}
	return base, err
}

func (base *peerBasis) forOperations(operations []syncpeer.Operation) (map[syncv1.EntityKey]syncv1.Entity, map[syncv1.EntityKey]syncpeer.TextBranch) {
	rows := map[syncv1.EntityKey]syncv1.Entity{}
	for _, operation := range operations {
		for _, id := range scopeKeys(operation) {
			entities := base.byID[id]
			switch id {
			case "accounting":
				entities = base.ledger
			case "workbench":
				entities = base.workbench
			}
			for _, row := range entities {
				rows[row.EntityKey] = row
				if row.Wire() == "platform:managed-file-version" {
					id, _ := peerJSONField[string](row, "objectId")
					key := syncv1.EntityKey{Domain: "platform", Type: "file-object", ID: id}
					if object, ok := base.rows[key]; ok {
						rows[key] = object
					}
				}
			}
		}
	}
	notes := map[syncv1.EntityKey]syncpeer.TextBranch{}
	for key := range rows {
		if branch, ok := base.notes[key]; ok {
			notes[key] = branch
		}
	}
	return rows, notes
}

func (r *Root) captureSyncSeed(ctx context.Context, tx *sql.Tx, epoch string) (map[syncv1.EntityKey]syncv1.Entity, error) {
	adapters, err := platformSharedAdapters(r.definition)
	if err != nil {
		return nil, err
	}
	records, err := captureSharedRows(ctx, tx, adapters)
	if err != nil {
		return nil, err
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return nil, err
	}
	writer := syncv1.Stamp{TimeStamp: clock, Writer: r.localDeviceID}
	rows := make(map[syncv1.EntityKey]syncv1.Entity, len(records))
	for _, record := range records {
		if record.EntityType() == "platform:schema-identity" {
			continue
		}
		domain, typ, _ := strings.Cut(record.EntityType(), ":")
		key := syncv1.EntityKey{Domain: domain, Type: typ, ID: record.EntityID()}
		payload := record.Payload()
		entity := syncv1.Entity{EntityKey: key, Revision: 1, Fields: make(map[string]syncv1.Field, len(payload))}
		if revision, ok := wireInteger(payload["revision"]); ok && revision > 0 {
			entity.Revision = syncv1.Sequence(revision)
		}
		for name, value := range payload {
			raw, err := contract.CanonicalJSON(value)
			if err != nil {
				return nil, err
			}
			entity.Fields[name] = syncv1.Field{Value: raw, Clock: writer}
		}
		if record.Operation() == "delete" {
			entity.Deleted, entity.Tombstone = true, &writer
			if text, ok := payload["deletedAt"].(string); ok {
				if deletedAt, err := parseSQLTime(text); err == nil {
					stamp := syncv1.Stamp{TimeStamp: syncv1.TimeStamp{Millis: syncv1.Sequence(deletedAt * 1000)}, Writer: r.localDeviceID}
					entity.Tombstone = &stamp
				}
			}
		}
		if key.Wire() == "platform:file-object" {
			hash, _ := payload["contentHash"].(string)
			size, _ := wireInteger(payload["size"])
			ref := syncv1.BlobRef{SHA256: hash, Bytes: syncv1.Sequence(size)}
			if !ref.Valid() {
				return nil, ErrIncompatible
			}
			entity.Blobs = []syncv1.BlobRef{ref}
		}
		if !entity.Deleted && key.Wire() == "platform:managed-file" && payload["moduleKey"] == "notes" && payload["fileExtension"] == "md" {
			file, err := r.managedFileRecord(ctx, tx, "notes", "f.file_id=? AND v.revision=f.revision", key.ID)
			if err != nil {
				return nil, err
			}
			ref := syncv1.BlobRef{SHA256: file.control.ContentHash, Bytes: syncv1.Sequence(file.control.Size)}
			body, err := syncv1.Encode(syncv1.TextRef{SHA256: ref.SHA256, Bytes: ref.Bytes})
			if err != nil || !ref.Valid() {
				return nil, ErrIncompatible
			}
			entity.Fields["body"] = syncv1.Field{Value: body, Clock: writer}
			entity.Blobs = []syncv1.BlobRef{ref}
		}
		rows[key] = entity
	}
	return rows, nil
}

func (r *Root) seedPeerMode(ctx context.Context, tx *sql.Tx, peer *PeerSync, proof syncpeer.OfflineProof) error {
	ns := peer.namespace()
	if _, err := tx.ExecContext(ctx, "DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=?", ns); err != nil {
		return err
	}
	rows, err := r.captureSyncSeed(ctx, tx, peer.binding.Trust.ModeEpoch)
	if err != nil {
		return err
	}
	base, err := buildPeerBasis(peer.binding.Trust.Scope, rows)
	if err != nil {
		return err
	}
	if err := peer.writeBasis(ctx, tx, base); err != nil {
		return err
	}
	if err := r.signModeBaseline(ctx, tx, peer.binding.Trust.ModeEpoch, base.digest); err != nil {
		return err
	}
	if err := peerPut(ctx, tx, peerBindingDomain, "space", r.spaceID, peer.binding); err != nil {
		return err
	}
	if err := peer.registerMember(ctx, tx, peer.binding.Local); err != nil {
		return err
	}
	return peerPut(ctx, tx, ns, "access", peer.binding.Local.DeviceID, proof)
}

func (peer *PeerSync) writeBasis(ctx context.Context, tx *sql.Tx, base *peerBasis) error {
	for key, row := range base.rows {
		id := peerEntityKey(key)
		if err := peerPut(ctx, tx, peer.namespace(), "base", id, row); err != nil {
			return err
		}
		if err := peerPut(ctx, tx, peer.namespace(), "entity", id, row); err != nil {
			return err
		}
		if err := writeSyncEntity(ctx, tx, row); err != nil {
			return err
		}
		for _, ref := range row.Blobs {
			if err := peerPut(ctx, tx, peer.namespace(), "blob", ref.SHA256, ref); err != nil {
				return err
			}
		}
		if note, ok := base.notes[key]; ok {
			if err := peerPut(ctx, tx, peer.namespace(), "note", key.ID, syncpeer.TextResult{Body: note.Body, Heads: []string{note.ID}}); err != nil {
				return err
			}
		}
	}
	return nil
}

func (peer *PeerSync) installBasis(ctx context.Context, base *peerBasis, generation uint64) error {
	current, err := peer.loadBasis(ctx)
	if err != nil {
		return err
	}
	if len(current.rows) > 0 {
		if current.digest != base.digest {
			return syncpeer.ErrFork
		}
		return nil
	}
	r := peer.root
	rows := make([]syncv1.Entity, 0, len(base.rows))
	for _, row := range base.rows {
		rows = append(rows, row)
	}
	slices.SortStableFunc(rows, func(a, b syncv1.Entity) int {
		if rank := syncRowRank(a.Wire()) - syncRowRank(b.Wire()); rank != 0 {
			return rank
		}
		return syncpeer.EntityOrder(a.EntityKey, b.EntityKey)
	})
	unit := syncv1.CommittedUnit{Kind: "transaction", Rule: "baseline"}
	for _, row := range rows {
		unit.Changes = append(unit.Changes, syncv1.CommittedChange{Entity: row, Op: "upsert"})
	}
	epoch := peer.binding.Trust.ModeEpoch
	if err := r.stageSyncCommitted(ctx, epoch, []syncv1.CommittedUnit{unit}); err != nil {
		return err
	}
	err = peer.commit(ctx, func(tx *sql.Tx) error {
		if r.stateGeneration != generation {
			return ErrConflict
		}
		advanced := map[string]bool{}
		if err := r.installCommittedSyncUnit(ctx, tx, epoch, 0, unit, advanced); err != nil {
			return err
		}
		if err := peer.writeBasis(ctx, tx, base); err != nil {
			return err
		}
		if err := r.observeSyncStamps(ctx, tx, epoch, []syncv1.CommittedUnit{unit}); err != nil {
			return err
		}
		if err := advanceQueryDomains(ctx, tx, advanced); err != nil {
			return err
		}
		return peerPut(ctx, tx, peer.namespace(), "publication", epoch, syncv1.Entry{RequestID: epoch, Units: []syncv1.CommittedUnit{unit}})
	})
	if err != nil {
		return err
	}
	peer.basis.Store(base)
	return peer.flush(ctx)
}
