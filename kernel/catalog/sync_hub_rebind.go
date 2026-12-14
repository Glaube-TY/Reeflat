package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type hubRebindPlan struct {
	storage.SyncSwitchReview
	PlanID    string `json:"planId"`
	Address   string `json:"address"`
	ServerKey string `json:"serverKey"`
}

func (h *Host) previewSavedHubRebind(ctx context.Context, session *account.Session) (any, error) {
	current, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if current == nil || current.Role != "client" || current.AccountID != session.AccountID() {
		return nil, storage.ErrConflict
	}
	target := *current
	target.Epoch = ""
	if current.DeviceID != "" {
		call, cancel := context.WithTimeout(ctx, 4*time.Second)
		devices, err := h.account.HubDevices(call, session)
		cancel()
		if err == nil {
			for _, device := range devices {
				if device.ID == current.DeviceID && device.Location != nil {
					target.Address = strings.TrimSuffix(device.Location.Address, "/")
					target.RemoteAddress, target.ServerKey = device.RemoteAddress, device.Location.ServerKey
					break
				}
			}
		}
	}
	probe, available, err := h.probeSyncSpace(ctx, session, target, false)
	if err != nil {
		return h.hubRebindError(ctx, err)
	}
	if !available {
		return h.spaceJoinResult(ctx, "protocol_version")
	}
	if probe.SpaceID != h.root.SpaceID() {
		if err := h.root.CheckEmptyForSpaceJoin(ctx); errors.Is(err, storage.ErrSpaceNotEmpty) {
			return h.spaceJoinResult(ctx, "space_not_empty")
		} else if err != nil {
			return nil, err
		}
		return h.spaceJoinResult(ctx, "scope_denied")
	}
	target.Epoch = probe.Epoch
	return h.previewHubRebind(ctx, *current, target)
}

func (h *Host) hubRebindError(ctx context.Context, err error) (any, error) {
	var problem *syncv1.ProtocolError
	if errors.As(err, &problem) {
		return h.spaceJoinResult(ctx, problem.Code)
	}
	return nil, err
}

func (h *Host) previewHubRebind(ctx context.Context, current, target storage.SyncBinding) (any, error) {
	state, err := h.switchState()
	if err != nil {
		return nil, err
	}
	previous := h.relay.switchDraft.Load()
	if current.Epoch == target.Epoch && current.ServerKey == target.ServerKey {
		return h.spaceJoinResult(ctx, "conflict")
	}
	review, err := h.root.SyncSwitchReview(ctx)
	if err != nil {
		return nil, err
	}
	if review.Mode != "hub" || review.Epoch != current.Epoch {
		return nil, storage.ErrConflict
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	settings, err := json.Marshal(relaySettings{NoAcceleration: h.relay.noAcceleration.Load()})
	if err != nil {
		return nil, err
	}
	target.Paused = false
	result, err := h.spaceJoinResult(ctx, "epoch_mismatch")
	if err != nil {
		return nil, err
	}
	if err := h.publishSwitchDraft(ctx, previous, &modeSwitchDraft{
		generation: state.generation,
		plan:       storage.SyncSwitchPlan{ID: id, Target: "hub-client", Review: review, Hub: &target, Settings: settings},
		expires:    time.Now().Add(5 * time.Minute), previousHub: &current,
	}); err != nil {
		return nil, err
	}
	result.(map[string]any)["rebindPlan"] = hubRebindPlan{review, id, target.Address, target.ServerKey}
	return result, nil
}

func (h *Host) confirmHubRebind(ctx context.Context, session *account.Session, request syncConnectionInput) (any, error) {
	draft := h.relay.switchDraft.Load()
	if draft == nil || draft.previousHub == nil || draft.plan.Hub == nil || draft.plan.Target != "hub-client" || draft.plan.ID != request.PlanID ||
		time.Now().After(draft.expires) || draft.previousHub.AccountID != session.AccountID() {
		return nil, storage.ErrConflict
	}
	if review := draft.plan.Review; review.Unknown > 0 || review.Conflicts > 0 || review.Pending > 0 && !request.SealPending {
		return nil, storage.ErrSyncSwitchUnsettled
	}
	target, available, err := h.probeSyncSpace(ctx, session, *draft.plan.Hub, false)
	if err != nil {
		return h.hubRebindError(ctx, err)
	}
	if !available || target.SpaceID != h.root.SpaceID() || target.Epoch != draft.plan.Hub.Epoch {
		return h.spaceJoinResult(ctx, "conflict")
	}
	h.relay.mu.Lock()
	defer h.relay.mu.Unlock()
	current, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if current == nil || *current != *draft.previousHub || h.relay.switchDraft.Load() != draft {
		return nil, storage.ErrConflict
	}
	if err := h.beginRelayChange(ctx, h.relay.snapshot.Load(), draft); err != nil {
		return nil, err
	}
	defer h.endRelayChange()
	plan := draft.plan
	plan.SealPending = request.SealPending
	if err := h.root.SealSyncSwitch(ctx, plan); err != nil {
		return nil, err
	}
	h.relay.switchDraft.CompareAndSwap(draft, nil)
	h.wakePeerSync()
	if err := h.finishModeSwitch(ctx); err != nil {
		return nil, errors.Join(storage.ErrUnknown, err)
	}
	return h.syncConnectionResult(ctx)
}
