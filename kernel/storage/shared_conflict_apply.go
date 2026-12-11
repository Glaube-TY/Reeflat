package storage

import (
	"context"
	"database/sql"
	"errors"
	"strings"
)

func projectionDomain(adapter sharedRowAdapter, row map[string]any) string {
	if adapter.table == "entity_ownerships" {
		return row["owner_domain_key"].(string)
	}
	return strings.SplitN(adapter.wireType, ":", 2)[0]
}
func advanceQueryDomains(ctx context.Context, tx *sql.Tx, domains map[string]bool) error {
	for domain := range domains {
		changed, err := tx.ExecContext(ctx, "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key=? AND revision<?", domain, maxSafeInteger)
		if err != nil {
			return err
		}
		count, err := changed.RowsAffected()
		if err != nil || count != 1 {
			return errors.Join(ErrIncompatible, err)
		}
	}
	return nil
}
