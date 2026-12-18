package storage

import (
	"context"
	"crypto/sha256"
	"encoding/hex"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// BindIsolated is M1 fixture composition over the one installation registry.
// shortcut: fixture-only native callers leave with the ordinary Catalog/SDK product cutover.
func (r *Root) BindIsolated(owner string, read, write bool) (*Session, error) {
	if !contract.PluginKey(owner) {
		return nil, ErrForbidden
	}
	ctx := context.Background()
	bind := func(record *PluginInstallation) (*Session, error) {
		session, err := r.BindPlugin(ctx, record)
		if err == nil {
			session.read, session.write = read, write
		}
		return session, err
	}
	device := "migration-fixture"
	records, err := r.PluginInstallations(ctx, device)
	if err != nil {
		return nil, err
	}
	for _, record := range records {
		if record.key == owner {
			return bind(record)
		}
	}
	// Old isolated owner maps have no admitted descriptor; retain and refuse rather than invent a conversion.
	var obsolete int
	if err := r.db["core"].QueryRow("SELECT count(*) FROM app_settings WHERE scope='isolated-host'").Scan(&obsolete); err != nil || obsolete != 0 {
		return nil, ErrIncompatible
	}
	hash := sha256.Sum256(nil)
	var schema any
	if plan := r.definition.modules[owner]; plan != nil {
		if err := contract.Decode(plan.canonical, &schema); err != nil {
			return nil, err
		}
	}
	descriptor, err := contract.CanonicalJSON(map[string]any{
		"format": 1, "minAppVersion": contract.CurrentAppVersion(), "dataSchemaVersion": 1, "key": owner, "version": "1.0.0", "name": map[string]any{"en": "Isolated fixture", "zh": "隔离样本"}, "runtime": "ecmascript", "entry": "main.js", "maxInstances": nil,
		"operations": []any{}, "providedApis": []any{}, "apiDependencies": []any{}, "defaultViewKey": nil, "views": []any{}, "configuration": []any{}, "intervals": []any{}, "storage": schema, "dependencies": []any{}, "files": map[string]any{"main.js": map[string]any{"size": 0, "sha256": hex.EncodeToString(hash[:])}},
	})
	if err != nil {
		return nil, err
	}
	digest := sha256.Sum256(descriptor)
	selected, err := r.SelectPlugin(ctx, device, descriptor, hex.EncodeToString(digest[:]), PluginBundled, nil)
	if err != nil {
		return nil, err
	}
	selected, err = r.SetPluginState(ctx, selected, true, true)
	if err != nil {
		return nil, err
	}
	return bind(selected)
}
