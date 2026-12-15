package storage

import "database/sql"

func (r *Root) setInitialLedgerPolicy(db *sql.DB) error {
	_, err := db.Exec("INSERT INTO plugin_metadata VALUES('accounting','ledgerPolicy','offline')")
	return err
}
