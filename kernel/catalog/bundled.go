package catalog

import (
	"bytes"
	"context"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

var builtinKeys = []string{"welcome", "notes", "tasks", "launcher", "files", "calendar", "accounting", "journal", "capsules", "assistant"}

func (h *Host) registerBundled(ctx context.Context, records []*storage.PluginInstallation, packages []*contract.PackageEnvelope) ([]*storage.PluginInstallation, error) {
	if len(packages) == 0 {
		return records, nil
	}
	if contract.IsReadOnly(ctx) {
		return nil, storage.ErrForbidden
	}
	for _, pkg := range packages {
		if pkg == nil {
			return nil, errors.New("invalid_argument")
		}
		declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
		if err != nil {
			return nil, err
		}
		if !slices.Contains(builtinKeys, declaration.Key) || h.bundled[declaration.Key] != nil {
			return nil, storage.ErrConflict
		}
		if err := supported(declaration); err != nil {
			return nil, err
		}
		if err := h.root.RequirePluginStorage(declaration); err != nil {
			if errors.Is(err, contract.ErrUnsupportedDeclaration) {
				continue
			}
			return nil, err
		}
		h.bundled[declaration.Key] = pkg
	}
	selectionChanged := false
	for _, key := range builtinKeys {
		pkg := h.bundled[key]
		if pkg == nil {
			continue
		}
		var previous *storage.PluginInstallation
		for _, record := range records {
			if record.Key() == key {
				previous = record
				break
			}
		}
		descriptor := pkg.Declaration()
		if previous != nil && previous.Source() == storage.PluginBundled && previous.Installed() &&
			previous.Digest() == pkg.Digest() && bytes.Equal(previous.Descriptor(), descriptor) {
			continue
		}
		if _, err := h.root.RegisterBundled(ctx, h.device, descriptor, pkg.Digest(), previous); err != nil {
			return nil, err
		}
		selectionChanged = true
	}
	if !selectionChanged {
		return records, ctx.Err()
	}
	return h.root.PluginInstallations(ctx, h.device)
}
func (h *Host) available(record *storage.PluginInstallation) bool {
	if h.extensionBlocked(record.Key()) {
		return false
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil || declaration.Environments != nil && len(declaration.Environments.Backends) > 0 && !slices.Contains(declaration.Environments.Backends, h.backend) {
		return false
	}
	if record.Source() == storage.PluginUser {
		declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
		if err != nil {
			return false
		}
		for _, view := range declaration.Views {
			if view.Kind == "component" {
				return false
			}
		}
		return true
	}
	pkg := h.bundled[record.Key()]
	return record.Source() == storage.PluginBundled && pkg != nil && pkg.Digest() == record.Digest() && bytes.Equal(pkg.Declaration(), record.Descriptor())
}
func (h *Host) packageFor(ctx context.Context, record *storage.PluginInstallation) (*contract.PackageEnvelope, error) {
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if record.Source() == storage.PluginUser {
		return h.root.LoadPluginPackage(ctx, record)
	}
	if !h.available(record) {
		return nil, storage.ErrForbidden
	}
	return h.bundled[record.Key()], nil
}
