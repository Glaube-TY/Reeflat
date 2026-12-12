package storage

import (
	"context"
	"database/sql"
	"errors"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type ExtensionVersionIssue struct {
	Declaration *contract.PluginDeclaration
	Cause       error
}

func (issue *ExtensionVersionIssue) Error() string { return issue.Cause.Error() }
func (issue *ExtensionVersionIssue) Unwrap() error { return issue.Cause }

var ErrDataVersionTooHigh = errors.New("data_version_too_high")
var ErrMigrationRequired = errors.New("migration_required")

func (r *Root) PluginDataVersion(ctx context.Context, key string) (int64, error) {
	if !contract.PluginKey(key) || r.closed.Load() {
		return 0, ErrForbidden
	}
	if !r.definition.universal {
		return 0, nil
	}
	var raw string
	err := r.db["state"].QueryRowContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key=? AND setting_key='dataSchemaVersion'", key).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	version, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || version < 1 || raw != strconv.FormatInt(version, 10) {
		return 0, ErrIncompatible
	}
	return version, nil
}

func (r *Root) CheckPluginVersion(ctx context.Context, declaration *contract.PluginDeclaration) (int64, error) {
	if code := declaration.CompatibilityIssue(); code != "" {
		return 0, errors.New(code)
	}
	if declaration.ExtensionKind() != "plugin" || !r.definition.universal {
		return 0, nil
	}
	stored, err := r.PluginDataVersion(ctx, declaration.Key)
	if err != nil {
		return 0, err
	}
	if stored == 0 && declaration.DataSchemaVersion > 1 {
		var prior bool
		key := declaration.Key
		err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_contracts WHERE plugin_key=?) OR EXISTS(SELECT 1 FROM managed_files WHERE module_key=?) OR EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key=?)", key, key, key).Scan(&prior)
		if err != nil {
			return 0, err
		}
		if prior {
			stored = 1
		}
	}
	if stored > declaration.DataSchemaVersion {
		return stored, ErrDataVersionTooHigh
	}
	if stored != 0 && stored < declaration.DataSchemaVersion {
		return stored, ErrMigrationRequired
	}
	return stored, nil
}

func (r *Root) bindPluginVersion(ctx context.Context, declaration *contract.PluginDeclaration) error {
	stored, err := r.CheckPluginVersion(ctx, declaration)
	if err != nil {
		return err
	}
	if !r.definition.universal {
		return nil
	}
	commitVersion := func(store stateWriter) error {
		if stored != 0 || declaration.ExtensionKind() != "plugin" {
			return nil
		}
		_, err := store.ExecContext(ctx, "INSERT INTO plugin_metadata VALUES(?,'dataSchemaVersion',?)", declaration.Key, strconv.FormatInt(declaration.DataSchemaVersion, 10))
		return err
	}
	if stored == 0 && declaration.ExtensionKind() == "plugin" {
		if err := r.guardState(ctx, r.db["state"]); err != nil {
			return err
		}
	}
	return r.bindRecordPlan(ctx, declaration, commitVersion)
}

type stateWriter interface {
	ExecContext(context.Context, string, ...any) (sql.Result, error)
}
