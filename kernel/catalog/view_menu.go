package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type viewMenu struct {
	id      string
	keys    []string
	input   json.RawMessage
	expires time.Time
}
type ViewMenuItem struct {
	Key      string            `json:"key"`
	Title    map[string]string `json:"title"`
	Group    string            `json:"group"`
	Disabled bool              `json:"disabled"`
}
type ViewMenuDescription struct {
	ID    string         `json:"id"`
	Items []ViewMenuItem `json:"items"`
}

func (lease *ViewLease) menuAPI() *broker.Broker {
	source := lease.surface.source
	return source.host.directory.Bind(source.session, func(d broker.Descriptor) bool {
		return d.Provider == source.record.Key() && slices.ContainsFunc(lease.declaration.Menus, func(m contract.PluginMenu) bool { return m.OperationKey == d.OperationKey })
	})
}
func (lease *ViewLease) OpenMenu(ctx context.Context, keys []string, input json.RawMessage) (ViewMenuDescription, error) {
	if len(keys) == 0 || len(keys) > 32 || len(input) > 14000 || !json.Valid(input) {
		return ViewMenuDescription{}, errors.New("invalid_argument")
	}
	if err := lease.surface.current(ctx); err != nil {
		return ViewMenuDescription{}, err
	}
	selected := map[string]bool{}
	for _, key := range keys {
		if selected[key] || !slices.ContainsFunc(lease.declaration.Menus, func(m contract.PluginMenu) bool { return m.Key == key }) {
			return ViewMenuDescription{}, errors.New("invalid_argument")
		}
		selected[key] = true
	}
	available := lease.menuAPI().Discover(lease.interactionContext(ctx))
	id, err := contract.NewID()
	if err != nil {
		return ViewMenuDescription{}, err
	}
	result := ViewMenuDescription{ID: id, Items: []ViewMenuItem{}}
	for _, menu := range lease.declaration.Menus {
		if selected[menu.Key] {
			enabled := slices.ContainsFunc(available, func(d broker.Descriptor) bool { return d.OperationKey == menu.OperationKey })
			result.Items = append(result.Items, ViewMenuItem{Key: menu.Key, Title: menu.Title, Group: menu.Group, Disabled: !enabled})
		}
	}
	lease.menuMu.Lock()
	defer lease.menuMu.Unlock()
	if err := lease.surface.current(ctx); err != nil {
		return ViewMenuDescription{}, err
	}
	lease.menu = &viewMenu{id: id, keys: slices.Clone(keys), input: bytes.Clone(input), expires: time.Now().Add(time.Minute)}
	return result, nil
}
func (lease *ViewLease) CloseMenu(id string) {
	lease.menuMu.Lock()
	defer lease.menuMu.Unlock()
	if lease.menu != nil && lease.menu.id == id {
		lease.menu = nil
	}
}
func (lease *ViewLease) InvokeMenu(ctx context.Context, id, key string) (any, error) {
	lease.menuMu.Lock()
	menu := lease.menu
	if menu == nil || menu.id != id || !time.Now().Before(menu.expires) || !slices.Contains(menu.keys, key) {
		lease.menuMu.Unlock()
		return nil, errors.New("plugin_ui_unavailable")
	}
	// Consume the original selection before dispatch; uncertain writes are never replayed.
	lease.menu = nil
	lease.menuMu.Unlock()
	for _, declaration := range lease.declaration.Menus {
		if declaration.Key != key {
			continue
		}
		operation, _ := lease.surface.source.declaration.Operation(declaration.OperationKey)
		value, err := lease.menuAPI().Invoke(lease.interactionContext(ctx), operationID(lease.surface.source.record.Key(), operation.Key), menu.input)
		return broker.CallEffect{Value: map[string]any{"key": key, "result": value}, MayWrite: operation.DomainOperationKey == "write", Current: lease.surface.current}, err
	}
	return nil, errors.New("invalid_argument")
}
func (h *Host) viewMenuDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.views.menu.open", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				SurfaceID string          `json:"surfaceId"`
				Keys      []string        `json:"keys"`
				Input     json.RawMessage `json:"input"`
			}
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			lease, err := h.clientView(ctx, request.SurfaceID)
			if err != nil {
				return nil, err
			}
			return lease.OpenMenu(ctx, request.Keys, request.Input)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.menu.invoke", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				SurfaceID string `json:"surfaceId"`
				ID        string `json:"id"`
				Key       string `json:"key"`
			}
			if contract.Decode(input, &request) != nil || !contract.IsID(request.ID) || !contract.PluginKey(request.Key) {
				return nil, errors.New("invalid_argument")
			}
			lease, err := h.clientView(ctx, request.SurfaceID)
			if err != nil {
				return nil, err
			}
			return lease.InvokeMenu(ctx, request.ID, request.Key)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.menu.close", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				SurfaceID string `json:"surfaceId"`
				ID        string `json:"id"`
			}
			if contract.Decode(input, &request) != nil || !contract.IsID(request.ID) {
				return nil, errors.New("invalid_argument")
			}
			lease, err := h.clientView(ctx, request.SurfaceID)
			if err != nil {
				return nil, err
			}
			lease.CloseMenu(request.ID)
			return nil, nil
		}},
	}
}
