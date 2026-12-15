package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const syncBlobDirectory = "files/.platform/sync-blobs"

func (r *Root) syncBlobPath(ctx context.Context, hash string) (string, int64, error) {
	return r.syncBlobPathIn(ctx, r.db["state"], hash)
}

func (r *Root) syncBlobPathIn(ctx context.Context, db stateReader, hash string) (string, int64, error) {
	if !syncv1.ValidDigest(hash) {
		return "", 0, ErrForbidden
	}
	started := time.Now()
	branch := "error"
	defer func() { syncv1.RecordElapsed(ctx, "blob."+branch, started) }()
	var name string
	var size int64
	err := db.QueryRowContext(ctx, "SELECT relative_path,size FROM file_objects WHERE content_hash=? ORDER BY object_id LIMIT 1", hash).Scan(&name, &size)
	if err == nil {
		branch = "indexed"
		return "files/" + name, size, nil
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return "", 0, err
	}
	name = syncBlobDirectory + "/durable/" + hash
	info, err := r.dir.Lstat(name)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			branch = "absent"
		}
		return "", 0, err
	}
	if !info.Mode().IsRegular() {
		return "", 0, ErrIncompatible
	}
	var retained bool
	err = db.QueryRowContext(ctx, `SELECT EXISTS(
		SELECT 1 FROM sync_entity_clock e, json_each(CAST(e.blobs AS TEXT)) ref WHERE ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM sync_entity_clock e, json_each(CAST(e.conflicts AS TEXT)) branch, json_each(branch.value,'$.blobs') ref WHERE ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM plugin_metadata m, json_each(m.value,'$.Unit.changes') c, json_each(c.value,'$.blobs') ref WHERE m.plugin_key='platform' AND m.setting_key GLOB 'v2tx:*' AND ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM sync_outbox o WHERE o.status IN ('queued','sent','blocked') AND json_extract(CAST(o.body AS TEXT),'$.units[0].fileResolution.blob.sha256')=?1
		UNION ALL SELECT 1 FROM hub_sync_log l, json_each(CAST(l.body AS TEXT),'$.units') unit, json_each(unit.value,'$.changes') entity, json_each(entity.value,'$.blobs') ref WHERE l.published=1 AND ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM hub_sync_log l, json_each(CAST(l.body AS TEXT),'$.units') unit, json_each(unit.value,'$.changes') entity, json_each(entity.value,'$.conflicts') branch, json_each(branch.value,'$.blobs') ref WHERE l.published=1 AND ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM hub_sync_checkpoint c, json_each(CAST(c.body AS TEXT),'$.blobs') ref WHERE ref.value->>'sha256'=?1
		UNION ALL SELECT 1 FROM hub_sync_checkpoint c, json_each(CAST(c.body AS TEXT),'$.conflicts') branch, json_each(branch.value,'$.blobs') ref WHERE ref.value->>'sha256'=?1
	)`, hash).Scan(&retained)
	if err != nil {
		return "", 0, err
	}
	branch = "retained"
	if !retained {
		branch = "unreferenced"
		return "", 0, ErrNotFound
	}
	return name, info.Size(), nil
}

