package storage

import (
	"context"
	"strings"
)

func (r *Root) requireNoWorkbenchConflict(ctx context.Context, db sqlQueryer, wire string) error {
	kind := strings.TrimPrefix(wire, "platform:")
	rows, err := queryRows(ctx, db, "SELECT 1 FROM sync_entity_clock WHERE domain='platform' AND type=? AND length(conflicts)>4 LIMIT 1", kind)
	if err != nil {
		return err
	}
	if len(rows) > 0 {
		return ErrConflict
	}
	return nil
}
func (r *Root) workbenchConflicts(ctx context.Context, db sqlQueryer) (map[[2]string]bool, error) {
	values, err := queryRows(ctx, db, "SELECT type,entity_id FROM sync_entity_clock WHERE domain='platform' AND type IN ('workspace','workspace-panel','user-preferences') AND length(conflicts)>4")
	if err != nil {
		return nil, err
	}
	result := map[[2]string]bool{}
	for _, value := range values {
		row := value.(map[string]any)
		result[[2]string{"platform:" + row["type"].(string), row["entity_id"].(string)}] = true
	}
	return result, nil
}
