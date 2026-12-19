package catalog

import (
	"context"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) ConfirmUpdate(ctx context.Context, target string) string {
	if target != contract.CurrentAppVersion() || h.closed.Load() || h.safety == nil || contract.IsReadOnly(ctx) {
		return ""
	}
	status := h.safetyStatus()
	if status.SafeMode {
		if status.Automatic {
			return "safe_mode_automatic"
		}
		return "safe_mode_manual"
	}
	if status.Starting || status.Activating || status.TimedOut {
		return ""
	}
	_, done := h.root.UpdateGate.Enter(ctx, false)
	if done == nil {
		return ""
	}
	defer done()
	err := h.root.ReleasePreUpdateSnapshot(ctx)
	if err != nil && !errors.Is(err, storage.ErrConflict) {
		return ""
	}
	return "verified"
}

func (h *Host) UpdateActivity() storage.UpdateActivity {
	activity := h.root.UpdateGate.Inspect()
	activity.WaitOnly += h.agent.ActiveRuns()
	return activity
}

func (h *Host) PrepareUpdate(ctx context.Context, target string) string {
	h.updateMu.Lock()
	defer h.updateMu.Unlock()
	drain, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	h.startup.mu.Lock()
	ready := h.startup.done
	h.startup.mu.Unlock()
	if ready != nil {
		select {
		case <-drain.Done():
			return "update_drain_timeout"
		case <-ready:
			if h.StartupSnapshot().Stage != "ready" {
				return "update_snapshot_failed"
			}
		}
	}
	if h.closed.Load() || h.root.UpdateGate.Drain(drain) != nil {
		return "update_drain_timeout"
	}
	for h.agent.ActiveRuns() != 0 {
		select {
		case <-drain.Done():
			h.releaseUpdate()
			return "update_drain_timeout"
		case <-time.After(50 * time.Millisecond):
		}
	}
	snapshot, finish := context.WithTimeout(ctx, 15*time.Minute)
	defer finish()
	if _, err := h.root.EnsurePreUpdateSnapshot(snapshot, target); err != nil {
		h.releaseUpdate()
		if errors.Is(err, storage.ErrInsufficientStorage) {
			return "insufficient_storage"
		}
		return "update_snapshot_failed"
	}
	return ""
}

func (h *Host) ReleaseUpdate() {
	h.updateMu.Lock()
	defer h.updateMu.Unlock()
	h.releaseUpdate()
}

func (h *Host) releaseUpdate() {
	h.root.UpdateGate.Release()
	h.wakeSync()
	h.background.wake()
}
