package catalog

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) panelScope(ctx context.Context, panel *storage.DialogIdentity) (*binding, storage.DialogIdentity, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if caller == nil || caller.host != h {
		return nil, storage.DialogIdentity{}, storage.ErrForbidden
	}
	if err := caller.current(ctx); err != nil {
		return nil, storage.DialogIdentity{}, err
	}
	surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
	if panel != nil {
		if mobileFrontend(ctx) {
			return nil, storage.DialogIdentity{}, storage.ErrForbidden
		}
		return caller, *panel, nil
	}
	if surface == nil || surface.source != caller || surface.view == nil {
		return nil, storage.DialogIdentity{}, errUIUnavailable
	}
	if err := surface.current(ctx); err != nil {
		return nil, storage.DialogIdentity{}, err
	}
	return caller, surface.identity, nil
}
func (h *Host) panelPreferencesDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "ui.view.state.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Panel *storage.DialogIdentity `json:"panel,omitempty"`
			}
			if !systemInput(input, &args, "panel") {
				return nil, platform.ErrInvalid
			}
			caller, panel, err := h.panelScope(ctx, args.Panel)
			if err != nil {
				return nil, err
			}
			return caller.session.ReadPanelPreferences(ctx, panel)
		}},
		{Descriptor: broker.Descriptor{OperationID: "ui.view.state.write", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Panel *storage.DialogIdentity `json:"panel,omitempty"`
				State string                  `json:"state"`
				Value json.RawMessage         `json:"value"`
			}
			if !systemInput(input, &args, "panel", "state", "value") {
				return nil, platform.ErrInvalid
			}
			caller, panel, err := h.panelScope(ctx, args.Panel)
			if err != nil {
				return nil, err
			}
			return caller.session.SetPanelPreferences(ctx, panel, args.State, args.Value)
		}},
	}
}
