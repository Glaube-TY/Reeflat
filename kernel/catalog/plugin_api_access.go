package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type pluginAPIAccessRow struct {
	Key            string            `json:"key"`
	Name           map[string]string `json:"name"`
	InstallationID string            `json:"installationId"`
	Revision       int64             `json:"installationRevision"`
	Enabled        bool              `json:"enabled"`
	External       bool              `json:"external"`
}
type pluginAPIAccessResult struct {
	Enabled            bool                 `json:"enabled"`
	State              string               `json:"state"`
	Context            string               `json:"context"`
	Plugins            []pluginAPIAccessRow `json:"plugins"`
	DisabledOperations []string             `json:"disabledOperations"`
	PlatformOperations []string             `json:"platformOperations"`
}

func (h *Host) externalPluginAllowed(ctx context.Context, record *storage.PluginInstallation, operation string) bool {
	if broker.Transport(ctx) == "" {
		return true
	}
	return h.pluginAPIAllowed(record.ID(), operation)
}

func (h *Host) pluginAPIAllowed(installationID, operation string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.apiAccess.Allows(installationID, operation)
}

func pluginAPIScope(declaration *contract.PluginDeclaration) (provided, external bool) {
	for _, api := range declaration.ProvidedAPIs {
		if len(api.Operations) == 0 {
			continue
		}
		provided = true
		if slices.Contains(api.Transports, "http") || slices.Contains(api.Transports, "mcp") {
			return true, true
		}
	}
	return provided, false
}

func (h *Host) apiAccessResult(value storage.PluginAPIAccess) pluginAPIAccessResult {
	h.mu.Lock()
	previous := h.apiAccess
	h.apiAccess = &value
	result := pluginAPIAccessResult{Enabled: value.Enabled, State: value.State, Context: h.catalogContext, Plugins: []pluginAPIAccessRow{},
		DisabledOperations: append([]string{}, value.DisabledOperations...),
		PlatformOperations: append([]string{}, value.PlatformOperations...),
	}
	for _, source := range h.bindings {
		if provided, external := pluginAPIScope(source.declaration); provided {
			result.Plugins = append(result.Plugins, pluginAPIAccessRow{Key: source.record.Key(), Name: source.declaration.Name, InstallationID: source.record.ID(), Revision: source.record.Revision(), Enabled: !slices.Contains(value.Disabled, source.record.ID()), External: external})
		}
	}
	h.mu.Unlock()
	if previous == nil || previous.State != value.State {
		if previous != nil && (previous.Enabled && !value.Enabled ||
			containsNewAccessValue(value.Disabled, previous.Disabled) ||
			containsNewAccessValue(value.DisabledOperations, previous.DisabledOperations) ||
			containsNewAccessValue(previous.PlatformOperations, value.PlatformOperations)) {
			h.agent.CancelActiveRuns()
		}
		h.background.mu.Lock()
		h.background.signalSubscriptionsLocked(nil, "")
		h.background.mu.Unlock()
	}
	slices.SortFunc(result.Plugins, func(a, b pluginAPIAccessRow) int {
		if a.Key < b.Key {
			return -1
		}
		if a.Key > b.Key {
			return 1
		}
		return 0
	})
	return result
}
func containsNewAccessValue(current, previous []string) bool {
	return slices.ContainsFunc(current, func(value string) bool { return !slices.Contains(previous, value) })
}

func setAccessValue(values []string, key string, included bool) []string {
	result := slices.DeleteFunc(values, func(value string) bool { return value == key })
	if included {
		result = append(result, key)
	}
	return result
}

