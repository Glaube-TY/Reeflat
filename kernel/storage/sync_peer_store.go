package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type peerBinding struct {
	Trust syncpeer.Trust        `json:"trust"`
	Local syncpeer.SignedMember `json:"local"`
}

type PeerSync struct {
	root    *Root
	binding peerBinding
	basis   atomic.Pointer[peerBasis]
}

type peerRow struct {
	Kind string          `json:"kind"`
	Key  string          `json:"key"`
	Body json.RawMessage `json:"body"`
}

const peerBindingDomain = "peer:binding"

// SetEntitlementAuthority is trusted host wiring, not a property of an invite.
func (r *Root) SetEntitlementAuthority(client *account.Client) { r.entitlementAuthority.Store(client) }
func (r *Root) withEntitlementAuthority(trust syncpeer.Trust) syncpeer.Trust {
	return trust.WithEntitlementAuthority(r.entitlementAuthority.Load())
}

func peerGet(ctx context.Context, db stateReader, scope, kind, key string, result any) (bool, error) {
	var body []byte
	err := db.QueryRowContext(ctx, "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type=? AND entity_id=?", scope, kind, key).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if err := json.Unmarshal(body, result); err != nil {
		return false, errors.Join(ErrIncompatible, err)
	}
	return true, nil
}

func peerPut(ctx context.Context, tx *sql.Tx, scope, kind, key string, value any) error {
	body, err := json.Marshal(value)
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,?,?,?) ON CONFLICT(checkpoint_seq,domain,type,entity_id) DO UPDATE SET body=excluded.body", scope, kind, key, body)
	return err
}

func peerRemove(ctx context.Context, tx *sql.Tx, scope, kind, key string) error {
	_, err := tx.ExecContext(ctx, "DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type=? AND entity_id=?", scope, kind, key)
	return err
}

func peerRows(ctx context.Context, db stateReader, scope, kind string) ([]peerRow, error) {
	rows, err := db.QueryContext(ctx, "SELECT type,entity_id,body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND (?='' OR type=?) ORDER BY type,entity_id", scope, kind, kind)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var result []peerRow
	for rows.Next() {
		var row peerRow
		if err := rows.Scan(&row.Kind, &row.Key, &row.Body); err != nil {
			return nil, err
		}
		result = append(result, row)
	}
	return result, rows.Err()
}

func readPeerBinding(ctx context.Context, db stateReader, space string) (*peerBinding, error) {
	var binding peerBinding
	found, err := peerGet(ctx, db, peerBindingDomain, "space", space, &binding)
	if !found || err != nil {
		return nil, err
	}
	if binding.Trust.VerifyMember(binding.Local) != nil {
		return nil, ErrIncompatible
	}
	return &binding, nil
}

func (peer *PeerSync) namespace() string { return "peer:" + peer.binding.Trust.ModeEpoch }

func (r *Root) OpenPeerSync(ctx context.Context, trust syncpeer.Trust, local syncpeer.SignedMember, proof *account.Proof, now time.Time) (*PeerSync, error) {
	if !trust.Current() {
		return nil, syncpeer.ErrProtocol
	}
	if r.recoveryOffline {
		return nil, ErrForbidden
	}
	if r.syncSwitch.Load() != nil {
		return nil, ErrSyncSwitchPending
	}
	if local.DeviceID != r.localDeviceID || local.Revoked || trust.VerifyMember(local) != nil ||
		trust.SpaceID != r.spaceID && bytes.Equal(trust.Administrator, local.PublicKey) {
		return nil, ErrForbidden
	}
	identity, err := r.readLocalSyncMaterial(ctx, r.db["core"])
	if err != nil || identity == nil || !bytes.Equal(identity.public, local.PublicKey) {
		return nil, errors.Join(ErrForbidden, err)
	}
	trust = r.withEntitlementAuthority(trust)
	binding := peerBinding{Trust: trust, Local: local}
	peer := &PeerSync{root: r, binding: binding}
	var offline syncpeer.OfflineProof
	if proof != nil {
		offline, err = trust.Refresh(local.DeviceID, offline, proof, nil, now)
		if err != nil {
			return nil, err
		}
	}
	err = peer.commit(ctx, func(tx *sql.Tx) error {
		if r.syncSwitch.Load() != nil {
			return ErrSyncSwitchPending
		}
		hub, err := r.ReadSyncBinding(ctx)
		if err != nil {
			return err
		}
		if hub != nil {
			return ErrConflict
		}
		prior, err := readPeerBinding(ctx, tx, r.spaceID)
		if err != nil {
			return err
		}
		if prior != nil {
			former, _ := json.Marshal(prior)
			current, _ := json.Marshal(binding)
			if bytes.Equal(former, current) {
				return nil
			}
			trustBefore, _ := json.Marshal(prior.Trust)
			trustNow, _ := json.Marshal(trust)
			if proof == nil || !bytes.Equal(trustBefore, trustNow) || prior.Local.StreamID == local.StreamID {
				return ErrConflict
			}
			var previous syncpeer.SignedMember
			_, err := peerGet(ctx, tx, peer.namespace(), "member", local.DeviceID, &previous)
			if err != nil {
				return err
			}
			if !syncpeer.ValidMemberUpdate(previous, local) {
				return ErrConflict
			}
			if err := peer.registerMember(ctx, tx, local); err != nil {
				return err
			}
			if err := peerPut(ctx, tx, peerBindingDomain, "space", r.spaceID, binding); err != nil {
				return err
			}
			return peerPut(ctx, tx, peer.namespace(), "access", local.DeviceID, offline)
		}
		if proof == nil {
			return syncpeer.ErrEntitlement
		}
		if err := r.checkEmptyPeerRoot(ctx, tx); err != nil {
			return err
		}
		if err := peerPut(ctx, tx, peerBindingDomain, "space", r.spaceID, binding); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO sync_cursor(space_id,epoch) VALUES(?,?)", r.spaceID, trust.ModeEpoch); err != nil {
			return err
		}
		if err := peer.registerMember(ctx, tx, local); err != nil {
			return err
		}
		return peerPut(ctx, tx, peer.namespace(), "access", local.DeviceID, offline)
	})
	if err != nil {
		return nil, err
	}
	if proof != nil {
		if err := peer.RefreshEntitlement(ctx, proof, nil, now); err != nil {
			return nil, err
		}
	}
	return peer, nil
}