func (r *Root) SyncGetBlob(ctx context.Context, peer syncv1.Peer, hash string) (io.ReadCloser, int64, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return nil, 0, err
	}
	if binding == nil || binding.Epoch != peer.Epoch {
		return nil, 0, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	name, size, err := r.syncBlobPath(ctx, hash)
	if errors.Is(err, ErrNotFound) || errors.Is(err, os.ErrNotExist) {
		return nil, 0, &syncv1.ProtocolError{Status: 404, Code: "blob_not_found"}
	}
	if err != nil {
		return nil, 0, err
	}
	if err := r.check(name, false); err != nil {
		return nil, 0, err
	}
	file, err := r.dir.Open(name)
	if err != nil {
		return nil, 0, err
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() != size {
		file.Close()
		return nil, 0, errors.Join(ErrExternal, err)
	}
	return file, size, nil
}

func (r *Root) syncStagedPath(peer syncv1.Peer, hash string) string {
	return syncBlobDirectory + "/" + peer.DeviceID + "/" + hash
}

func (r *Root) SyncMissing(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef) ([]syncv1.BlobRef, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if binding == nil || binding.Epoch != peer.Epoch || !contract.IsID(peer.DeviceID) {
		return nil, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	missing := make([]syncv1.BlobRef, 0)
	for _, ref := range refs {
		if !ref.Valid() {
			return nil, &syncv1.ProtocolError{Status: 400, Code: "invalid_blob_digest"}
		}
		_, size, err := r.syncBlobPath(ctx, ref.SHA256)
		if err == nil && size == int64(ref.Bytes) {
			continue
		}
		if err != nil && !errors.Is(err, ErrNotFound) && !errors.Is(err, os.ErrNotExist) {
			return nil, err
		}
		file, err := r.dir.Lstat(r.syncStagedPath(peer, ref.SHA256))
		if err == nil && file.Mode().IsRegular() && file.Size() == int64(ref.Bytes) {
			continue
		}
		if err != nil && !errors.Is(err, os.ErrNotExist) {
			return nil, err
		}
		missing = append(missing, ref)
	}
	return missing, nil
}

func (r *Root) SyncPutBlob(ctx context.Context, peer syncv1.Peer, ref syncv1.BlobRef, source io.Reader) (bool, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return false, err
	}
	if binding == nil || binding.Epoch != peer.Epoch || !contract.IsID(peer.DeviceID) {
		return false, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"}
	}
	if !ref.Valid() {
		return false, &syncv1.ProtocolError{Status: 400, Code: "invalid_blob_digest"}
	}
	parent := syncBlobDirectory + "/" + peer.DeviceID
	return r.receiveSyncBlob(ctx, parent, r.syncStagedPath(peer, ref.SHA256), ref, source)
}

func (r *Root) receiveSyncBlob(ctx context.Context, parent, target string, ref syncv1.BlobRef, source io.Reader) (bool, error) {
	var err error
	if err = r.ensureDirectory(syncBlobDirectory); err != nil && !errors.Is(err, os.ErrExist) {
		return false, err
	}
	if err = r.ensureDirectory(parent); err != nil && !errors.Is(err, os.ErrExist) {
		return false, err
	}
	id, err := contract.NewID()
	if err != nil {
		return false, err
	}
	temporary := parent + "/pending-" + id
	file, err := r.dir.OpenFile(temporary, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return false, err
	}
	defer r.dir.Remove(temporary)
	hash := sha256.New()
	written, writeErr := io.Copy(io.MultiWriter(file, hash), io.LimitReader(source, int64(ref.Bytes)+1))
	if writeErr != nil || written != int64(ref.Bytes) || hex.EncodeToString(hash.Sum(nil)) != ref.SHA256 {
		file.Close()
		return false, &syncv1.ProtocolError{Status: 400, Code: "invalid_blob_digest"}
	}
	if err = errors.Join(syncv1.Timed(ctx, "file.sync", file.Sync), file.Close(), ctx.Err()); err != nil {
		return false, err
	}
	if current, err := r.dir.Lstat(target); err == nil {
		if !current.Mode().IsRegular() || current.Size() != written {
			return false, ErrExternal
		}
		return false, nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return false, err
	}
	if err = r.dir.Rename(temporary, target); err != nil {
		return false, err
	}
	return true, syncv1.Timed(ctx, "directory.sync", func() error { return r.synchronizeDirectory(parent) })
}

func (r *Root) PromoteReceivedSyncBlobs(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef) error {
	return r.promoteSyncBlobs(ctx, peer, refs)
}

func (r *Root) promoteSyncBlobs(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef) error {
	if len(refs) == 0 {
		return nil
	}
	if err := r.ensureDirectory(syncBlobDirectory); err != nil {
		return err
	}
	destination := syncBlobDirectory + "/durable"
	if err := r.ensureDirectory(destination); err != nil {
		return err
	}
	for _, ref := range refs {
		if !ref.Valid() {
			return ErrTypedRow
		}
		if _, size, err := r.syncBlobPath(ctx, ref.SHA256); err == nil && size == int64(ref.Bytes) {
			continue
		} else if err != nil && !errors.Is(err, ErrNotFound) && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		if err := r.copyVerifiedSyncBlob(ctx, destination+"/"+ref.SHA256, r.syncStagedPath(peer, ref.SHA256), ref); err != nil {
			return err
		}
	}
	return syncv1.Timed(ctx, "directory.sync", func() error { return r.synchronizeDirectory(destination) })
}

func (r *Root) ReapSyncBlobs(now time.Time) error {
	folder, err := r.dir.Open(syncBlobDirectory)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	dirs, err := folder.ReadDir(-1)
	folder.Close()
	if err != nil {
		return err
	}
	for _, entry := range dirs {
		if !entry.IsDir() || !contract.IsID(entry.Name()) {
			continue
		}
		path := syncBlobDirectory + "/" + entry.Name()
		if err := r.check(path, false); err != nil {
			return err
		}
		child, err := r.dir.Open(path)
		if err != nil {
			return err
		}
		files, err := child.ReadDir(-1)
		child.Close()
		if err != nil {
			return err
		}
		for _, item := range files {
			if !syncv1.ValidDigest(item.Name()) && !contract.IsID(strings.TrimPrefix(item.Name(), "pending-")) {
				continue
			}
			info, err := item.Info()
			if err != nil {
				return err
			}
			if info.Mode().IsRegular() && now.Sub(info.ModTime()) > 24*time.Hour {
				if err := r.dir.Remove(path + "/" + item.Name()); err != nil && !errors.Is(err, os.ErrNotExist) {
					return err
				}
			}
		}
	}
	return nil
}
