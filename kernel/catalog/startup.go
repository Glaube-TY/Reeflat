package catalog

import (
	"context"
	"slices"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type StartupSnapshot struct {
	Received      int64    `json:"receivedBytes"`
	Applied       int64    `json:"appliedRecords"`
	LastProgress  int64    `json:"lastProgressAtMs"`
	Slow          bool     `json:"slow"`
	Upstream      string   `json:"upstream"`
	Instance      string   `json:"instance"`
	SpaceContext  string   `json:"spaceContext"`
	Attempt       string   `json:"attempt"`
	Stage         string   `json:"stage"`
	Actions       []string `json:"actions"`
	Progress      int      `json:"progress"`
	ErrorCategory string   `json:"errorCategory"`
}

func (state StartupSnapshot) snapshot() StartupSnapshot {
	state.Actions = slices.Clone(state.Actions)
	return state
}

type startupTask struct {
	replay         func(context.Context) error
	done           chan struct{}
	stop           context.CancelFunc
	cancel         context.CancelFunc
	decision       chan string
	last           time.Time
	retryAt        time.Time
	desktop        bool
	wait, required bool
	release        sync.Once
	mu             sync.Mutex
	state          StartupSnapshot
	listeners      map[chan StartupSnapshot]struct{}
}

func (h *Host) startupStage(stage string, progress int, category string) {
	task := &h.startup
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.state.Instance == "" {
		task.desktop = h.backend == "windows"
		task.state.Instance = h.catalogContext
		if h.safety != nil {
			task.state.Instance = h.safety.record.Instance
		}
		task.state.SpaceContext = h.catalogContext
		task.state.Attempt = h.catalogContext
	}
	task.state.Stage, task.state.Progress, task.state.ErrorCategory = stage, progress, category
	task.state.Actions = []string{"close"}
	task.state.Slow = false
	if stage == "failed" || stage == "ready" {
		task.state.Actions = []string{"restart", "safe", "close"}
	}
	task.notify()
}

func (task *startupTask) notify() {
	for listener := range task.listeners {
		select {
		case <-listener:
		default:
		}
		listener <- task.state.snapshot()
	}
}

func (h *Host) PrewarmStartup() {
	if h.safety == nil || h.SafeMode() || h.account == nil {
		return
	}
	task := &h.startup
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.done != nil || h.closed.Load() {
		return
	}
	ctx, cancel := context.WithCancel(h.lanLife)
	task.stop = cancel
	task.done = make(chan struct{})
	go func() {
		defer close(task.done)
		defer cancel()
		_ = h.shellReady(ctx, h.StartupSnapshot().Instance)
	}()
}

func (h *Host) prewarmed() bool {
	h.startup.mu.Lock()
	defer h.startup.mu.Unlock()
	return h.startup.done != nil
}

func (task *startupTask) drain() {
	task.mu.Lock()
	stop, done := task.stop, task.done
	task.mu.Unlock()
	if stop != nil {
		stop()
		<-done
	}
}

func (task *startupTask) begin(cancel context.CancelFunc, required bool, now time.Time) {
	task.mu.Lock()
	defer task.mu.Unlock()
	task.cancel, task.required, task.wait = cancel, required, false
	task.state.Received, task.state.Applied = 0, 0
	task.state.Upstream = "checking"
	task.state.ErrorCategory = ""
	task.phase("probe", now)
}

func (task *startupTask) phase(stage string, now time.Time, actions ...string) {
	task.state.Stage = stage
	task.state.Actions = append([]string{}, actions...)
	task.last, task.state.LastProgress, task.state.Slow = now, now.UnixMilli(), false
	task.notify()
}

func (task *startupTask) claim() bool {
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.state.Stage != "probe" {
		return false
	}
	task.phase("sync", time.Now())
	return true
}

func (task *startupTask) advance(stage string, received, applied int64) {
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.state.Stage != "sync" && task.state.Stage != "verify" && task.state.Stage != "publish" {
		return
	}
	task.state.Received += received
	task.state.Applied += applied
	if stage != "" && task.state.Stage != stage {
		task.phase(stage, time.Now())
	} else if received > 0 || applied > 0 {
		task.last = time.Now()
		task.state.LastProgress = task.last.UnixMilli()
		task.state.Slow = false
	}
}

func (task *startupTask) skip(now time.Time) {
	task.state.Upstream = "deferred"
	task.phase("draining", now)
	task.cancel()
}

func (task *startupTask) tick(now time.Time) {
	task.mu.Lock()
	defer task.mu.Unlock()
	elapsed := now.Sub(task.last)
	switch task.state.Stage {
	case "probe":
		if !task.wait && !task.required {
			if elapsed >= 5*time.Second {
				task.skip(now)
				return
			}
			if elapsed >= time.Second && len(task.state.Actions) == 0 {
				task.state.Actions = []string{"skip", "wait"}
				task.notify()
			}
		}
	case "sync", "verify":
	case "draining":
		if elapsed >= 10*time.Second {
			task.state.ErrorCategory = "drain"
			task.phase("failed", now, "restart", "safe", "close")
		}
		return
	default:
		return
	}
	if elapsed < time.Second && task.state.Stage != "probe" {
		task.notify()
	}
	if elapsed >= 30*time.Second {
		task.state.ErrorCategory = "timeout"
		task.phase("draining", now)
		task.cancel()
	} else if elapsed >= 10*time.Second && !task.state.Slow {
		task.state.Slow = true
		task.notify()
	}
}

func (h *Host) StartupAction(instance, space, attempt, action string) StartupSnapshot {
	task := &h.startup
	task.mu.Lock()
	defer task.mu.Unlock()
	state := &task.state
	if h.closed.Load() || instance == "" || state.Instance != instance || state.SpaceContext != space || state.Attempt != attempt || !slices.Contains(state.Actions, action) {
		return state.snapshot()
	}
	switch action {
	case "skip":
		task.skip(time.Now())
	case "wait":
		task.wait = true
		state.Actions = []string{"skip"}
		task.notify()
	case "choose":
		task.phase("choosing", time.Now())
	case "retry", "local":
		if task.decision == nil {
			break
		}
		if action == "retry" {
			next, err := contract.NewID()
			if err != nil {
				break
			}
			state.Attempt = next
		}
		task.phase("resuming", time.Now())
		task.decision <- action
		task.decision = nil
	}
	return state.snapshot()
}

func (h *Host) StartupSnapshot() StartupSnapshot {
	h.startup.mu.Lock()
	defer h.startup.mu.Unlock()
	return h.startup.state.snapshot()
}

func (h *Host) CheckStartup(instance, attempt string) error {
	state := h.StartupSnapshot()
	if h.closed.Load() || instance == "" || state.Instance != instance || state.Attempt != attempt {
		return storage.ErrConflict
	}
	return nil
}

func (h *Host) SubscribeStartup() (<-chan StartupSnapshot, func()) {
	task := &h.startup
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.listeners == nil {
		task.listeners = make(map[chan StartupSnapshot]struct{})
	}
	listener := make(chan StartupSnapshot, 1)
	task.listeners[listener] = struct{}{}
	listener <- task.state.snapshot()
	return listener, func() {
		task.mu.Lock()
		defer task.mu.Unlock()
		if _, ok := task.listeners[listener]; ok {
			delete(task.listeners, listener)
			close(listener)
		}
	}
}