func (peer *PeerSync) commit(ctx context.Context, write func(*sql.Tx) error) error {
	r := peer.root
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	finishPlans := r.stageRecordPlans()
	if err := write(tx); err != nil {
		finishPlans(false)
		return err
	}
	err = r.commitSharedState(tx)
	finishPlans(err == nil)
	return err
}

func (peer *PeerSync) member(ctx context.Context, device string) (syncpeer.SignedMember, error) {
	var record syncpeer.SignedMember
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "member", device, &record)
	if err != nil {
		return record, err
	}
	if !found || peer.binding.Trust.VerifyMember(record) != nil {
		return record, syncpeer.ErrDenied
	}
	return record, nil
}

func (peer *PeerSync) SetMember(ctx context.Context, record syncpeer.SignedMember, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.binding.Trust.VerifyMember(record); err != nil {
		return err
	}
	if !record.Revoked {
		if err := peer.checkAccess(ctx, now); err != nil {
			return err
		}
	}
	return peer.commit(ctx, func(tx *sql.Tx) error {
		var previous syncpeer.SignedMember
		_, err := peerGet(ctx, tx, peer.namespace(), "member", record.DeviceID, &previous)
		if err != nil {
			return err
		}
		if !syncpeer.ValidMemberUpdate(previous, record) {
			return syncpeer.ErrDenied
		}
		return peer.registerMember(ctx, tx, record)
	})
}

func (peer *PeerSync) registerMember(ctx context.Context, tx *sql.Tx, record syncpeer.SignedMember) error {
	var author syncpeer.SignedMember
	found, err := peerGet(ctx, tx, peer.namespace(), "author", record.StreamID, &author)
	if err != nil {
		return err
	}
	if found && (author.DeviceID != record.DeviceID || author.Generation != record.Generation || !bytes.Equal(author.PublicKey, record.PublicKey)) {
		return syncpeer.ErrDenied
	}
	if !found {
		if record.Revoked {
			return syncpeer.ErrDenied
		}
		if err := peerPut(ctx, tx, peer.namespace(), "author", record.StreamID, record); err != nil {
			return err
		}
	}
	return peerPut(ctx, tx, peer.namespace(), "member", record.DeviceID, record)
}

func (peer *PeerSync) outboxKind() string     { return "outbox:" + peer.binding.Local.StreamID }
func (binding peerBinding) draftKind() string { return "draft:" + binding.Local.StreamID }

func (peer *PeerSync) checkAccess(ctx context.Context, now time.Time) error {
	if !peer.binding.Trust.Current() {
		return syncpeer.ErrProtocol
	}
	current, err := readPeerBinding(ctx, peer.root.db["state"], peer.root.spaceID)
	if err != nil || peer.root.syncSwitch.Load() != nil || current == nil || current.Trust.ModeEpoch != peer.binding.Trust.ModeEpoch || current.Local.StreamID != peer.binding.Local.StreamID {
		return errors.Join(syncpeer.ErrDenied, err)
	}
	device := peer.binding.Local.DeviceID
	member, err := peer.member(ctx, device)
	if err != nil {
		return err
	}
	if member.Revoked || member.StreamID != peer.binding.Local.StreamID {
		return syncpeer.ErrDenied
	}
	var proof syncpeer.OfflineProof
	_, err = peerGet(ctx, peer.root.db["state"], peer.namespace(), "access", device, &proof)
	if err != nil {
		return err
	}
	return peer.binding.Trust.Offline(device, proof, now)
}

