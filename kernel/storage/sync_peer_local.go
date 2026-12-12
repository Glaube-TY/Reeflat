package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func peerDraftKey(mutation syncpeer.Mutation, writer string) string {
	clock := mutation.Clock(writer)
	return fmt.Sprintf("%020d:%05d:%s", clock.Millis, clock.Logical, mutation.RequestID)
}

func (r *Root) queuePeerUnit(ctx context.Context, tx *sql.Tx, binding *peerBinding, request string, unit syncv1.Unit) error {
	if !binding.Trust.Current() {
		return syncpeer.ErrProtocol
	}
	epoch, writer := binding.Trust.ModeEpoch, binding.Local.DeviceID
	namespace := "peer:" + epoch
	if err := r.prepareTransaction(ctx, tx, epoch, writer, request, &unit); err != nil {
		return err
	}
	state, err := r.receiveTransaction(ctx, tx, epoch, writer, request, unit)
	if err != nil {
		return err
	}
	if state != "ready" && state != "applied" {
		return ErrConflict
	}
	if err := r.markTransaction(ctx, tx, unit.Transaction.ID, "applied"); err != nil {
		return err
	}
	mutation := syncpeer.Mutation{RequestID: request, Unit: unit}
	return peerPut(ctx, tx, namespace, binding.draftKind(), peerDraftKey(mutation, binding.Local.DeviceID), mutation)
}

func (peer *PeerSync) drainDrafts(ctx context.Context, now time.Time) error {
	drafts, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), peer.binding.draftKind())
	if err != nil {
		return err
	}
	for index, draft := range drafts {
		if index >= syncv1.MaxChanges {
			return syncpeer.ErrWaiting
		}
		var mutation syncpeer.Mutation
		if json.Unmarshal(draft.Body, &mutation) != nil {
			return ErrIncompatible
		}
		if _, err := peer.prepare(ctx, mutation.RequestID, []syncpeer.Mutation{mutation}, now); err != nil {
			if !errors.Is(err, ErrUnknown) {
				return err
			}
			return ErrUnknown
		}
	}
	return nil
}

func (peer *PeerSync) retirePeerDrafts(ctx context.Context, tx *sql.Tx, units []syncpeer.Mutation) error {
	for _, mutation := range units {
		if err := peerRemove(ctx, tx, peer.namespace(), peer.binding.draftKind(), peerDraftKey(mutation, peer.binding.Local.DeviceID)); err != nil {
			return err
		}

	}
	return nil
}
