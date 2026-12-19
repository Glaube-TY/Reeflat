package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type safetyStatus struct {
	StartupSnapshot
	Trusted    bool   `json:"trusted"`
	Context    string `json:"context"`
	SafeMode   bool   `json:"safeMode"`
	Forced     bool   `json:"forced"`
	Automatic  bool   `json:"automatic"`
	Failures   int    `json:"failures"`
	Starting   bool   `json:"starting"`
	Activating bool   `json:"activating"`
	TimedOut   bool   `json:"timedOut"`
}

func (h *Host) safetyStatus() safetyStatus {
	s := h.safety
	if s == nil {
		return safetyStatus{StartupSnapshot: h.StartupSnapshot(), Context: h.catalogContext, Trusted: h.trusted.Load()}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	record := s.record
	return safetyStatus{
		StartupSnapshot: h.StartupSnapshot(), Context: record.Instance, Trusted: h.trusted.Load(), Forced: s.forced, SafeMode: record.Manual || record.Automatic, Automatic: record.Automatic,
		Failures: record.Failures, Starting: record.Startup, Activating: record.Activation != nil, TimedOut: record.TimedOut,
	}
}

func (h *Host) shellReady(ctx context.Context, instance string) (result error) {
	s := h.safety
	s.transition.Lock()
	defer s.transition.Unlock()
	s.mu.Lock()
	if s.closed || s.record.Instance != instance || h.StartupSnapshot().Stage == "failed" {
		s.mu.Unlock()
		return storage.ErrConflict
	}
	if s.mounted {
		s.mu.Unlock()
		return nil
	}
	defer func() {
		if result != nil {
			h.startupStage("failed", 0, "startup")
		}
	}()
	s.record.Startup = false
	s.record.Activation = &activationMark{Attempt: instance, Stage: "mount"}
	s.save()
	s.watch()
	s.mu.Unlock()
	h.preparing.Store(!h.SafeMode())
	h.root.SetExtensionRescue(true)
	if err := h.ActivateExtensions(ctx); err != nil {
		return err
	}
	if h.preparing.Load() {
		if err := h.bootSync(ctx); err != nil {
			return err
		}
		s.mu.Lock()
		s.record.Network = false
		s.watch()
		s.mu.Unlock()
		h.startupStage("extensions", 2, "")
		h.mutation.Lock()
		h.root.SetExtensionRescue(false)
		h.preparing.Store(false)
		err := h.activateThirdParty(ctx)
		if err == nil && h.startup.replay != nil {
			err = h.startup.replay(ctx)
			h.startup.replay = nil
		}
		h.mutation.Unlock()
		if err != nil {
			return err
		}
	}
	if err := h.background.start(); err != nil {
		return err
	}
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return storage.ErrConflict
	}
	s.record.Network = false
	s.mounted = true
	s.record.Activation = &activationMark{Attempt: instance, Stage: "restore"}
	s.save()
	s.watch()
	s.mu.Unlock()
	h.startupStage("ready", 4, "")
	return nil
}

func (h *Host) safetyDefinitions() []broker.Definition {
	return []broker.Definition{
		{
			Descriptor: broker.Descriptor{OperationID: "platform.safety.startup", DomainOperationKey: "write", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Instance     string `json:"instance"`
					SpaceContext string `json:"spaceContext"`
					Attempt      string `json:"attempt"`
					Action       string `json:"action"`
				}
				if contract.Decode(input, &request) != nil || request.SpaceContext == "" || request.Action == "close" {
					return nil, errors.New("invalid_argument")
				}
				return h.StartupAction(request.Instance, request.SpaceContext, request.Attempt, request.Action), nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.safety.read", DomainOperationKey: "read", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				if string(input) != "{}" {
					return nil, errors.New("invalid_argument")
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				return h.safetyStatus(), nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.safety.heartbeat", DomainOperationKey: "write", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Instance string `json:"instance"`
					Attempt  string `json:"attempt"`
					Stage    string `json:"stage"`
				}
				if contract.Decode(input, &request) != nil || request.Instance == "" || request.Attempt == "" || request.Stage != "shell" && request.Stage != "active" && request.Stage != "interactive" {
					return nil, errors.New("invalid_argument")
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				if err := h.CheckStartup(request.Instance, request.Attempt); err != nil {
					return nil, err
				}
				if h.safety != nil && h.backend != "docker" {
					if request.Stage == "shell" {
						h.SetLaunchBackground(false)
						if !h.prewarmed() {
							if err := h.shellReady(ctx, request.Instance); err != nil {
								return nil, err
							}
						}
					} else {
						if h.StartupSnapshot().Stage != "ready" {
							return nil, storage.ErrConflict
						}
						if request.Stage == "interactive" {
							h.releaseSync()
						}
						if !h.coldPending.Load() {
							h.safety.pulse(time.Now())
						}
					}
				}
				return h.safetyStatus(), nil
			},
		},
	}
}

func (h *Host) StartHeadless(ctx context.Context) error {
	if h.safety == nil {
		return nil
	}
	h.PrewarmStartup()
	if !h.prewarmed() {
		if err := h.shellReady(ctx, h.safetyStatus().Context); err != nil {
			return err
		}
	}
	go h.MonitorService(ctx)
	return nil
}

func (h *Host) serviceHeartbeat(ctx context.Context) {
	status := h.safetyStatus()
	if status.Stage == "failed" || !status.Starting && !status.Activating {
		return
	}
	if !h.prewarmed() {
		if err := h.shellReady(ctx, status.Context); err != nil {
			return
		}
	}
	if h.StartupSnapshot().Stage != "ready" {
		return
	}
	h.releaseSync()
	if _, err := h.root.ReadPluginAPIAccess(ctx, h.device); err == nil {
		h.safety.pulse(time.Now())
	}
}

func (h *Host) MonitorService(ctx context.Context) {
	if h.safety == nil {
		return
	}
	ticker := time.NewTicker(2 * time.Second)
	defer ticker.Stop()
	for ctx.Err() == nil {
		h.serviceHeartbeat(ctx)
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}
