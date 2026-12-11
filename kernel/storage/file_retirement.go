package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (r *Root) retireFileHistory(ctx context.Context, fileID, module string) error {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding != nil {
		return err
	}
	peer, err := readPeerBinding(ctx, r.db["state"], r.spaceID)
	if err != nil || peer != nil {
		return err
	}
	var pending bool
	if err = r.db["runtime"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_file_write_intents WHERE file_id=? UNION ALL SELECT 1 FROM plugin_file_uploads WHERE file_id=? UNION ALL SELECT 1 FROM plugin_file_projections WHERE file_id=? AND phase!='ready')", fileID, fileID, fileID).Scan(&pending); err != nil || pending {
		return err
	}
	state := r.db["state"]
	tx, err := state.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	rows, err := queryRows(ctx, tx, "SELECT v.version_id,v.object_id FROM managed_file_versions v JOIN managed_files f ON f.file_id=v.file_id WHERE f.file_id=? AND f.module_key=? AND v.revision<f.revision AND NOT(f.module_key='platform' AND f.logical_path LIKE 'records/%')", fileID, module)
	if err != nil {
		return err
	}
	retiredAt := time.Now().Unix()
	objects := make(map[string]bool)
	for _, raw := range rows {
		row := raw.(map[string]any)
		version, id := row["version_id"].(string), row["object_id"].(string)
		if !contract.IsID(version) || !contract.IsID(id) {
			return ErrIncompatible
		}
		if _, err = tx.ExecContext(ctx, "DELETE FROM managed_file_versions WHERE version_id=?", version); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='managed-file-version' AND purged_at IS NULL", retiredAt, version); err != nil {
			return err
		}
		objects[id] = true
	}
	for id := range objects {
		if _, err = tx.ExecContext(ctx, "INSERT INTO managed_object_retirements(object_id,module_key,content_hash,size) SELECT object_id,?,content_hash,size FROM file_objects WHERE object_id=? AND relative_path=? AND NOT EXISTS(SELECT 1 FROM managed_file_versions WHERE object_id=?)", module, id, objectRelativePath(module, id), id); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "DELETE FROM file_objects WHERE object_id=? AND EXISTS(SELECT 1 FROM managed_object_retirements WHERE object_id=?)", id, id); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='file-object' AND purged_at IS NULL AND NOT EXISTS (SELECT 1 FROM file_objects WHERE object_id=?)", retiredAt, id, id); err != nil {
			return err
		}
	}
	if err = r.commitSharedState(tx); err != nil {
		return err
	}
	return r.flushRetiredFileObjects(ctx)
}

func (r *Root) flushRetiredFileObjects(ctx context.Context) error {
	state := r.db["state"]
	rows, err := queryRows(ctx, state, "SELECT object_id,module_key,content_hash,size FROM managed_object_retirements")
	if err != nil {
		return err
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		id, idOK := row["object_id"].(string)
		module, moduleOK := row["module_key"].(string)
		hash, hashOK := row["content_hash"].(string)
		size, sizeOK := sqlInteger(row["size"])
		if !idOK || !contract.IsID(id) || !moduleOK || !machineKey(module) || !hashOK || !bareHashPattern.MatchString(hash) || !sizeOK || size < 0 || size > 256*1024*1024 {
			return ErrIncompatible
		}
		var live bool
		if err := state.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM file_objects WHERE object_id=?)", id).Scan(&live); err != nil {
			return err
		}
		var pending bool
		if err = r.db["runtime"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_file_write_intents WHERE object_id=? UNION ALL SELECT 1 FROM plugin_file_uploads WHERE object_id=? UNION ALL SELECT 1 FROM plugin_file_projections WHERE phase!='ready' AND (json_extract(descriptor,'$.baseline.objectId')=? OR json_extract(descriptor,'$.target.objectId')=?))", id, id, id, id).Scan(&pending); err != nil {
			return err
		}
		if pending {
			continue
		}
		if !live {
			if err := r.removeRetiredFileObject(module, id, hash, size); err != nil {
				return err
			}
		}
		if _, err := state.ExecContext(ctx, "DELETE FROM managed_object_retirements WHERE object_id=?", id); err != nil {
			return err
		}
	}
	return nil
}

func (r *Root) removeRetiredFileObject(module, id, hash string, size int64) (resultErr error) {
	location := "files/" + objectRelativePath(module, id)
	if err := r.check(location, true); err != nil {
		return err
	}
	if _, err := r.dir.Lstat(location); errors.Is(err, os.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	parent := filepath.Join(r.path, filepath.FromSlash("files/"+module+"/.reeflat/versions"))
	directory, err := pinDirectory(parent, true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, directory.close()) }()
	object, err := directory.openFile(id, false, true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, object.close()) }()
	content, err := object.read(size)
	if err != nil || int64(len(content)) != size || digest(content) != hash {
		return errors.Join(ErrExternal, err)
	}
	if err := object.discard(); err != nil {
		return err
	}
	return directory.synchronize()
}
