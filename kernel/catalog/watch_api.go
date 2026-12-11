package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type watchRequest struct {
	Slot      *int            `json:"slot"`
	ID        string          `json:"subscriptionId"`
	Provider  string          `json:"provider"`
	API       string          `json:"apiContractKey"`
	Operation string          `json:"operationId"`
	Input     json.RawMessage `json:"input"`
}
type watchIdentity struct {
	Slot *int   `json:"slot"`
	ID   string `json:"subscriptionId"`
}

func validWatchIdentity(slot *int, id string) bool {
	return slot != nil && *slot >= 0 && *slot < 16 && contract.IsID(id)
}
func (h *Host) sourceBinding(ctx context.Context) (*binding, error) {
	source, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if source == nil || source.host != h {
		return nil, storage.ErrForbidden
	}
	if err := source.current(ctx); err != nil {
		return nil, err
	}
	return source, nil
}
func (h *Host) startWatch(ctx context.Context, input json.RawMessage, eventOnly bool) (any, error) {
	if runner.IsWatchCallback(ctx) {
		return nil, storage.ErrForbidden
	}
	var args watchRequest
	if len(input) > runner.MaxResult-512 {
		return nil, storage.ErrBodyTooLarge
	}
	if contract.Decode(input, &args) != nil || !validWatchIdentity(args.Slot, args.ID) || len(args.Input) == 0 || !contract.OperationID(args.Operation) {
		return nil, errors.New("invalid_argument")
	}
	source, provider, api, err := h.apiBinding(contract.WithReadOnly(ctx), args.Provider, args.API)
	if err != nil {
		return nil, err
	}
	if !slices.Contains(provider.declaration.RequiredCapabilities, "api.changes.publish") {
		return nil, storage.ErrForbidden
	}
	found := false
	for _, operation := range api.Discover(contract.WithReadOnly(ctx)) {
		if operation.OperationID == args.Operation && operation.DomainOperationKey == "read" {
			found = true
			break
		}
	}
	if !found {
		return nil, storage.ErrForbidden
	}
	if err := h.background.start(); err != nil {
		return nil, err
	}
	w := &apiWatch{hub: h.background, source: source, provider: provider, slot: *args.Slot, id: args.ID, api: args.API, operation: args.Operation, input: bytes.Clone(args.Input), eventOnly: eventOnly}
	hub := h.background
	hub.mu.Lock()
	if hub.closed || len(hub.slots) >= 256 {
		hub.mu.Unlock()
		return nil, runner.ErrUnavailable
	}
	key := watchKey{source, *args.Slot}
	if hub.slots[key] != nil {
		hub.mu.Unlock()
		return nil, storage.ErrConflict
	}
	hub.slots[key] = w
	hub.mu.Unlock()
	var initial json.RawMessage = json.RawMessage("null")
	var projection watchProjection
	if !eventOnly {
		projection, err = w.projection(contract.WithReadOnly(ctx))
		initial = projection.value
	}
	if err == nil {
		err = w.current(ctx)
	}
	if err != nil {
		w.close("")
		return nil, err
	}
	hub.mu.Lock()
	w.last = bytes.Clone(initial)
	w.lastScope = projection.scope
	w.ready = true
	w.scheduleLocked()
	hub.mu.Unlock()
	return broker.CallEffect{Value: map[string]any{"value": initial}, Current: func(ctx context.Context) error {
		if projection.current != nil {
			if err := projection.current(ctx); err != nil {
				return err
			}
		}
		return w.current(ctx)
	}}, nil
}
func (h *Host) watchDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "api.watch", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) { return h.startWatch(ctx, input, false) }},
		{Descriptor: broker.Descriptor{OperationID: "api.event.watch", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) { return h.startWatch(ctx, input, true) }},
		{Descriptor: broker.Descriptor{OperationID: "api.unwatch", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args watchIdentity
			if contract.Decode(input, &args) != nil || !validWatchIdentity(args.Slot, args.ID) {
				return nil, errors.New("invalid_argument")
			}
			source, err := h.sourceBinding(ctx)
			if err != nil {
				return nil, err
			}
			h.background.mu.Lock()
			w := h.background.slots[watchKey{source, *args.Slot}]
			h.background.mu.Unlock()
			if w != nil && w.id == args.ID {
				w.close("")
			}
			return true, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "api.watch.current", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args watchIdentity
			if contract.Decode(input, &args) != nil || !validWatchIdentity(args.Slot, args.ID) {
				return nil, errors.New("invalid_argument")
			}
			source, err := h.sourceBinding(ctx)
			if err != nil {
				return nil, err
			}
			h.background.mu.Lock()
			w := h.background.slots[watchKey{source, *args.Slot}]
			h.background.mu.Unlock()
			if w == nil || w.id != args.ID {
				return nil, runner.ErrUnavailable
			}
			if err := w.current(ctx); err != nil {
				return nil, err
			}
			return true, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "api.event.publish", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			source, err := h.sourceBinding(ctx)
			if err != nil {
				return nil, err
			}
			if !slices.Contains(source.declaration.RequiredCapabilities, "api.changes.publish") {
				return nil, storage.ErrForbidden
			}
			var args struct {
				API       string          `json:"apiContractKey"`
				Operation string          `json:"operationKey"`
				Value     json.RawMessage `json:"value"`
			}
			if len(input) > runner.MaxResult-512 {
				return nil, storage.ErrBodyTooLarge
			}
			if contract.Decode(input, &args) != nil || !contract.PluginKey(args.API) || !contract.PluginKey(args.Operation) || len(args.Value) == 0 {
				return nil, errors.New("invalid_argument")
			}
			operation, ok := source.declaration.Operation(args.Operation)
			if !ok || operation.DomainOperationKey != "read" {
				return nil, storage.ErrForbidden
			}
			published := false
			for _, api := range source.declaration.ProvidedAPIs {
				if api.APIContractKey == args.API && slices.Contains(api.Operations, args.Operation) {
					published = true
				}
			}
			if !published {
				return nil, storage.ErrForbidden
			}
			var value struct {
				Value any `json:"value"`
			}
			if contract.Decode(append(append([]byte("{\"value\":"), args.Value...), '}'), &value) != nil || !operation.OutputSchema.Accepts(value.Value) {
				return nil, errors.New("invalid_argument")
			}
			payload, err := contract.CanonicalJSON(value.Value)
			if err != nil {
				return nil, err
			}
			if len(payload) > 8192 {
				return nil, storage.ErrBodyTooLarge
			}
			hub := h.background
			hub.mu.Lock()
			overflow := []*apiWatch{}
			for _, watch := range hub.slots {
				if !watch.eventOnly || watch.provider != source || watch.api != args.API || watch.operation != operationID(source.record.Key(), args.Operation) {
					continue
				}
				if len(watch.events) >= 8 {
					overflow = append(overflow, watch)
					continue
				}
				watch.events = append(watch.events, bytes.Clone(payload))
				watch.scheduleLocked()
			}
			hub.mu.Unlock()
			for _, watch := range overflow {
				watch.close("plugin_event_overflow")
			}
			return broker.CallEffect{Value: nil, MayWrite: true, Current: source.current}, nil
		}},
	}
}
