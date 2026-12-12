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

type ViewNavigation struct {
	ID          string                `json:"id"`
	WorkspaceID string                `json:"workspaceId,omitempty"`
	ModuleKey   string                `json:"moduleKey"`
	ViewKey     string                `json:"viewKey"`
	Detail      *ViewNavigationDetail `json:"detail,omitempty"`
}
type ViewNavigationDetail struct {
	OperationKey string `json:"operationKey"`
	EntityID     string `json:"entityId"`
}
type navigationReply struct {
	panel  string
	target *ViewLease
	failed bool
}
type viewNavigation struct {
	description        ViewNavigation
	origin             *DialogSurface
	target             *binding
	current            func(context.Context) error
	claimed, completed bool // protected by origin.mu
	done               chan navigationReply
}

func (h *Host) navigationTarget(origin *DialogSurface, target *binding, key, panel string, acrossWorkspaces bool) *ViewLease {
	h.background.mu.Lock()
	defer h.background.mu.Unlock()
	var found *ViewLease
	for _, lease := range h.background.views {
		s := lease.surface
		if s.clientID != origin.clientID || s.identity.Mobile() {
			continue
		}
		if s.source == target && s.transport && !s.closed.Load() && (acrossWorkspaces || h.backend == "android" || s.identity.WorkspaceID == origin.identity.WorkspaceID) && s.identity.ViewKey == key && (panel == "" || s.identity.PanelID == panel) {
			if found == nil || lease.generation < found.generation {
				found = lease
			}
		}
	}
	return found
}

func (h *Host) openPublishedSource(ctx context.Context, caller *binding, entry entityCandidate, entityID, state string) (any, error) {
	origin, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
	if origin == nil || origin.source != caller || origin.view == nil || !origin.transport {
		return nil, errUIUnavailable
	}
	if origin.readOnly || contract.IsReadOnly(ctx) {
		return nil, storage.ErrForbidden
	}
	if entry.source.Open == nil {
		return nil, errUIUnavailable
	}
	// Re-entering the waiting service cannot complete; keep the original VM serialization and budgets.
	if entry.publisher == caller {
		return nil, errUIUnavailable
	}
	scope, err := h.entityScopeCheck(ctx, caller, "", state)
	if err != nil {
		return nil, err
	}
	current := func(now context.Context) error {
		if err := ctx.Err(); err != nil {
			return err
		}
		return errors.Join(origin.current(now), entry.publisher.current(now), scope(now))
	}
	if err := current(ctx); err != nil {
		return nil, err
	}
	open := entry.source.Open
	readAvailable := func() error {
		entity, err := entry.publisher.session.ReadPublishedEntity(ctx, caller.session, entry.source.Key, entityID)
		if err != nil {
			return err
		}
		if entity.Status != "available" {
			return storage.ErrConflict
		}
		return nil
	}
	var detail *ViewNavigationDetail
	if open.Focus {
		if err := readAvailable(); err != nil {
			return nil, err
		}
		detail = &ViewNavigationDetail{OperationKey: open.OperationKey, EntityID: entityID}
	}
	var target *ViewLease
	// Focusing a component always goes through the host, including when it is already mounted.
	if detail == nil && !origin.identity.Mobile() && h.backend != "android" {
		target = h.navigationTarget(origin, entry.publisher, open.ViewKey, "", false)
	}
	navigated := false
	if target == nil {
		id, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		description := ViewNavigation{id, origin.identity.WorkspaceID, entry.publisher.record.Key(), open.ViewKey, detail}
		n := &viewNavigation{description: description, origin: origin, target: entry.publisher, current: current, done: make(chan navigationReply, 1)}
		origin.mu.Lock()
		if origin.navigation != nil {
			origin.mu.Unlock()
			return nil, storage.ErrConflict
		}
		origin.navigation = n
		origin.mu.Unlock()
		defer func() {
			origin.mu.Lock()
			if origin.navigation == n {
				origin.navigation = nil
			}
			origin.mu.Unlock()
		}()
		wait, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		select {
		case result := <-n.done:
			if result.failed {
				origin.mu.Lock()
				claimed := n.claimed
				origin.mu.Unlock()
				if claimed && detail == nil {
					return nil, storage.ErrUnknown
				}
				return nil, errUIUnavailable
			}
			navigated = true
			if origin.identity.Mobile() {
				target = result.target
				if target == nil || target.surface.current(ctx) != nil {
					return nil, storage.ErrUnknown
				}
				break
			}
			// The application has retained the Panel; wait only for its actual matching native lease.
			ticker := time.NewTicker(10 * time.Millisecond)
			defer ticker.Stop()
			for target == nil {
				if err := current(ctx); err != nil {
					return nil, storage.ErrUnknown
				}
				target = h.navigationTarget(origin, entry.publisher, open.ViewKey, result.panel, open.Focus)
				if target != nil {
					break
				}
				select {
				case <-wait.Done():
					return nil, storage.ErrUnknown
				case <-ticker.C:
				}
			}
		case <-wait.Done():
			origin.mu.Lock()
			claimed := n.claimed
			origin.mu.Unlock()
			if claimed {
				return nil, storage.ErrUnknown
			}
			return nil, errUIUnavailable
		}
	}
	if err := current(ctx); err != nil {
		if navigated {
			return nil, storage.ErrUnknown
		}
		return nil, err
	}
	if !open.Focus {
		if err := readAvailable(); err != nil {
			if navigated {
				return nil, storage.ErrUnknown
			}
			return nil, err
		}
		input, _ := contract.MarshalJSON(map[string]any{"id": entityID})
		if _, err := target.Invoke(broker.WithCurrent(ctx, current), operationID(entry.publisher.record.Key(), open.OperationKey), input); err != nil {
			if navigated {
				return nil, storage.ErrUnknown
			}
			return nil, err
		}
	}
	result := map[string]any{"panelId": target.surface.identity.PanelID}
	if origin.identity.Mobile() {
		result = map[string]any{"surfaceId": target.id, "generation": target.generation}
	}
	return broker.CallEffect{Value: result, MayWrite: !open.Focus, Current: func(ctx context.Context) error { return errors.Join(current(ctx), target.surface.current(ctx)) }}, nil
}

