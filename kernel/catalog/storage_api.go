package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"runtime"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) storageAPIDefinitions() []broker.Definition {
	definitions := []broker.Definition{{Descriptor: broker.Descriptor{OperationID: "platform.storage.describe", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		if string(input) != "{}" {
			return nil, errors.New("invalid_argument")
		}
		return map[string]any{"spaceId": h.root.SpaceID(), "deviceId": h.root.DeviceID(), "storage": "sqlite", "formatVersion": h.root.FormatVersion(), "syncPolicy": storage.SyncStoragePolicy()}, nil
	}}}
	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "system.status", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		if string(input) != "{}" {
			return nil, errors.New("invalid_argument")
		}
		if err := h.current(ctx); err != nil {
			return nil, err
		}
		return map[string]any{"platform": runtime.GOOS, "architecture": runtime.GOARCH, "workspaceReady": true, "storage": "sqlite", "timeUTC": time.Now().UTC().Format(time.RFC3339Nano)}, nil
	}})
	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "system.environment", DomainOperationKey: "read", Description: "Current kernel backend, client frontend and implemented capabilities. Capability availability is not a permission grant.", InputSchema: json.RawMessage(`{"type":"object","properties":{},"required":[],"additionalProperties":false}`), OutputSchema: json.RawMessage(`{"type":"object","properties":{"backend":{"type":"string"},"frontend":{"type":"string"},"os":{"type":"string"},"architecture":{"type":"string"},"capabilities":{"type":"array","items":{"type":"string"}}},"required":["backend","frontend","os","architecture","capabilities"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		if string(input) != "{}" {
			return nil, errors.New("invalid_argument")
		}
		if err := h.current(ctx); err != nil {
			return nil, err
		}
		return h.environment(ctx), nil
	}})
	for _, action := range []string{"discover", "invoke"} {
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.storage." + action, DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				PluginKey   string          `json:"pluginKey"`
				OperationID string          `json:"operationId,omitempty"`
				Input       json.RawMessage `json:"input,omitempty"`
			}
			if len(input) > 2*1024*1024 || contract.Decode(input, &args) != nil || !contract.PluginKey(args.PluginKey) {
				return nil, errors.New("invalid_argument")
			}
			h.mu.Lock()
			binding := h.bindings[args.PluginKey]
			h.mu.Unlock()
			if binding == nil || binding.current(ctx) != nil {
				return nil, storage.ErrForbidden
			}
			api := h.directory.Bind(binding.session, func(d broker.Descriptor) bool {
				return d.Provider == "" && (strings.HasPrefix(d.OperationID, "files.") || strings.HasPrefix(d.OperationID, "data.") || strings.HasPrefix(d.OperationID, "config."))
			})
			ctx = broker.WithCurrent(context.WithValue(ctx, pluginBindingKey{}, binding), binding.current)
			if action == "discover" {
				return api.Discover(ctx), nil
			}
			if len(args.Input) == 0 {
				return nil, errors.New("invalid_argument")
			}
			for _, op := range api.Discover(ctx) {
				if op.OperationID == args.OperationID {
					result, err := api.Invoke(ctx, args.OperationID, args.Input)
					return broker.CallEffect{Value: result, MayWrite: op.DomainOperationKey == "write", Current: binding.current}, err
				}
			}
			return nil, storage.ErrForbidden
		}})
	}
	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.local-api.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		if string(input) != "{}" {
			return nil, errors.New("invalid_argument")
		}
		return h.root.ReadLocalAPI(ctx, h.device)
	}})
	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.local-api.configure", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		var args struct {
			State         string `json:"state"`
			Enabled       bool   `json:"enabled"`
			Port          int    `json:"port"`
			Rotate        bool   `json:"rotate"`
			RemoteEnabled *bool  `json:"remoteEnabled"`
		}
		if len(input) > 4096 || contract.Decode(input, &args) != nil {
			return nil, errors.New("invalid_argument")
		}
		return h.configureServiceNetwork(ctx, args.State, args.Enabled, args.Port, args.Rotate, args.RemoteEnabled)
	}})

	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.storage.choose", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		var args struct {
			PluginKey      string `json:"pluginKey"`
			InstallationID string `json:"installationId"`
			Revision       int64  `json:"revision"`
			Purpose        string `json:"purpose"`
			Replace        string `json:"replace,omitempty"`
		}
		if contract.Decode(input, &args) != nil || args.Purpose != "import" && args.Purpose != "export" || args.Replace != "" && !contract.IsID(args.Replace) {
			return nil, errors.New("invalid_argument")
		}
		h.mu.Lock()
		binding := h.bindings[args.PluginKey]
		h.mu.Unlock()
		if contract.IsReadOnly(ctx) || broker.Transport(ctx) != "" || binding == nil || binding.record.ID() != args.InstallationID || binding.record.Revision() != args.Revision || binding.current(ctx) != nil {
			return nil, storage.ErrForbidden
		}
		selector, ok := h.system.(platform.ResourceSelector)
		if !ok || !slices.Contains(h.environment(ctx).Capabilities, "system.resources.select") {
			return nil, platform.ErrUnavailable
		}
		names := binding.declaration.Name
		directory, err := selector.SelectResourceDirectory(broker.WithCurrent(ctx, binding.current), platform.ResourceSelection{PluginKey: args.PluginKey, NameEN: names["en"], NameZH: names["zh"], Purpose: args.Purpose})
		if err != nil || directory == nil {
			return nil, err
		}
		if err := binding.current(ctx); err != nil {
			return nil, err
		}
		return binding.session.SetExternalFileGrant(ctx, *directory, args.Purpose == "export", args.Replace)
	}})
	definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.storage.revoke", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		var args struct {
			PluginKey string `json:"pluginKey"`
			ID        string `json:"id"`
		}
		if contract.Decode(input, &args) != nil {
			return nil, errors.New("invalid_argument")
		}
		h.mu.Lock()
		binding := h.bindings[args.PluginKey]
		h.mu.Unlock()
		if broker.Transport(ctx) != "" || binding == nil || binding.current(ctx) != nil {
			return nil, storage.ErrForbidden
		}
		return nil, binding.session.RevokeExternalFileGrant(ctx, args.ID)
	}})
	return definitions
}
