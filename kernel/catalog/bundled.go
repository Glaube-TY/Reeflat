package catalog

import (
	"bytes"
	"context"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/builtin"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

var builtinKeys = []string{"welcome", "notes", "tasks", "launcher", "files", "calendar", "accounting", "journal", "capsules", "assistant"}

func (h *Host) registerBundled(ctx context.Context, records []*storage.PluginInstallation, packages []*contract.PackageEnvelope) ([]*storage.PluginInstallation, error) {
	if contract.IsReadOnly(ctx) && len(packages) > 0 {
		return nil, storage.ErrForbidden
	}
	if h.safety != nil {
		for _, item := range builtin.Diagnostics() {
			if item.Kind == "plugin" && item.Issue != "" {
				h.setFailure(item.Key, "", "parse", item.Issue)
				h.mu.Lock()
				h.unavailable[item.Key] = &contract.PluginDeclaration{Key: item.Key, Name: item.Name, Format: item.Format, MinAppVersion: item.MinAppVersion, Version: item.Version}
				h.mu.Unlock()
			}
		}
	}
	approved := map[string]*contract.PackageEnvelope{}
	seen := map[string]bool{}
	for _, pkg := range packages {
		if pkg == nil {
			continue
		}
		declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
		if err != nil || !slices.Contains(builtinKeys, declaration.Key) {
			continue
		}
		key := declaration.Key
		issue := versionFailure(declaration, nil)
		if seen[key] {
			issue = &extensionFailure{Stage: "parse", Code: "invalid_manifest"}
		}
		seen[key] = true
		if issue == nil {
			_, err = h.root.CheckPluginVersion(ctx, declaration)
			issue = versionFailure(declaration, err)
		}
		if issue == nil && supported(declaration) != nil {
			issue = &extensionFailure{Stage: "load", Code: "load_failed"}
		}
		if issue == nil && h.root.RequirePluginStorage(declaration) != nil {
			issue = &extensionFailure{Stage: "migrate", Code: "migration_required"}
		}
		if issue != nil {
			delete(approved, key)
			h.mu.Lock()
			h.faults[key] = *issue
			h.unavailable[key] = declaration
			h.mu.Unlock()
			continue
		}
		approved[key] = pkg
	}
	h.mu.Lock()
	h.bundled = approved
	h.mu.Unlock()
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
			h.setFailure(key, "", "migrate", "migration_required")
			continue
		}
		selectionChanged = true
	}
	if !selectionChanged {
		return records, ctx.Err()
	}
	return h.root.PluginInstallations(ctx, h.device)
}
func (h *Host) available(record *storage.PluginInstallation) bool {
	return h.admissible(record, false)
}

func (h *Host) admissible(record *storage.PluginInstallation, inspectConfiguration bool) bool {
	if !h.activated.Load() || !h.permitsExtension(record) || h.extensionBlocked(record.Key()) {
		return false
	}
	if issue := h.activationIssue(record); issue != nil && !(inspectConfiguration && issue.recoverable()) {
		return false
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil || declaration.CompatibilityIssue() != "" || declaration.Environments != nil && len(declaration.Environments.Backends) > 0 && !slices.Contains(declaration.Environments.Backends, h.backend) {
		return false
	}
	if h.AutoActivationSuppressed(record.Key(), record.Digest()) {
		return false
	}
	if record.Source() == storage.PluginUser {
		for _, view := range declaration.Views {
			if view.Kind == "component" {
				return false
			}
		}
		return true
	}
	h.mu.Lock()
	pkg := h.bundled[record.Key()]
	h.mu.Unlock()
	return record.Source() == storage.PluginBundled && pkg != nil && pkg.Digest() == record.Digest() && bytes.Equal(pkg.Declaration(), record.Descriptor())
}
func (h *Host) packageFor(ctx context.Context, record *storage.PluginInstallation) (*contract.PackageEnvelope, error) {
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if !h.available(record) {
		return nil, storage.ErrForbidden
	}
	if record.Source() == storage.PluginUser {
		return h.root.LoadPluginPackage(ctx, record)
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.bundled[record.Key()] == nil {
		return nil, storage.ErrForbidden
	}
	return h.bundled[record.Key()], nil
}
