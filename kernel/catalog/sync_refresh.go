package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type syncRefreshResult struct {
	Mode    string                    `json:"mode"`
	Outcome string                    `json:"outcome"`
	Reason  string                    `json:"reason,omitempty"`
	Status  storage.TransactionStatus `json:"status"`
}

func (h *Host) refreshAccess(ctx context.Context) bool {
	return h.snapshotAccess(ctx) && !contract.IsReadOnly(ctx) && (broker.Transport(ctx) == "http" || platform.Frontend(ctx) == "mobile")
}

func (h *Host) refreshBlocked() string {
	if h.closed.Load() || h.lanLife.Err() != nil {
		return "closed"
	}
	if h.root.RecoveryOffline() {
		return "offline"
	}
	draft := h.relay.switchDraft.Load()
	if target, stage := h.root.ActiveSyncSwitch(); target != "" || stage != "" || draft != nil && time.Now().Before(draft.expires) {
		return "switching"
	}
	if h.root.SpaceJoinPending() {
		return "joining"
	}
	return ""
}

func (h *Host) relayRefreshBlock(ctx context.Context) string {
	manager := h.relay
	settings := manager.settings
	if manager.loadErr != nil || settings.Mode != "s3" || settings.Phase != "ready" {
		return "not_ready"
	}
	if settings.Paused || manager.paused.Load() {
		return "paused"
	}
	trust := settings.Admission.Trust
	access, err := h.syncAccountFor(ctx)
	if err != nil || access.id != trust.AccountID || !trust.Current() || trust.SpaceID != h.root.SpaceID() ||
		time.Since(settings.VerifiedAt) >= syncpeer.OfflineWindow {
		return "unavailable"
	}
	if manager.current == nil || manager.peer == nil {
		return "offline"
	}
	if status := manager.status.Load(); status != nil && status.Code != "" {
		return "unavailable"
	}
	return ""
}

func (h *Host) refreshSync(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		Context string `json:"context"`
		Offline bool   `json:"offline,omitempty"`
	}
	if len(input) > 256 || contract.Decode(input, &request) != nil {
		return nil, errors.New("invalid_argument")
	}
	if request.Context == "" || request.Context != h.catalogContext || !h.refreshAccess(ctx) {
		return nil, storage.ErrForbidden
	}
	result := syncRefreshResult{Mode: "none", Outcome: "skipped"}
	if h.closed.Load() {
		result.Reason = "closed"
		return result, nil
	}
	status, err := h.root.TransactionStatus(ctx)
	if err != nil {
		return nil, err
	}
	result.Status = status
	if reason := h.refreshBlocked(); reason != "" {
		result.Reason = reason
		return result, nil
	}
	manager := h.relay
	if !manager.mu.TryLock() {
		result.Outcome, result.Reason = "coalesced", "busy"
		return result, nil
	}
	defer manager.mu.Unlock()
	if !h.syncNetworkMu.TryLock() {
		result.Outcome, result.Reason = "coalesced", "busy"
		return result, nil
	}
	defer h.syncNetworkMu.Unlock()
	if reason := h.refreshBlocked(); reason != "" {
		result.Reason = reason
		return result, nil
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	switch {
	case binding != nil && binding.Role == "hub":
		result.Mode, result.Reason = "hub-authority", "authority"
		return result, nil
	case binding != nil && binding.Role == "client":
		result.Mode = "hub"
		if binding.Paused {
			result.Reason = "paused"
			return result, nil
		}
		if route := h.syncRoute.Load(); route != nil && route.epoch == binding.Epoch && route.route == "offline" {
			result.Reason = "offline"
			return result, nil
		}
		access, err := h.syncAccountFor(ctx)
		if err != nil || access.id != binding.AccountID {
			result.Outcome, result.Reason = "unavailable", "account"
			return result, nil
		}
		review, err := h.root.ReviewSyncMaintenance(ctx)
		if err != nil || review.Stage != "active" || review.Epoch != binding.Epoch {
			result.Reason = "maintenance"
			return result, nil
		}
		if !request.Offline && time.Since(manager.lastRefresh) >= 3*time.Second && len(h.syncWake) == 0 {
			h.resumeAccountSync(access.life)
			h.wakeSync()
			manager.lastRefresh = time.Now()
			result.Outcome = "triggered"
			return result, nil
		}
	case manager.settings.Mode == "s3" || manager.loadErr != nil:
		result.Mode = "s3"
		if reason := h.relayRefreshBlock(ctx); reason != "" {
			result.Reason = reason
			return result, nil
		}
		if !request.Offline && time.Since(manager.lastRefresh) >= 3*time.Second {
			select {
			case manager.refresh <- manager.current:
				manager.lastRefresh = time.Now()
				result.Outcome = "triggered"
				return result, nil
			default:
			}
		}
	default:
		result.Reason = "disabled"
		return result, nil
	}
	if request.Offline {
		result.Reason = "offline"
	} else {
		result.Outcome = "coalesced"
	}
	return result, nil
}
