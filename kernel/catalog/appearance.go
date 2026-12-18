package catalog

import (
	"bytes"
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
		if b == nil && request.Path != "" {
			return h.inactiveAppIcon(ctx, request.configurationTarget, request.Path)
		}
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
		if request.Path == "" || request.Path != b.declaration.AppIcon && (a == nil || !slices.Contains(a.Resources, request.Path)) {
			return nil, storage.ErrForbidden
		}
		pkg, err := h.packageFor(ctx, b.record)
		if err != nil {
			return nil, err
		}
		return imageOrThemeResource(pkg, request.Path, b.current)
	}}}
}

func (h *Host) inactiveAppIcon(ctx context.Context, target configurationTarget, path string) (any, error) {
	current := func(ctx context.Context) (*storage.PluginInstallation, error) {
		if err := h.current(ctx); err != nil {
			return nil, err
		}
		if !h.activated.Load() || h.SafeMode() || h.extensionBlocked(target.Key) {
			return nil, storage.ErrForbidden
		}
		record, err := h.selected(ctx, target.Key)
		if err != nil {
			return nil, err
		}
		if record == nil || !record.Installed() || record.ID() != target.InstallationID || record.Revision() != target.InstallationRevision {
			return nil, storage.ErrConflict
		}
		if !h.permitsExtension(record) || h.AutoActivationSuppressed(record.Key(), record.Digest()) {
			return nil, storage.ErrForbidden
		}
		return record, nil
	}
	record, err := current(ctx)
	if err != nil {
		return nil, err
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil || declaration.AppIcon != path {
		return nil, storage.ErrForbidden
	}
	var pkg *contract.PackageEnvelope
	if record.Source() == storage.PluginBundled {
		h.mu.Lock()
		pkg = h.bundled[target.Key]
		h.mu.Unlock()
		if pkg == nil || pkg.Digest() != record.Digest() || !bytes.Equal(pkg.Declaration(), record.Descriptor()) {
			return nil, storage.ErrConflict
		}
	} else {
		pkg, err = h.packageFor(ctx, record)
		if err != nil {
			return nil, err
		}
	}
	return imageOrThemeResource(pkg, path, func(ctx context.Context) error {
		_, err := current(ctx)
		return err
	})
}

func imageOrThemeResource(pkg *contract.PackageEnvelope, path string, current func(context.Context) error) (any, error) {
	content, ok := pkg.Resource(path)
	if !ok {
		return nil, storage.ErrIncompatible
	}
	return broker.CallEffect{Value: map[string]any{"mime": contract.AppearanceResourceMIME(path), "base64": base64.StdEncoding.EncodeToString(content)}, Current: current}, nil
}
