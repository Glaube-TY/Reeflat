package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) appearanceDefinitions() []broker.Definition {
	return []broker.Definition{{Descriptor: broker.Descriptor{OperationID: "platform.plugins.resources.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		var request struct {
			configurationTarget
			Path string `json:"path"`
			Icon string `json:"icon"`
		}
		if len(input) > 2048 || contract.Decode(input, &request) != nil || (request.Icon == "" && !contract.ResourcePath(request.Path) || request.Icon != "" && (!contract.PluginKey(request.Icon) || len(request.Icon) > 64 || request.Path != "")) || !contract.PluginKey(request.Key) || !contract.IsID(request.InstallationID) || request.InstallationRevision < 0 {
			return nil, errors.New("invalid_argument")
		}
		if request.Context != h.catalogContext {
			return nil, storage.ErrConflict
		}
		h.mu.Lock()
		b := h.bindings[request.Key]
		h.mu.Unlock()
		if b == nil || b.record.ID() != request.InstallationID || b.record.Revision() != request.InstallationRevision {
			return nil, storage.ErrConflict
		}
		if err := b.current(ctx); err != nil {
			return nil, err
		}
		a := b.declaration.Appearance
		if a != nil && request.Icon != "" {
			request.Path = a.Icons[request.Icon]
		}
		if a == nil || !slices.Contains(a.Resources, request.Path) {
			return nil, storage.ErrForbidden
		}
		pkg, err := h.packageFor(ctx, b.record)
		if err != nil {
			return nil, err
		}
		data, ok := pkg.Resource(request.Path)
		if !ok {
			return nil, storage.ErrIncompatible
		}
		return broker.CallEffect{Value: map[string]any{"mime": contract.AppearanceResourceMIME(request.Path), "base64": base64.StdEncoding.EncodeToString(data)}, Current: b.current}, nil
	}}}
}
