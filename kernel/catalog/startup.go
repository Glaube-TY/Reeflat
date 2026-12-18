package catalog

import (
	"slices"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type StartupSnapshot struct {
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
	mu        sync.Mutex
	state     StartupSnapshot
	listeners map[chan StartupSnapshot]struct{}
}

func (h *Host) startupStage(stage string, progress int, category string) {
	task := &h.startup
	task.mu.Lock()
	defer task.mu.Unlock()
	if task.state.Instance == "" {
		task.state.Instance = h.catalogContext
		if h.safety != nil {
			task.state.Instance = h.safety.record.Instance
		}
		task.state.SpaceContext = h.catalogContext
		task.state.Attempt = h.catalogContext
	}
	task.state.Stage, task.state.Progress, task.state.ErrorCategory = stage, progress, category
	task.state.Actions = []string{"close"}
	if stage == "failed" || stage == "ready" {
		task.state.Actions = []string{"restart", "safe", "close"}
	}
	for listener := range task.listeners {
		select {
		case <-listener:
		default:
		}
		listener <- task.state.snapshot()
	}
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
