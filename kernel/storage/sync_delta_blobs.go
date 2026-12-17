package storage

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"path"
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
	defer func() {
		if branch != "" {
			syncv1.RecordElapsed(ctx, "blob."+branch, started)
		}
	}()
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
	err = db.QueryRowContext(ctx, "SELECT bytes FROM sparse_objects WHERE sha256=? LIMIT 1", hash).Scan(&size)
	if err == nil {
		return sparseObjects + "/" + hash, size, nil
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
	syncv1.RecordElapsed(ctx, "blob.probe", started)
	branch = ""
	retained, err := r.retainedBlob(ctx, db, hash)
	if err != nil {
		return "", 0, err
	}
	if !retained {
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
	return r.syncMissing(ctx, peer, refs)
}

func (r *Root) syncMissing(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef) ([]syncv1.BlobRef, error) {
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
	return r.putSyncBlob(ctx, peer, ref, source, false)
}

func (r *Root) SyncPutBlobs(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef, bodies [][]byte) error {
	if len(refs) < 1 || len(refs) > syncv1.MaxPushFrames || len(refs) != len(bodies) {
		return ErrIncompatible
	}
	return r.stageObjects(ctx, len(refs), true, func(work context.Context, i int) error {
		_, err := r.SyncPutBlob(work, peer, refs[i], bytes.NewReader(bodies[i]))
		return err
	})
}

func (r *Root) StageSyncDownload(ctx context.Context, peer syncv1.Peer, ref syncv1.BlobRef, source io.Reader) error {
	if peer.DeviceID != r.DeviceID() {
		return ErrForbidden
	}
	_, err := r.putSyncBlob(ctx, peer, ref, source, true)
	return err
}

func (r *Root) putSyncBlob(ctx context.Context, peer syncv1.Peer, ref syncv1.BlobRef, source io.Reader, download bool) (bool, error) {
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
	if download {
		target := syncBlobDirectory + "/durable/" + ref.SHA256
		return r.receiveSyncBlob(ctx, parent, target, ref, source)
	}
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
	if destination := path.Dir(target); destination != parent {
		if err := r.ensureDirectory(destination); err != nil {
			return false, err
		}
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
	if path.Dir(target) != parent {
		return true, nil
	}
	return true, r.syncObjectParent(ctx, parent)
}

func (r *Root) PromoteReceivedSyncBlobs(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef) error {
	stage, flush := r.objectStage(ctx)
	if err := r.promoteSyncBlobs(stage, peer, refs); err != nil {
		return err
	}
	return flush()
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
	seen := make(map[syncv1.BlobRef]bool)
	for _, ref := range refs {
		if seen[ref] {
			continue
		}
		seen[ref] = true
		if !ref.Valid() {
			return ErrTypedRow
		}
		if _, err := r.dir.Lstat(destination + "/" + ref.SHA256); errors.Is(err, os.ErrNotExist) {
			if _, size, err := r.syncBlobPath(ctx, ref.SHA256); err == nil && size == int64(ref.Bytes) {
				continue
			} else if err != nil && !errors.Is(err, ErrNotFound) && !errors.Is(err, os.ErrNotExist) {
				return err
			}
		} else if err != nil {
			return err
		}
		if err := r.copyVerifiedSyncBlob(ctx, destination+"/"+ref.SHA256, r.syncStagedPath(peer, ref.SHA256), ref); err != nil {
			return err
		}
	}
	return r.syncObjectParent(ctx, destination)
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