func (h *Host) pluginAPIAccessDefinitions() []broker.Definition {
	output := json.RawMessage(`{"type":"object","properties":{"enabled":{"type":"boolean"},"state":{"type":"string"},"context":{"type":"string"},"disabledOperations":{"type":"array","items":{"type":"string"}},"platformOperations":{"type":"array","items":{"type":"string"}},"plugins":{"type":"array","items":{"type":"object","properties":{"key":{"type":"string"},"name":{"type":"object","properties":{"en":{"type":"string"},"zh":{"type":"string"}},"required":["en","zh"],"additionalProperties":false},"installationId":{"type":"string","format":"uuid"},"installationRevision":{"type":"integer","minimum":0},"enabled":{"type":"boolean"},"external":{"type":"boolean"}},"required":["key","name","installationId","installationRevision","enabled","external"],"additionalProperties":false}}},"required":["enabled","state","context","plugins","disabledOperations","platformOperations"],"additionalProperties":false}`)
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.api-access.read", DomainOperationKey: "read", Description: "Read this device's plugin API access for the AI assistant and external transports.", InputSchema: json.RawMessage(`{"type":"object","properties":{},"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			value, err := h.root.ReadPluginAPIAccess(ctx, h.device)
			if err != nil {
				return nil, err
			}
			return h.apiAccessResult(value), nil
		}},
		h.apiAccessOperationsDefinition(),
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.api-access.configure", DomainOperationKey: "write", Description: "Set an API access scope using current catalog identity and CAS state. A platform operation uses only its operation ID.", InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"state":{"type":"string"},"enabled":{"type":"boolean"},"key":{"type":"string"},"operation":{"type":"string"},"installationId":{"type":"string","format":"uuid"},"installationRevision":{"type":"integer","minimum":0}},"required":["context","state","enabled"],"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Context        string `json:"context"`
				State          string `json:"state"`
				Enabled        *bool  `json:"enabled"`
				Key            string `json:"key"`
				Operation      string `json:"operation"`
				InstallationID string `json:"installationId"`
				Revision       *int64 `json:"installationRevision"`
			}
			if len(input) > 16384 || contract.Decode(input, &args) != nil || args.Enabled == nil {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			h.mu.Lock()
			current := h.catalogContext
			source := h.bindings[args.Key]
			h.mu.Unlock()
			if args.Context != current {
				return nil, storage.ErrConflict
			}
			previous, err := h.root.ReadPluginAPIAccess(ctx, h.device)
			if err != nil {
				return nil, err
			}
			updated := previous
			if args.Key == "" {
				if args.InstallationID != "" || args.Revision != nil {
					return nil, errors.New("invalid_argument")
				}
				if args.Operation == "" {
					updated.Enabled = *args.Enabled
				} else {
					if !slices.ContainsFunc(h.agentPlatformOperations(ctx), func(descriptor broker.Descriptor) bool {
						return descriptor.OperationID == args.Operation && descriptor.OperationID != workspaceReceiptOperation
					}) {
						return nil, storage.ErrForbidden
					}
					updated.PlatformOperations = setAccessValue(updated.PlatformOperations, args.Operation, *args.Enabled)
				}
			} else {
				if !contract.PluginKey(args.Key) || !contract.IsID(args.InstallationID) || args.Revision == nil || *args.Revision < 0 {
					return nil, errors.New("invalid_argument")
				}
				if source == nil || source.record.ID() != args.InstallationID || source.record.Revision() != *args.Revision || source.current(ctx) != nil {
					return nil, storage.ErrConflict
				}
				if provided, _ := pluginAPIScope(source.declaration); !provided {
					return nil, storage.ErrForbidden
				}
				if args.Operation == "" {
					updated.Disabled = setAccessValue(updated.Disabled, args.InstallationID, !*args.Enabled)
				} else {
					if !declaresPluginAPI(source.declaration, args.Operation) {
						return nil, storage.ErrForbidden
					}
					scope := args.InstallationID + "/" + args.Operation
					updated.DisabledOperations = setAccessValue(updated.DisabledOperations, scope, !*args.Enabled)
				}
			}
			value, err := h.root.SetPluginAPIAccess(ctx, h.device, args.State, updated)
			if err != nil {
				if errors.Is(err, storage.ErrUnknown) {
					h.mu.Lock()
					h.apiAccess = nil
					h.mu.Unlock()
					h.agent.CancelActiveRuns()
					h.background.mu.Lock()
					h.background.signalSubscriptionsLocked(nil, "")
					h.background.mu.Unlock()
				}
				return nil, err
			}
			return h.apiAccessResult(value), nil
		}},
	}
}
