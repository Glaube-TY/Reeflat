package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"maps"
	"os"
	"path"
	"slices"
	"strings"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) stageSyncFileObjects(ctx context.Context, batch syncv1.Batch) error {
	for _, unit := range batch.Units {
		for _, change := range unit.Changes {
			if change.Type == attachmentCollection && change.Domain != "platform" {
				ref, err := attachmentBlob(change.Fields["valuesJson"].Value, change.ID)
				if err != nil || !ref.Valid() || len(change.Blobs) != 1 || ref != change.Blobs[0] {
					return ErrTypedRow
				}
				if err = r.ensureDirectory(sparseObjects); err != nil {
					return err
				}
				target := sparseObjects + "/" + ref.SHA256
				source := syncBlobDirectory + "/durable/" + ref.SHA256
				if _, err = r.dir.Lstat(source); errors.Is(err, os.ErrNotExist) {
					source, _, err = r.syncBlobPath(ctx, ref.SHA256)
					if err != nil {
						return err
					}
				}
				if err = r.copyVerifiedSyncBlob(ctx, target, source, ref); err != nil {
					return err
				}
				continue
			}
			if change.Wire() != "platform:file-object" || len(change.Blobs) == 0 {
				continue
			}
			ref := change.Blobs[0]
			relative, err := syncObjectLocation(change)
			if err != nil {
				return err
			}
			source := syncBlobDirectory + "/durable/" + ref.SHA256
			if err := r.check(source, true); err != nil {
				return err
			}
			if _, err := r.dir.Lstat(source); errors.Is(err, os.ErrNotExist) {
				name, _, err := r.syncBlobPath(ctx, ref.SHA256)
				if err != nil {
					return err
				}
				source = name
			} else if err != nil {
				return err
			}
			if err := r.copySyncObject(ctx, relative, source, ref); err != nil {
				return err
			}
		}
	}
	return nil
}

func syncObjectLocation(change syncv1.Change) (string, error) {
	var relative, contentHash string
	var size int64
	if json.Unmarshal(change.Fields["relativePath"].Value, &relative) != nil {
		return "", ErrTypedRow
	}
	if !validSyncObjectPath(relative, change.ID) {
		return "", ErrForbidden
	}
	ref := change.Blobs[0]
	if json.Unmarshal(change.Fields["contentHash"].Value, &contentHash) != nil || contentHash != ref.SHA256 || json.Unmarshal(change.Fields["size"].Value, &size) != nil || size != int64(ref.Bytes) {
		return "", ErrTypedRow
	}
	return relative, nil
}

func validSyncObjectPath(relative, objectID string) bool {
	module, _, ok := strings.Cut(relative, "/")
	return ok && machineKey(module) && contract.IsID(objectID) && relative == objectRelativePath(module, objectID)
}
func (r *Root) copySyncObject(ctx context.Context, relative, source string, ref syncv1.BlobRef) error {
	module, _, _ := strings.Cut(relative, "/")
	if err := r.ensureManagedObjectDirectory(module); err != nil {
		return err
	}
	return r.copyVerifiedSyncBlob(ctx, "files/"+relative, source, ref)
}

