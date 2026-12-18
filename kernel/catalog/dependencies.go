package catalog

import (
	"context"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func providedEffect(declaration *contract.PluginDeclaration, apiKey, effect string) bool {
	for _, api := range declaration.ProvidedAPIs {
		if api.APIContractKey != apiKey {
			continue
		}
		if effect == "" {
			return true
		}
		for _, key := range api.Operations {
			if op, ok := declaration.Operation(key); ok && op.DomainOperationKey == effect {
				return true
			}
		}
	}
	return false
}

// Resolve from the one retained registry; bindings and guards are disposable projections.
func (h *Host) requiredProviders(ctx context.Context, declaration *contract.PluginDeclaration) ([]*storage.PluginInstallation, error) {
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return nil, err
	}
	byKey := map[string]*storage.PluginInstallation{}
	for _, record := range records {
		byKey[record.Key()] = record
	}
	visiting, visited := map[string]bool{}, map[string]bool{}
	selected := map[string]*storage.PluginInstallation{}
	var visit func(*contract.PluginDeclaration) error
	visit = func(current *contract.PluginDeclaration) error {
		if visiting[current.Key] {
			return runner.ErrUnavailable
		}
		if visited[current.Key] {
			return nil
		}
		visiting[current.Key] = true
		defer delete(visiting, current.Key)
		require := func(key, api, effect string, required bool) error {
			unavailable := func() error {
				if required {
					return runner.ErrUnavailable
				}
				return nil
			}
			if visiting[key] {
				return unavailable()
			}
			record := byKey[key]
			if record == nil || !record.Installed() || !record.Enabled() || !h.available(record) {
				return unavailable()
			}
			provider, err := contract.DecodePluginDeclaration(record.Descriptor())
			if err != nil {
				return err
			}
			if err := supported(provider); err != nil {
				if !required && errors.Is(err, runner.ErrUnavailable) {
					return nil
				}
				return err
			}
			if api != "" && !providedEffect(provider, api, effect) {
				return unavailable()
			}
			if err := visit(provider); err != nil {
				if !required && errors.Is(err, runner.ErrUnavailable) {
					return nil
				}
				return err
			}
			selected[key] = record
			return nil
		}
		for _, dependency := range current.Dependencies {
			if err := require(dependency.Key, "", "", dependency.Required); err != nil {
				return err
			}
		}
		for _, dependency := range current.APIDependencies {
			if err := require(dependency.Provider, dependency.APIContractKey, dependency.OperationKey, dependency.Required); err != nil {
				return err
			}
		}
		visited[current.Key] = true
		return nil
	}
	if err := visit(declaration); err != nil {
		return nil, err
	}
	keys := make([]string, 0, len(selected))
	for key := range selected {
		keys = append(keys, key)
	}
	slices.Sort(keys)
	providers := make([]*storage.PluginInstallation, 0, len(keys))
	for _, key := range keys {
		providers = append(providers, selected[key])
	}
	return providers, nil
}
func dependsOn(declaration *contract.PluginDeclaration, affected map[string]bool, requiredOnly bool) bool {
	for _, dependency := range declaration.Dependencies {
		if affected[dependency.Key] && (!requiredOnly || dependency.Required) {
			return true
		}
	}
	for _, dependency := range declaration.APIDependencies {
		if affected[dependency.Provider] && (!requiredOnly || dependency.Required) {
			return true
		}
	}
	return false
}
func (h *Host) refresh(ctx context.Context, records []*storage.PluginInstallation, changed string) error {
	if err := h.current(ctx); err != nil {
		return err
	}
	h.mu.Lock()
	snapshot := make(map[string]*binding, len(h.bindings))
	for key, b := range h.bindings {
		snapshot[key] = b
	}
	h.mu.Unlock()
	affected := map[string]bool{}
	if changed != "" {
		affected[changed] = true
	}
	for key, b := range snapshot {
		if b.current(ctx) != nil {
			affected[key] = true
		}
	}
	for {
		added := false
		for key, b := range snapshot {
			if !affected[key] && dependsOn(b.declaration, affected, false) {
				affected[key] = true
				added = true
			}
		}
		if !added {
			break
		}
	}
	for key, b := range snapshot {
		if affected[key] || b.current(ctx) != nil {
			h.detach(key)
		}
	}
	if !h.activated.Load() {
		return nil
	}
	h.activateRecords(ctx, records)
	return h.root.ReplayTransactions(ctx)
}

func (h *Host) activateRecords(ctx context.Context, records []*storage.PluginInstallation) {
	pending := make(map[string]*storage.PluginInstallation)
	h.mu.Lock()
	for _, record := range records {
		if record.Installed() && record.Enabled() && h.permitsExtension(record) {
			pending[record.Key()] = record
			if issue := h.faults[record.Key()]; issue.digest == record.Digest() && issue.dependencyUnavailable() {
				delete(h.faults, record.Key())
			}
		}
	}
	h.mu.Unlock()
	var activate func(string)
	activate = func(key string) {
		record := pending[key]
		delete(pending, key)
		if record == nil || !h.available(record) {
			return
		}
		h.mu.Lock()
		present := h.bindings[key] != nil
		h.mu.Unlock()
		if present {
			return
		}
		if declaration, err := contract.DecodePluginDeclaration(record.Descriptor()); err == nil {
			for _, dependency := range declaration.Dependencies {
				activate(dependency.Key)
			}
			for _, dependency := range declaration.APIDependencies {
				activate(dependency.Provider)
			}
		}
		h.activateOne(ctx, record)
	}
	for _, record := range records {
		activate(record.Key())
	}
}
func (h *Host) refreshAfterMutation(ctx context.Context, changed string) error {
	defer h.background.invalidate(nil)
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err == nil {
		err = h.refresh(ctx, records, changed)
	}
	if err != nil {
		return errors.Join(storage.ErrUnknown, err)
	}
	return nil
}

func (b *binding) failRuntime() {
	b.backgroundFailed.Store(true)
	b.session.RevokeAdmission()
	if b.failureHandled.Swap(true) {
		if b.busy.Load() == 0 {
			b.stopRuntime()
		}
		return
	}
	h := b.host
	h.mu.Lock()
	affected := map[string]bool{}
	if h.bindings[b.record.Key()] == b {
		affected[b.record.Key()] = true
		h.faults[b.record.Key()] = extensionFailure{Stage: "run", Code: "runtime_failed", digest: b.record.Digest()}
	}
	for {
		added := false
		for key, source := range h.bindings {
			if !affected[key] && dependsOn(source.declaration, affected, true) {
				affected[key] = true
				added = true
			}
		}
		if !added {
			break
		}
	}
	retired := []*binding{b}
	for key, source := range h.bindings {
		if source == b || !affected[key] {
			continue
		}
		source.backgroundFailed.Store(true)
		source.session.RevokeAdmission()
		if !source.failureHandled.Swap(true) {
			h.faults[key] = extensionFailure{Stage: "load", Code: "dependency_unavailable", digest: source.record.Digest()}
			retired = append(retired, source)
		}
	}
	h.mu.Unlock()
	// Every required admission is revoked before waiting for any accepted writer.
	for _, source := range retired {
		source.session.Revoke()
		h.background.retire(source)
		if source.busy.Load() == 0 {
			source.stopRuntime()
		}
	}
}
