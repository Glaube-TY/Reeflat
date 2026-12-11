package storage

import (
	"context"
	"database/sql"
)

type workspaceOrderRow struct {
	id             string
	order, updated int64
}

func orderedWorkspaces(ctx context.Context, tx *sql.Tx) ([]workspaceOrderRow, error) {
	rows, err := tx.QueryContext(ctx, "SELECT workspace_id,sort_order,updated_at FROM workspaces WHERE deleted_at IS NULL ORDER BY sort_order,created_at,workspace_id LIMIT 129")
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := []workspaceOrderRow{}
	for rows.Next() {
		var row workspaceOrderRow
		if err := rows.Scan(&row.id, &row.order, &row.updated); err != nil {
			return nil, err
		}
		result = append(result, row)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if len(result) > 128 {
		return nil, ErrBodyTooLarge
	}
	return result, nil
}
func saveWorkspaceOrder(ctx context.Context, tx *sql.Tx, rows []workspaceOrderRow, now int64) error {
	for index, row := range rows {
		if row.order == int64(index) {
			continue
		}
		if _, err := tx.ExecContext(ctx, "UPDATE workspaces SET sort_order=?,updated_at=? WHERE workspace_id=? AND deleted_at IS NULL", index, max(now, row.updated), row.id); err != nil {
			return err
		}
	}
	return nil
}
