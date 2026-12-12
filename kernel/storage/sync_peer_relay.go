package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var ErrPeerRootNotEmpty = errors.New("peer_root_not_empty")

func (r *Root) CheckRelayRoot(ctx context.Context) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	if binding, err := r.ReadSyncBinding(ctx); err != nil {
		return err
	} else if binding != nil {
		return ErrConflict
	}
	peer, err := readPeerBinding(ctx, r.db["state"], r.spaceID)
	if err != nil {
		return err
	}
	if peer != nil {
		return ErrConflict
	}
	return r.checkEmptyPeerRoot(ctx, r.db["state"])
}

func (r *Root) checkEmptyPeerRoot(ctx context.Context, db stateReader) error {
	for wire, adapter := range r.sharedRows {
		if wire == "platform:schema-identity" {
			continue
		}
		var used bool
		if err := db.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM "+adapter.source()+")").Scan(&used); err != nil {
			return err
		}
		if used {
			return ErrPeerRootNotEmpty
		}
	}
	return nil
}

func (r *Root) RelayLocal(ctx context.Context, source []byte) ([]byte, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	device := "device:" + r.localDeviceID
	if source != nil {
		if contract.IsReadOnly(ctx) || len(source) > 65536 || !json.Valid(source) {
			return nil, ErrForbidden
		}
		_, err := r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'s3-relay',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", device, string(source), time.Now().Unix())
		return nil, err
	}
	var body string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='s3-relay'", device).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err == nil && (len(body) > 65536 || !json.Valid([]byte(body))) {
		err = ErrIncompatible
	}
	return []byte(body), err
}

func (r *Root) OpenRelaySpool(epoch string) (*os.Root, error) {
	if !contract.IsID(epoch) || r.closed.Load() {
		return nil, ErrForbidden
	}
	parent := "files/.platform/s3-relay"
	if err := r.ensureDirectory(parent); err != nil {
		return nil, err
	}
	name := parent + "/" + epoch
	if err := r.ensureDirectory(name); err != nil {
		return nil, err
	}
	return r.dir.OpenRoot(name)
}

func (r *Root) SignPeerMember(ctx context.Context, trust syncpeer.Trust, member syncpeer.Member, proof *account.Proof, now time.Time) (syncpeer.SignedMember, error) {
	if contract.IsReadOnly(ctx) || r.spaceID != trust.SpaceID {
		return syncpeer.SignedMember{}, ErrForbidden
	}
	return trust.SignMember(member, proof, now, func(source []byte) ([]byte, error) {
		return r.signSyncBytes(ctx, source)
	})
}

func (peer *PeerSync) Authorize(ctx context.Context, now time.Time) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	return peer.checkAccess(ctx, now)
}

func (peer *PeerSync) Member(ctx context.Context, device string) (syncpeer.SignedMember, error) {
	var record syncpeer.SignedMember
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "member", device, &record)
	if !found && err == nil {
		err = ErrNotFound
	}
	return record, err
}

func (peer *PeerSync) VerifyBatch(ctx context.Context, wire []byte, now time.Time) (syncpeer.SealedBatch, error) {
	batch, err := syncpeer.OpenBatch(wire, peer.binding.Trust.Scope, func(writer, stream string) (ed25519.PublicKey, error) {
		return peer.author(ctx, writer, stream)
	})
	if err != nil {
		return batch, err
	}
	return batch, batch.CheckClock(now)
}

func CheckpointBlobs(trust syncpeer.Trust, checkpoint syncpeer.Checkpoint, pages [][]byte, admin syncpeer.SignedMember) ([]syncv1.BlobRef, error) {
	if trust.VerifyMember(admin) != nil || admin.Revoked || checkpoint.Writer != admin.DeviceID || checkpoint.StreamID != admin.StreamID ||
		!bytes.Equal(admin.PublicKey, trust.Administrator) {
		return nil, syncpeer.ErrDenied
	}
	records, err := syncpeer.VerifyCheckpoint(checkpoint, pages, trust.Scope, admin.PublicKey)
	if err != nil {
		return nil, err
	}
	seen := map[syncv1.BlobRef]bool{}
	var refs []syncv1.BlobRef
	for _, record := range records {
		var row peerRow
		if syncv1.Decode(record, &row) != nil {
			return nil, syncpeer.ErrInvalid
		}
		var objects []syncv1.BlobRef
		switch {
		case row.Kind == "base":
			var entity syncv1.Entity
			if syncv1.Decode(row.Body, &entity) != nil || !entity.EntityKey.Valid() || row.Key != peerEntityKey(entity.EntityKey) {
				return nil, syncpeer.ErrInvalid
			}
			objects = entity.Blobs
		case strings.HasPrefix(row.Kind, "batch:"):
			var batch syncpeer.SealedBatch
			if syncv1.Decode(row.Body, &batch) != nil {
				return nil, syncpeer.ErrInvalid
			}
			objects = batch.Blobs
		}
		for _, ref := range objects {
			if !ref.Valid() {
				return nil, syncpeer.ErrInvalid
			}
			if !seen[ref] {
				refs = append(refs, ref)
				seen[ref] = true
			}
		}
	}
	return refs, nil
}