func (r *Root) copyVerifiedSyncBlob(ctx context.Context, target, source string, ref syncv1.BlobRef) error {
	if err := r.check(target, true); err != nil {
		return err
	}
	if info, err := r.dir.Lstat(target); err == nil {
		if !info.Mode().IsRegular() || info.Size() != int64(ref.Bytes) {
			return ErrExternal
		}
		if err := verifyImmutableObject(r.dir, target, int64(ref.Bytes), ref.SHA256, make([]byte, 64<<10)); err != nil {
			return err
		}
		return r.syncObjectParent(ctx, path.Dir(target))
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if err := r.check(source, false); err != nil {
		return err
	}
	input, err := r.dir.Open(source)
	if err != nil {
		return err
	}
	defer input.Close()
	token, err := contract.NewID()
	if err != nil {
		return err
	}
	temporary := target + "-pending-" + token
	output, err := r.dir.OpenFile(temporary, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	defer r.dir.Remove(temporary)
	hash := sha256.New()
	size, copyErr := io.Copy(io.MultiWriter(output, hash), io.LimitReader(input, int64(ref.Bytes)+1))
	if copyErr != nil || size != int64(ref.Bytes) || hex.EncodeToString(hash.Sum(nil)) != ref.SHA256 {
		output.Close()
		return errors.Join(ErrExternal, copyErr)
	}
	if err := r.fileWriteCheckpoint(ctx, "sync-before-object-sync"); err != nil {
		output.Close()
		return err
	}
	if err := errors.Join(syncv1.Timed(ctx, "file.sync", output.Sync), output.Close(), ctx.Err()); err != nil {
		return err
	}
	if err := r.fileWriteCheckpoint(ctx, "sync-after-object-sync"); err != nil {
		return err
	}
	if err := r.dir.Rename(temporary, target); err != nil {
		return err
	}
	return r.syncObjectParent(ctx, path.Dir(target))
}

type syncParentsKey struct{}

var stagingObjects = make(chan struct{}, syncv1.BlobWorkers())

func (r *Root) stageObjects(ctx context.Context, count int, independent bool, stage func(context.Context, int) error) error {
	work, flush := r.objectStage(ctx)
	if !independent || count < 2 {
		for i := range count {
			if err := stage(work, i); err != nil {
				return err
			}
		}
		return flush()
	}
	var workers sync.WaitGroup
	parents := make([]map[string]bool, count)
	failures := make([]error, count)
	for i := range count {
		workers.Go(func() {
			select {
			case stagingObjects <- struct{}{}:
				defer func() { <-stagingObjects }()
			case <-ctx.Done():
				failures[i] = ctx.Err()
				return
			}
			parents[i] = map[string]bool{}
			worker := context.WithValue(syncv1.TransferWorker(ctx), syncParentsKey{}, parents[i])
			failures[i] = stage(worker, i)
		})
	}
	workers.Wait()
	for i, err := range failures {
		if err != nil {
			return err
		}
		maps.Copy(work.Value(syncParentsKey{}).(map[string]bool), parents[i])
	}
	return flush()
}

func (r *Root) syncObjectParent(ctx context.Context, parent string) error {
	if parents, ok := ctx.Value(syncParentsKey{}).(map[string]bool); ok {
		parents[parent] = true
		return nil
	}
	return syncv1.Timed(ctx, "directory.sync", func() error { return r.synchronizeDirectory(parent) })
}

func (r *Root) objectStage(ctx context.Context) (context.Context, func() error) {
	parents := map[string]bool{}
	return context.WithValue(ctx, syncParentsKey{}, parents), func() error {
		for name := range parents {
			if err := r.syncObjectParent(ctx, name); err != nil {
				return err
			}
		}
		return r.fileWriteCheckpoint(ctx, "sync-after-objects")
	}
}

func (r *Root) installSyncFileObject(ctx context.Context, tx *sql.Tx, _ syncv1.Peer, row map[string]any) error {
	id, idOK := row["object_id"].(string)
	relative, pathOK := row["relative_path"].(string)
	size, sizeOK := sqlInteger(row["size"])
	if !idOK || !pathOK || !sizeOK || !validSyncObjectPath(relative, id) {
		return ErrForbidden
	}
	var reserved string
	if err := tx.QueryRowContext(ctx, "SELECT entity_type_key FROM entity_ownerships WHERE entity_id=? AND data_class='platform'", id).Scan(&reserved); err != nil || reserved != "file-object" {
		return errors.Join(ErrForbidden, err)
	}
	info, err := r.dir.Lstat("files/" + relative)
	if err != nil || !info.Mode().IsRegular() || info.Size() != size {
		return errors.Join(ErrIncompatible, err)
	}
	return nil
}

func (r *Root) PublishSyncPending(ctx context.Context, epoch string) error {
	if err := syncv1.Timed(ctx, "shared.wait", func() error { return r.beginSharedWrite(ctx) }); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	lockWait := syncv1.Measure(ctx, "root.wait")
	r.mu.Lock()
	lockWait()
	defer r.mu.Unlock()
	defer syncv1.Measure(ctx, "root.held")()
	return r.publishSyncPendingLocked(ctx, epoch)
}
func (r *Root) publishSyncPendingLocked(ctx context.Context, epoch string) error {
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return err
	}
	if err := r.finishSyncClientPublication(ctx, epoch); err != nil {
		return err
	}
	for {
		rows, err := queryRows(ctx, r.db["state"], "SELECT server_seq,body FROM hub_sync_log WHERE published=0 ORDER BY server_seq LIMIT 128")
		if err != nil {
			return err
		}
		if len(rows) == 0 {
			return nil
		}
		for _, item := range rows {
			row := item.(map[string]any)
			source, ok := row["body"].([]byte)
			if !ok {
				return ErrIncompatible
			}
			var entry syncv1.Entry
			if err = json.Unmarshal(source, &entry); err != nil {
				return err
			}
			if r.fail != nil {
				if err := r.fail("before-sync-file-publication"); err != nil {
					return err
				}
			}
			if err := r.publishSyncFiles(ctx, entry.Units); err != nil {
				return err
			}
			begin := syncv1.Measure(ctx, "state.begin")
			tx, err := r.db["state"].BeginTx(ctx, nil)
			begin()
			if err != nil {
				return err
			}
			err = markPublished(ctx, tx, entry.Seq, source)
			if err == nil {
				err = r.advanceSyncVisible(ctx, tx, epoch)
			}
			if err == nil {
				err = syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) })
			} else {
				tx.Rollback()
			}
			if err != nil {
				return err
			}
			r.publishSyncState(ctx, entry)
		}
	}
}

