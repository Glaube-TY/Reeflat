package storage

import (
	"context"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func validatePanelCapacity(ctx context.Context, db sqlQueryer, workspace string, declaration *contract.PluginDeclaration, view contract.PluginView) error {
	if declaration.MaxInstances == nil && view.MaxInstances == nil {
		return nil
	}
	rows, err := queryRows(ctx, db, "SELECT count(*) AS module_count,coalesce(sum(view_key=?),0) AS view_count FROM workspace_panels WHERE workspace_id=? AND module_key=? AND deleted_at IS NULL", view.Key, workspace, declaration.Key)
	if err != nil {
		return err
	}
	count := rows[0].(map[string]any)
	if declaration.MaxInstances != nil && count["module_count"].(int64) >= *declaration.MaxInstances || view.MaxInstances != nil && count["view_count"].(int64) >= *view.MaxInstances {
		return ErrConflict
	}
	return nil
}