func (peer *PeerSync) HaveBlob(ctx context.Context, ref syncv1.BlobRef) (bool, error) {
	if !ref.Valid() {
		return false, syncpeer.ErrInvalid
	}
	location, err := peer.blobLocation(ctx, ref)
	if errors.Is(err, syncpeer.ErrWaiting) {
		return false, nil
	}
	if err == nil {
		err = verifyImmutableObject(peer.root.dir, location, int64(ref.Bytes), ref.SHA256, make([]byte, 64<<10))
	}
	return err == nil, err
}

func (peer *PeerSync) RelayState(ctx context.Context) (string, error) {
	var blocked, waiting bool
	query := "SELECT EXISTS(SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND ((type='decision' AND json_extract(body,'$.state')='needs_attention') OR (type='note' AND json_type(body,'$.conflict')='object') OR (type='head' AND json_extract(body,'$.paused')=1))), EXISTS(SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type IN ('waiting',?,?, 'publication'))"
	if err := peer.root.db["state"].QueryRowContext(ctx, query, peer.namespace(), peer.namespace(), peer.binding.draftKind(), peer.outboxKind()).Scan(&blocked, &waiting); err != nil {
		return "", err
	}
	if blocked {
		return "needs_attention", nil
	}
	if waiting {
		return "waiting", nil
	}
	return "relayed", nil
}

func (peer *PeerSync) ResolveNote(ctx context.Context, fileID, fingerprint, branchID, requestID string, now time.Time) error {
	if !contract.IsID(fileID) || !contract.IsID(requestID) || !syncv1.ValidDigest(branchID) {
		return syncpeer.ErrInvalid
	}
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	note, err := peer.Note(ctx, fileID)
	if err != nil {
		return err
	}
	if note.Conflict == nil || note.Conflict.Fingerprint != fingerprint || note.Body == nil {
		return ErrConflict
	}
	branches := note.Conflict.Branches
	index := slices.IndexFunc(branches, func(branch syncpeer.TextBranch) bool { return branch.ID == branchID })
	if index < 0 {
		return ErrConflict
	}
	var clock syncv1.TimeStamp
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		clock, err = peer.root.nextSyncClock(ctx, tx, peer.binding.Trust.ModeEpoch)
		return err
	}); err != nil {
		return err
	}
	change := syncv1.Change{EntityKey: syncv1.EntityKey{Domain: "platform", Type: "managed-file", ID: fileID},
		Op: "delete", Clock: &clock, Fields: map[string]syncv1.FieldChange{}}
	if branch := branches[index]; branch.Body != nil {
		body, err := syncv1.Encode(syncv1.TextRef{SHA256: branch.Body.SHA256, Bytes: branch.Body.Bytes, BaseSHA256: &note.Body.SHA256})
		if err != nil {
			return err
		}
		change.Op, change.Clock = "upsert", nil
		change.Fields["body"] = syncv1.FieldChange{Value: body, Clock: clock}
		change.Blobs = []syncv1.BlobRef{*branch.Body}
	}
	mutation := syncpeer.Mutation{RequestID: requestID,
		Unit: syncv1.Unit{Kind: "transaction", Rule: "notes", Changes: []syncv1.Change{change}},
		Text: map[string]syncpeer.TextEdit{fileID: {Parents: note.Heads, Base: note.Body, Resolves: fingerprint}}}
	_, err = peer.prepare(ctx, requestID, []syncpeer.Mutation{mutation}, now)
	return err
}
