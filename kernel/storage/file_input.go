package storage

import (
	"context"
	"database/sql"
	"errors"
)

// These are the original runtime reservations, not another content authority.
const fileInputRowsSQL = "SELECT request_id,installation_id,module_key,version_id,object_id,MAX(byte_count,length(body)) AS reserved_bytes FROM plugin_file_write_intents UNION ALL SELECT request_id,installation_id,module_key,version_id,object_id,MAX(total_bytes,length(body)) AS reserved_bytes FROM plugin_file_uploads"
const fileInputBudgetSQL = "SELECT COUNT(*) AS count,COALESCE(SUM(reserved_bytes),0) AS bytes,(SELECT COALESCE(MAX(owned),0) FROM (SELECT COUNT(*) AS owned FROM (" + fileInputRowsSQL + ") GROUP BY installation_id,module_key)) AS owned,COUNT(*)-COUNT(DISTINCT request_id)+COUNT(*)-COUNT(DISTINCT version_id) AS conflicts FROM (" + fileInputRowsSQL + ")"

func validateFileInputBudget(db sqlQueryer) error {
	// Reject non-BLOB input before SQLite text lengths can undercount retained bytes.
	invalid, err := schemaRows(db, "SELECT 1 FROM plugin_file_write_intents WHERE typeof(body)<>'blob' UNION ALL SELECT 1 FROM plugin_file_uploads WHERE typeof(body)<>'blob' LIMIT 1")
	if err != nil || len(invalid) != 0 {
		return errors.Join(ErrIncompatible, err)
	}
	rows, err := schemaRows(db, fileInputBudgetSQL)
	if err != nil || len(rows) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	row := rows[0].(map[string]any)
	count, a := sqlInteger(row["count"])
	size, b := sqlInteger(row["bytes"])
	owned, c := sqlInteger(row["owned"])
	conflicts, d := sqlInteger(row["conflicts"])
	if !a || !b || !c || !d || count < 0 || count > 4096 || size < 0 || size > 40*1024*1024 || owned < 0 || owned > 128 || conflicts != 0 {
		return ErrIncompatible
	}
	return nil
}
func (s *Session) requireFileInputRoom(ctx context.Context, tx *sql.Tx, c fileControl, reserved int64) error {
	if err := validateFileInputBudget(tx); err != nil {
		return err
	}
	var count, own, total, collisions int64
	if err := tx.QueryRowContext(ctx, "SELECT count(*),coalesce(sum(installation_id=? AND module_key=?),0),coalesce(sum(reserved_bytes),0),coalesce(sum(request_id=? OR version_id=?),0) FROM ("+fileInputRowsSQL+")", s.installation, s.owner, c.RequestID, c.VersionID).Scan(&count, &own, &total, &collisions); err != nil {
		return err
	}
	if collisions != 0 {
		return ErrConflict
	}
	if count >= 4096 || own >= 128 || reserved < 0 || total+reserved > 40*1024*1024 {
		return errors.New("protected_input_quota_exceeded")
	}
	return nil
}

func (s *Session) requireFreshFileRequest(ctx context.Context, requestID string) error {
	db := s.root.db["runtime"]
	if err := validateFileInputBudget(db); err != nil {
		return err
	}
	rows, err := queryRows(ctx, db, "SELECT 1 FROM ("+fileInputRowsSQL+") WHERE request_id=? LIMIT 1", requestID)
	if err != nil {
		return err
	}
	if len(rows) != 0 {
		return ErrConflict
	}
	if _, err := s.fileRecord(ctx, s.root.db["state"], "v.request_id=?", requestID); err == nil {
		return ErrConflict
	} else if !errors.Is(err, ErrNotFound) {
		return err
	}
	return nil
}
