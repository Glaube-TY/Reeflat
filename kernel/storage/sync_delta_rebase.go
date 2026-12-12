package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) retainDisplacedSyncFileVersions(ctx context.Context, tx *sql.Tx, unit syncv1.CommittedUnit) error {
	type fileHead struct {
		revision int64
		owner    string
	}
	heads := map[string]fileHead{}
	versions := map[string]map[int64]string{}
	for _, change := range unit.Changes {
		switch change.Wire() {
		case "platform:managed-file":
			var head fileHead
			if json.Unmarshal(change.Fields["revision"].Value, &head.revision) != nil || head.revision < 1 ||
				json.Unmarshal(change.Fields["moduleKey"].Value, &head.owner) != nil || !machineKey(head.owner) {
				return ErrTypedRow
			}
			heads[change.ID] = head
		case "platform:managed-file-version":
			var file string
			var revision int64
			if json.Unmarshal(change.Fields["fileId"].Value, &file) != nil ||
				json.Unmarshal(change.Fields["revision"].Value, &revision) != nil || revision < 1 {
				return ErrTypedRow
			}
			if versions[file] == nil {
				versions[file] = map[int64]string{}
			}
			if versions[file][revision] != "" {
				return ErrConflict
			}
			versions[file][revision] = change.ID
		}
	}
	for file, head := range heads {
		body, err := json.Marshal(versions[file])
		if err != nil {
			return err
		}
		rows, err := queryRows(ctx, tx, `
SELECT v.version_id,v.request_id,v.object_id
FROM managed_file_versions v
WHERE v.file_id=? AND (
 v.revision>? OR EXISTS(
  SELECT 1 FROM json_each(?) incoming WHERE CAST(incoming.key AS INTEGER)=v.revision AND incoming.value<>v.version_id
 )
)`, file, head.revision, string(body))
		if err != nil {
			return err
		}
		for _, raw := range rows {
			row := raw.(map[string]any)
			version, request := row["version_id"].(string), row["request_id"].(string)
			receipt, err := r.journalFileRecord(ctx, tx, head.owner, request)
			if err != nil || receipt.control.FileID != file || receipt.control.VersionID != version ||
				receipt.control.ObjectID != row["object_id"].(string) {
				return errors.Join(ErrConflict, err)
			}
			if _, err := tx.ExecContext(ctx, "DELETE FROM managed_file_versions WHERE version_id=?", version); err != nil {
				return err
			}
			_, err = tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='managed-file-version' AND purged_at IS NULL", time.Now().Unix(), version)
			if err != nil {
				return err
			}
		}
	}
	return nil
}
