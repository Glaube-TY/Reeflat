package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func calendarReader(b *binding) bool {
	return b != nil && slices.Contains(b.declaration.RequiredCapabilities, "calendar.sources.read")
}

func (h *Host) calendarCaller(ctx context.Context) (*binding, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if !calendarReader(caller) || caller.host != h {
		return nil, storage.ErrForbidden
	}
	return caller, caller.current(ctx)
}

func (h *Host) calendarDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "api.calendar.sources", DomainOperationKey: "read"}, Call: h.listCalendarSources},
		{Descriptor: broker.Descriptor{OperationID: "api.calendar.items", DomainOperationKey: "read"}, Call: h.readCalendarSource},
	}
}

func (h *Host) listCalendarSources(ctx context.Context, input json.RawMessage) (any, error) {
	caller, err := h.calendarCaller(ctx)
	if err != nil {
		return nil, err
	}
	var args struct {
		After string `json:"after,omitempty"`
	}
	if contract.Decode(input, &args) != nil || args.After != "" && !contract.PluginKey(args.After) {
		return nil, errors.New("invalid_argument")
	}
	h.mu.Lock()
	providers := make([]*binding, 0, len(h.bindings))
	for key, provider := range h.bindings {
		if key > args.After && provider != caller && provider.declaration.CalendarSource != "" {
			providers = append(providers, provider)
		}
	}
	h.mu.Unlock()
	slices.SortFunc(providers, func(a, b *binding) int { return strings.Compare(a.record.Key(), b.record.Key()) })
	items := []map[string]any{}
	var next any
	for _, provider := range providers {
		op, _ := provider.declaration.Operation(provider.declaration.CalendarSource)
		if provider.current(ctx) != nil || !h.supports(ctx, provider.declaration.Environments, op.Environments) {
			continue
		}
		if len(items) == 16 {
			next = items[len(items)-1]["key"]
			break
		}
		items = append(items, map[string]any{"key": provider.record.Key(), "name": provider.declaration.Name})
	}
	return map[string]any{"items": items, "nextCursor": next}, caller.current(ctx)
}

func (h *Host) readCalendarSource(ctx context.Context, input json.RawMessage) (any, error) {
	caller, err := h.calendarCaller(ctx)
	if err != nil {
		return nil, err
	}
	var args struct {
		Provider string          `json:"provider"`
		Input    json.RawMessage `json:"input"`
	}
	if len(input) > 8*1024 || contract.Decode(input, &args) != nil || !contract.PluginKey(args.Provider) || len(args.Input) == 0 {
		return nil, errors.New("invalid_argument")
	}
	h.mu.Lock()
	provider := h.bindings[args.Provider]
	h.mu.Unlock()
	if provider == nil || provider == caller || provider.declaration.CalendarSource == "" || provider.current(ctx) != nil {
		return nil, runner.ErrUnavailable
	}
	key := provider.declaration.CalendarSource
	api := h.directory.Bind(caller.session, func(d broker.Descriptor) bool {
		return d.Provider == args.Provider && d.OperationKey == key && d.DomainOperationKey == "read" && provider.current(ctx) == nil
	})
	result, err := api.Invoke(ctx, operationID(args.Provider, key), args.Input)
	return apiReceipt(caller, provider, result, false), err
}