func (peer *PeerSync) RefreshEntitlement(ctx context.Context, proof *account.Proof, onlineErr error, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	device := peer.binding.Local.DeviceID
	var previous syncpeer.OfflineProof
	_, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "access", device, &previous)
	if err != nil {
		return err
	}
	next, check := peer.binding.Trust.Refresh(device, previous, proof, onlineErr, now)
	if check != nil && next.Denied == previous.Denied {
		return check
	}
	if err := peer.commit(ctx, func(tx *sql.Tx) error {
		return peerPut(ctx, tx, peer.namespace(), "access", device, next)
	}); err != nil {
		return err
	}
	return check
}

func (peer *PeerSync) Challenge(ctx context.Context, device string, now time.Time) (*syncpeer.PendingChallenge, error) {
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	member, err := peer.member(ctx, device)
	if err != nil {
		return nil, err
	}
	return peer.binding.Trust.Challenge(member, now)
}

func (peer *PeerSync) SignChallenge(ctx context.Context, challenge syncpeer.Challenge, now time.Time) ([]byte, error) {
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	member := peer.binding.Local
	if challenge.Scope != member.Scope || challenge.AccountID != member.AccountID || challenge.DeviceID != member.DeviceID ||
		challenge.StreamID != member.StreamID || challenge.Generation != member.Generation || challenge.ExpiresAt <= now.UnixMilli() ||
		!syncv1.ValidDigest(challenge.Nonce) {
		return nil, syncpeer.ErrDenied
	}
	body, err := challenge.SigningBytes()
	if err != nil {
		return nil, err
	}
	return peer.root.signSyncBytes(ctx, body)
}

func (peer *PeerSync) Accept(ctx context.Context, device string, pending *syncpeer.PendingChallenge, signature []byte, now time.Time) (syncpeer.Lease, error) {
	if err := peer.checkAccess(ctx, now); err != nil {
		return syncpeer.Lease{}, err
	}
	member, err := peer.member(ctx, device)
	if err != nil {
		return syncpeer.Lease{}, err
	}
	return peer.binding.Trust.Accept(pending, member, signature, now)
}

func (peer *PeerSync) VerifyLease(ctx context.Context, device string, lease syncpeer.Lease, now time.Time) error {
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	member, err := peer.member(ctx, device)
	if err != nil {
		return err
	}
	return peer.binding.Trust.VerifyLease(lease, member, now)
}

type PeerHead struct {
	Sequence syncv1.Sequence `json:"sequence"`
	Paused   bool            `json:"paused"`
	State    string          `json:"state,omitempty"`
}

func (peer *PeerSync) Heads(ctx context.Context) (map[string]PeerHead, error) {
	rows, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "head")
	if err != nil {
		return nil, err
	}
	result := make(map[string]PeerHead, len(rows))
	for _, row := range rows {
		var head PeerHead
		if json.Unmarshal(row.Body, &head) != nil {
			return nil, ErrIncompatible
		}
		result[row.Key] = head
	}
	return result, nil
}

func (peer *PeerSync) author(ctx context.Context, writer, stream string) (ed25519.PublicKey, error) {
	member, err := peer.member(ctx, writer)
	if err != nil {
		return nil, err
	}
	if member.Revoked || member.StreamID != stream {
		return nil, syncpeer.ErrDenied
	}
	return member.PublicKey, nil
}

func peerSequence(seq syncv1.Sequence) string { return fmt.Sprintf("%020d", seq) }

func (peer *PeerSync) nextBatch(ctx context.Context, stream string, sequence syncv1.Sequence) ([]byte, bool, error) {
	var wire json.RawMessage
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "batch:"+stream, peerSequence(sequence), &wire)
	return wire, found, err
}

func peerSameOperations(wire []byte, units []syncpeer.Mutation) bool {
	var batch syncpeer.SealedBatch
	if json.Unmarshal(wire, &batch) != nil {
		return false
	}
	for index, mutation := range units {
		if index < len(batch.Units) && mutation.Unit.Transaction == nil {
			batch.Units[index].Unit.Transaction = nil
		}
	}
	expected, _ := json.Marshal(batch.Units)
	actual, _ := json.Marshal(units)
	return bytes.Equal(expected, actual)
}

func sortedHeads(heads map[string]PeerHead) map[string]syncv1.Sequence {
	result := map[string]syncv1.Sequence{}
	for stream, head := range heads {
		if head.Sequence > 0 {
			result[stream] = head.Sequence
		}
	}
	return result
}

func collectOperations(batch syncpeer.SealedBatch) []syncpeer.Operation {
	result := make([]syncpeer.Operation, 0, len(batch.Units))
	for _, mutation := range batch.Units {
		result = append(result, syncpeer.Operation{Writer: batch.Writer, Mutation: mutation})
	}
	return result
}