func (h *Host) navigationDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, action := range []string{"claim", "complete"} {
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.views.navigation." + action, DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				SurfaceID        string `json:"surfaceId"`
				RequestID        string `json:"requestId"`
				PanelID          string `json:"panelId,omitempty"`
				TargetSurfaceID  string `json:"targetSurfaceId,omitempty"`
				TargetGeneration int64  `json:"targetGeneration,omitempty"`
				Failed           bool   `json:"failed,omitempty"`
			}
			var fields map[string]json.RawMessage
			if len(input) > 1024 || contract.Decode(input, &args) != nil || contract.Decode(input, &fields) != nil || !contract.IsID(args.SurfaceID) || !contract.IsID(args.RequestID) {
				return nil, errors.New("invalid_argument")
			}
			if fields["surfaceId"] == nil || fields["requestId"] == nil || action == "claim" && len(fields) != 2 {
				return nil, errors.New("invalid_argument")
			}
			lease, err := h.clientView(ctx, args.SurfaceID)
			if err != nil {
				return nil, err
			}
			s := lease.surface
			if action == "complete" {
				switch {
				case args.Failed:
					if len(fields) != 3 || string(fields["failed"]) != "true" {
						return nil, errors.New("invalid_argument")
					}
				case s.identity.Mobile():
					if len(fields) != 4 || fields["targetSurfaceId"] == nil || fields["targetGeneration"] == nil || !contract.IsID(args.TargetSurfaceID) || args.TargetGeneration < 1 {
						return nil, errors.New("invalid_argument")
					}
				default:
					if len(fields) != 3 || fields["panelId"] == nil || !contract.IsID(args.PanelID) {
						return nil, errors.New("invalid_argument")
					}
				}
			}
			if err := s.current(ctx); err != nil {
				return nil, err
			}
			s.mu.Lock()
			n := s.navigation
			s.mu.Unlock()
			if n == nil || n.description.ID != args.RequestID || n.current(ctx) != nil {
				return nil, storage.ErrForbidden
			}
			var target *ViewLease
			if args.TargetSurfaceID != "" {
				target, err = h.clientView(ctx, args.TargetSurfaceID)
				if err != nil || target.generation != args.TargetGeneration || target.surface.source != n.target ||
					target.surface.identity.Mount() != "mobilePrimary" || target.declaration.Key != n.description.ViewKey ||
					!target.surface.transport || target.surface.current(ctx) != nil {
					return nil, storage.ErrForbidden
				}
			}
			if args.PanelID != "" {
				workspace := s.identity.WorkspaceID
				if h.backend == "android" || n.description.Detail != nil {
					workbench, err := h.root.ReadWorkbench(ctx)
					if err != nil {
						return nil, err
					}
					for _, panel := range workbench.Panels {
						if panel.PanelID == args.PanelID {
							workspace = panel.WorkspaceID
							break
						}
					}
				}
				if err := h.root.RequireWorkspacePanel(ctx, n.target.record.Key(), storage.DialogIdentity{WorkspaceID: workspace, PanelID: args.PanelID, ViewKey: n.description.ViewKey}); err != nil {
					return nil, err
				}
			}
			s.mu.Lock()
			defer s.mu.Unlock()
			if s.navigation != n || n.completed {
				return nil, storage.ErrConflict
			}
			if action == "claim" {
				if n.claimed {
					return nil, storage.ErrConflict
				}
				n.claimed = true
			} else {
				if !args.Failed && !n.claimed {
					return nil, storage.ErrForbidden
				}
				n.completed = true
				n.done <- navigationReply{panel: args.PanelID, target: target, failed: args.Failed}
			}
			if action == "complete" {
				// This receipt acknowledges the handoff; the waiting call owns its subsequent outcome.
				return nil, nil
			}
			return broker.CallEffect{Value: nil, Current: n.current}, nil
		}})
	}
	return definitions
}
