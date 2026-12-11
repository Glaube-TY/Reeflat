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
	namespace := "peer:" + binding.Trust.ModeEpoch
	mutation := syncpeer.Mutation{RequestID: request, Unit: unit}
	for _, change := range unit.Changes {
		if change.Wire() != "platform:managed-file" {
			continue
		}
		var owner string
		err := tx.QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner)
		if err != nil {
			return err
		}
		if owner != "notes" {
			continue
		}
		var body syncv1.TextRef
		field, hasBody := change.Fields["body"]
		if !hasBody && change.Op != "delete" {
			continue
		}
		if hasBody && syncv1.Decode(field.Value, &body) != nil {
			return ErrTypedRow
		}
		var snapshot syncpeer.TextResult
		found, err := peerGet(ctx, tx, namespace, binding.draftNoteKind(), change.ID, &snapshot)
		if err != nil {
			return err
		}
		if !found {
			_, err = peerGet(ctx, tx, namespace, "note", change.ID, &snapshot)
			if err != nil {
				return err
			}
		}
		if snapshot.Conflict != nil {
			return ErrConflict
		}
		anchor := snapshot.Body
		if anchor == nil {
			anchor = snapshot.Anchor
		}
		if body.BaseSHA256 != nil && (anchor == nil || anchor.SHA256 != *body.BaseSHA256) {
			return syncpeer.ErrWaiting
		}
		edit := syncpeer.TextEdit{Parents: snapshot.Heads, Base: anchor}
		if change.Op == "delete" && edit.Base == nil {
			return syncpeer.ErrWaiting
		}
		if mutation.Text == nil {
			mutation.Text = map[string]syncpeer.TextEdit{}
		}
		mutation.Text[change.ID] = edit
		node, err := syncpeer.Branch(binding.Trust.Scope, binding.Local.DeviceID, mutation, change)
		if err != nil {
			return err
		}
		if err := peerPut(ctx, tx, namespace, binding.draftNoteKind(), change.ID, syncpeer.TextResult{Body: node.Body, Anchor: node.Base, Heads: []string{node.ID}}); err != nil {
			return err
		}
	}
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
		for id := range mutation.Text {
			var draft syncpeer.TextResult
			found, err := peerGet(ctx, tx, peer.namespace(), peer.binding.draftNoteKind(), id, &draft)
			if err != nil {
				return err
			}
			if !found || len(draft.Heads) != 1 {
				continue
			}
			for _, change := range mutation.Unit.Changes {
				if change.ID != id || change.Wire() != "platform:managed-file" {
					continue
				}
				branch, err := syncpeer.Branch(peer.binding.Trust.Scope, peer.binding.Local.DeviceID, mutation, change)
				if err != nil {
					return err
				}
				if draft.Heads[0] == branch.ID {
					if err := peerRemove(ctx, tx, peer.namespace(), peer.binding.draftNoteKind(), id); err != nil {
						return err
					}
				}
			}
		}
	}
	return nil
}
