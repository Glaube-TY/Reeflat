package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type extensionSettings struct {
	directory    string
	installation string
}

type extensionSettingsKey struct{}

func WithExtensionSettings(ctx context.Context, directory, installation string) context.Context {
	return context.WithValue(ctx, extensionSettingsKey{}, extensionSettings{directory, installation})
}

func (h *Host) permitsExtension(record *storage.PluginInstallation) bool {
	return record.Source() == storage.PluginBundled || record.Source() == storage.PluginUser && !h.preparing.Load() && !h.SafeMode() && h.trusted.Load() && h.activationWritable()
}

type trustStatus struct {
	storage.ApplicationPreference[string]
	Context string `json:"context"`
}

func (h *Host) trustPreference(ctx context.Context, state, value string) (trustStatus, error) {
	settings, err := storage.OpenApplicationSettings(h.settings.directory)
	if err != nil {
		return trustStatus{}, err
	}
	defer settings.Close()
	status := trustStatus{Context: h.catalogContext}
	if value == "" {
		status.ApplicationPreference, err = settings.ReadThirdPartyTrust(ctx, h.settings.installation, h.root.SpaceID())
	} else {
		status.ApplicationPreference, err = settings.SetThirdPartyTrust(ctx, h.settings.installation, h.root.SpaceID(), state, value)
	}
	return status, err
}

func (h *Host) extensionTrustDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.extensions.trust.status", DomainOperationKey: "read", Available: h.snapshotAccess}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return h.extensionTrust(ctx, "", "")
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.extensions.trust.set", DomainOperationKey: "write", Available: h.snapshotAccess}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context string `json:"context"`
				State   string `json:"state"`
				Value   string `json:"value"`
			}
			if contract.Decode(input, &request) != nil || request.Value == "" || request.State == "" {
				return nil, errors.New("invalid_argument")
			}
			if request.Context != h.catalogContext {
				return nil, storage.ErrConflict
			}
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			return h.extensionTrust(ctx, request.State, request.Value)
		}},
	}
}

func (h *Host) extensionTrust(ctx context.Context, state, value string) (trustStatus, error) {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.current(ctx); err != nil {
		return trustStatus{}, err
	}
	status, err := h.trustPreference(ctx, state, value)
	if err != nil && value != "" {
		return trustStatus{}, err
	}
	trusted := err == nil && status.Value == "trusted"
	if h.trusted.Load() == trusted {
		return status, err
	}
	if trusted && h.activated.Load() {
		if err := h.reconcileExtensions(ctx); err != nil {
			return status, err
		}
	}
	h.trusted.Store(trusted)
	if h.activated.Load() {
		err = errors.Join(err, h.refreshAfterMutation(ctx, ""))
	}
	return status, err
}
