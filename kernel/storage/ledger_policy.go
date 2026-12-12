package storage

import (
	"context"
	"database/sql"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

func (r *Root) setInitialLedgerPolicy(db *sql.DB, upgrading bool) error {
	policy := "offline"
	if upgrading {
		var existing bool
		if err := db.QueryRow("SELECT EXISTS(SELECT 1 FROM managed_files WHERE module_key='accounting')").Scan(&existing); err != nil {
			return err
		}
		binding, err := readPeerBinding(context.Background(), db, r.generation.Space)
		if err != nil {
			return err
		}
		if binding != nil && binding.Trust.Protocol == 0 {
			existing = binding.Trust.LegacyPolicy == syncpeer.LegacyEnabled
		}
		if existing {
			policy = "strict"
		}
	}
	_, err := db.Exec("INSERT INTO plugin_metadata VALUES('accounting','ledgerPolicy',?)", policy)
	return err
}
