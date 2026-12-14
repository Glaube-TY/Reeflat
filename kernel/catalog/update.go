package catalog

import (
	"context"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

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
