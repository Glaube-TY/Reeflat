package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"log"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type safetyStatus struct {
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
		return safetyStatus{Context: h.catalogContext, Trusted: h.trusted.Load()}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	record := s.record
	return safetyStatus{
		Context: record.Instance, Trusted: h.trusted.Load(), Forced: s.forced, SafeMode: record.Manual || record.Automatic, Automatic: record.Automatic,
		Failures: record.Failures, Starting: record.Startup, Activating: record.Activation != nil, TimedOut: record.TimedOut,
	}
}

func (h *Host) shellReady(ctx context.Context, instance string) error {
	s := h.safety
	s.transition.Lock()
	defer s.transition.Unlock()
	s.mu.Lock()
	if s.closed || s.mounted || s.record.Instance != instance {
		s.mu.Unlock()
		return nil
	}
	s.record.Startup = false
	s.record.Activation = &activationMark{Attempt: instance, Stage: "mount"}
	s.save()
	s.watch()
	s.mu.Unlock()
	if err := h.ActivateExtensions(ctx); err != nil {
		return err
	}
	if h.coldPending.Load() {
		if !h.SafeMode() {
			log.Print("cold stage=import status=start")
			if err := h.initializeCold(ctx); err != nil {
				log.Print("cold stage=import status=failed")
				return err
			}
			log.Print("cold stage=import status=ok")
		}
		log.Print("cold stage=release status=start")
		if err := h.startServices(ctx); err != nil {
			log.Print("cold stage=release status=failed")
			return err
		}
		log.Print("cold stage=release status=ok")
	}
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return storage.ErrConflict
	}
	s.mounted = true
	s.record.Activation = &activationMark{Attempt: instance, Stage: "restore"}
	s.save()
	s.watch()
	s.mu.Unlock()
	if h.SafeMode() && h.activated.Load() {
		return h.restartExtensions(ctx, true)
	}
	return nil
}

func (h *Host) changeSafety(ctx context.Context, instance string, safe bool) error {
	s := h.safety
	if s == nil {
		return storage.ErrForbidden
	}
	s.transition.Lock()
	defer s.transition.Unlock()
	if err := h.write(ctx); err != nil {
		return err
	}
	s.mu.Lock()
	if s.closed || s.record.Instance != instance {
		s.mu.Unlock()
		return storage.ErrConflict
	}
	if s.forced && !safe {
		s.mu.Unlock()
		return storage.ErrForbidden
	}
	if (s.record.Manual || s.record.Automatic) == safe {
		s.mu.Unlock()
		return nil
	}
	next, err := contract.NewID()
	if err != nil {
		s.mu.Unlock()
		return err
	}
	previous := s.record
	s.record = launchRecord{Instance: next, Manual: safe, Startup: true, Background: previous.Background, Suspect: previous.Suspect}
	if err := s.persist(); err != nil {
		s.record = previous
		s.mu.Unlock()
		return err
	}
	s.writeError = nil
	s.mounted = false
	s.watch()
	s.mu.Unlock()
	if err := h.restartExtensions(ctx, safe); err != nil {
		s.mu.Lock()
		s.record.Automatic = true
		s.save()
		s.mu.Unlock()
		return err
	}
	return nil
}

func (h *Host) safetyDefinitions() []broker.Definition {
	return []broker.Definition{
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
					Context string `json:"context"`
					Stage   string `json:"stage"`
				}
				if contract.Decode(input, &request) != nil || request.Context == "" || request.Stage != "shell" && request.Stage != "active" {
					return nil, errors.New("invalid_argument")
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				if h.safety != nil && request.Context == h.safetyStatus().Context {
					if request.Stage == "shell" {
						if err := h.shellReady(ctx, request.Context); err != nil {
							return nil, err
						}
					} else if h.backend != "docker" {
						h.safety.pulse(time.Now())
					}
				}
				return h.safetyStatus(), nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.safety.change", DomainOperationKey: "write", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Context  string `json:"context"`
					SafeMode *bool  `json:"safeMode"`
				}
				if contract.Decode(input, &request) != nil || request.Context == "" || request.SafeMode == nil {
					return nil, errors.New("invalid_argument")
				}
				if err := h.changeSafety(ctx, request.Context, *request.SafeMode); err != nil {
					return nil, err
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
	if err := h.shellReady(ctx, h.safetyStatus().Context); err != nil {
		return err
	}
	go h.MonitorService(ctx)
	return nil
}

func (h *Host) serviceHeartbeat(ctx context.Context) {
	status := h.safetyStatus()
	if !status.Starting && !status.Activating {
		return
	}
	if err := h.shellReady(ctx, status.Context); err != nil {
		return
	}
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
