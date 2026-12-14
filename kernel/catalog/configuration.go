package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type configurationTarget struct {
	Context              string `json:"context"`
	Key                  string `json:"key"`
	InstallationID       string `json:"installationId"`
	InstallationRevision int64  `json:"installationRevision"`
}

const managedConfigurationProperties = `"context":{"type":"string"},"key":{"type":"string"},"installationId":{"type":"string"},"installationRevision":{"type":"integer"}`

type managedConfigurationField struct {
	Key   string            `json:"key"`
	Kind  string            `json:"kind"`
	Label map[string]string `json:"label"`
}

func (h *Host) configurationBinding(ctx context.Context, request configurationTarget, allowFaultedRead bool) (*storage.Session, *contract.PluginDeclaration, error) {
	if err := h.current(ctx); err != nil {
		return nil, nil, err
	}
	if !contract.PluginKey(request.Key) || !contract.IsID(request.InstallationID) || request.InstallationRevision < 0 {
		return nil, nil, errors.New("invalid_argument")
	}
	if request.Context != h.catalogContext {
		return nil, nil, storage.ErrConflict
	}
	record, err := h.selected(ctx, request.Key)
	if err != nil {
		return nil, nil, err
	}
	if record == nil || !record.Installed() || record.ID() != request.InstallationID || record.Revision() != request.InstallationRevision ||
		!h.admissible(record, allowFaultedRead) || h.AutoActivationSuppressed(request.Key, record.Digest()) {
		return nil, nil, storage.ErrConflict
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil {
		return nil, nil, err
	}
	session, err := h.root.BindPlugin(ctx, record, false, false)
	if err != nil {
		return nil, nil, err
	}
	if !session.ConfigurationAllowed() {
		return nil, nil, storage.ErrForbidden
	}
	return session, declaration, nil
}
func (h *Host) configurationDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.configuration.read", DomainOperationKey: "read",
			Description: "Read the installed plugin's declared configuration and current revision.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{` + managedConfigurationProperties + `},"required":["context","key","installationId","installationRevision"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request configurationTarget
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			session, declaration, err := h.configurationBinding(ctx, request, true)
			if err != nil {
				return nil, err
			}
			api := h.directory.Bind(session, func(d broker.Descriptor) bool { return d.Provider == "" && d.OperationID == "config.read" })
			snapshot, err := api.Invoke(ctx, "config.read", json.RawMessage("null"))
			if err != nil {
				return nil, err
			}
			fields := []managedConfigurationField{}
			for _, field := range declaration.Configuration {
				fields = append(fields, managedConfigurationField{field.Key, field.Kind, field.Label})
			}
			return broker.CallEffect{Value: map[string]any{"fields": fields, "snapshot": snapshot}, Current: func(ctx context.Context) error { return errors.Join(h.current(ctx), session.Current()) }}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.configuration.write", DomainOperationKey: "write",
			Description: "Set the installed plugin's configuration using its current configuration revision and original request ID.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{` + managedConfigurationProperties + `,"revision":{"type":"integer"},"requestId":{"type":"string"},"values":{"type":"object"}},"required":["context","key","installationId","installationRevision","revision","requestId","values"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				configurationTarget
				RequestID string         `json:"requestId"`
				Revision  *int64         `json:"revision"`
				Values    map[string]any `json:"values"`
			}
			if len(input) > 32768 || contract.Decode(input, &request) != nil || request.Revision == nil || request.Values == nil {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			session, _, err := h.configurationBinding(ctx, request.configurationTarget, false)
			if err != nil {
				return nil, err
			}
			api := h.directory.Bind(session, func(d broker.Descriptor) bool { return d.Provider == "" && d.OperationID == "config.write" })
			frame, err := contract.MarshalJSON(storage.ConfigurationWriteRequest{RequestID: request.RequestID, Revision: *request.Revision, Values: request.Values})
			if err != nil {
				return nil, err
			}
			h.mu.Lock()
			source := h.bindings[request.Key]
			h.mu.Unlock()
			if source != nil && source.current(ctx) == nil {
				source.busy.Add(1)
				defer source.finishCall()
			} else {
				source = nil
			}
			result, err := api.Invoke(ctx, "config.write", frame)
			if err != nil {
				if source != nil && errors.Is(err, storage.ErrUnknown) {
					source.dirty.Store(true)
				}
				return nil, err
			}
			effect, ok := result.(broker.ConfigurationEffect)
			if !ok {
				return nil, storage.ErrUnknown
			}
			if effect.Changed && source != nil && source.current(ctx) == nil {
				source.dirty.Store(true)
				source.mu.Lock()
				service := source.service
				source.mu.Unlock()
				if service != nil {
					event, err := contract.MarshalJSON(effect.Snapshot)
					if err != nil {
						return nil, storage.ErrUnknown
					}
					if _, err := service.DeliverConfiguration(ctx, event); err != nil {
						source.settleRuntime(service)
						return nil, errors.Join(storage.ErrUnknown, err)
					}
				}
			}
			return broker.CallEffect{Value: effect.Snapshot, MayWrite: true, Current: func(ctx context.Context) error { return errors.Join(h.current(ctx), session.Current()) }}, nil
		}},
	}
}