func hasSyncFileChanges(units []syncv1.CommittedUnit) bool {
	for _, unit := range units {
		for _, change := range unit.Changes {
			if change.Wire() == "platform:managed-file" {
				return true
			}
		}
	}
	return false
}

func (r *Root) publishSyncFiles(ctx context.Context, units []syncv1.CommittedUnit) (resultErr error) {
	paused := map[string]bool{}
	var group *presentationGroup
	if len(units) <= 64 {
		group = &presentationGroup{parents: map[string]*directoryPin{}, paths: map[string]bool{}}
		defer func() { resultErr = errors.Join(resultErr, group.close()) }()
		group.initial = make(projectionBatch)
		for _, unit := range units {
			if len(unit.Changes) > 64 {
				continue
			}
			for _, change := range unit.Changes {
				if change.Wire() == "platform:managed-file" {
					var owner string
					if err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner); err != nil {
						return err
					}
					group.initial[projectionKey{owner, change.ID}] = nil
				}
			}
		}
		if err := r.readProjections(ctx, group.initial); err != nil {
			return err
		}
	}
	defer syncv1.Measure(ctx, "publishFiles")()
	for _, unit := range units {
		for _, change := range unit.Changes {
			if change.Wire() != "platform:managed-file" {
				continue
			}
			var owner string
			if err := r.db["state"].QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&owner); err != nil {
				return err
			}
			if err := r.checkExtensionProjection(ctx, r.db["state"], owner, paused); err != nil {
				return err
			}
			if paused[owner] {
				if err := r.deferExtensionFile(ctx, owner, change.ID); err != nil {
					return err
				}
				continue
			}
			record, err := r.managedFileRecord(ctx, r.db["state"], owner, "f.file_id=? AND v.revision=f.revision", change.ID)
			if err != nil {
				return err
			}
			contents, err := r.fileObjectBytes(&record.control)
			if err != nil {
				return err
			}
			installation := r.coreID
			previousProjection := true
			var snapshot *fileProjection
			var loaded bool
			if group != nil {
				snapshot, loaded = group.initial[projectionKey{owner, change.ID}]
			}
			if !loaded {
				err = r.db["runtime"].QueryRowContext(ctx, "SELECT installation_id FROM plugin_file_projections WHERE module_key=? AND file_id=?", owner, change.ID).Scan(&installation)
			} else if snapshot == nil {
				err = sql.ErrNoRows
			} else {
				installation = snapshot.installation
			}
			if errors.Is(err, sql.ErrNoRows) {
				previousProjection = false
				recordOwner := record.control.ModuleKey
				if recordOwner != "platform" {
					records, err := r.pluginInstallations(ctx, r.localDeviceID)
					if err != nil {
						return err
					}
					index := slices.IndexFunc(records, func(record *PluginInstallation) bool { return record.Key() == recordOwner })
					if index < 0 {
						if group != nil {
							group.initial = nil
						}
						installation, err = r.admitExtensionForSyncProjection(ctx, recordOwner)
						if err != nil {
							return err
						}
					} else {
						installation = records[index].ID()
					}
				} else if strings.HasPrefix(record.control.RelativePath, "extensions/") {
					installation = r.extensionFiles().installation
				}
			} else if err != nil {
				return err
			}
			session := &Session{root: r, owner: owner, installation: installation, read: true, write: true}
			var previous *fileControl
			if previousProjection && record.previous != nil {
				ancestor, err := r.managedFileRecord(ctx, r.db["state"], owner, "v.version_id=?", *record.previous)
				if err == nil {
					previous = &ancestor.control
				} else if !errors.Is(err, ErrNotFound) {
					return err
				}
			}
			batch := group
			if record.control.ContentDeleted || len(unit.Changes) > 64 {
				batch = nil
				if group != nil {
					group.initial = nil
				}
			}
			if err := session.materializeGroup(ctx, record.control, previous, contents, record.control.RelativePath, batch); err != nil {
				return err
			}
		}
	}
	if group != nil {
		return group.publish(ctx, r)
	}
	return nil
}
