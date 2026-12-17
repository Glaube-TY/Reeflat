package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"os"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func peerEntityKey(key syncv1.EntityKey) string { return key.Wire() + ":" + key.ID }

func (peer *PeerSync) blobLocation(ctx context.Context, ref syncv1.BlobRef) (string, error) {
	if !ref.Valid() {
		return "", syncpeer.ErrInvalid
	}
	location := syncBlobDirectory + "/durable/" + ref.SHA256
	info, err := peer.root.dir.Lstat(location)
	if err == nil {
		if !info.Mode().IsRegular() || info.Size() != int64(ref.Bytes) {
			return "", ErrExternal
		}
		return location, nil
	}
	if !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	var relative string
	var size int64
	err = peer.root.db["state"].QueryRowContext(ctx, "SELECT relative_path,size FROM file_objects WHERE content_hash=? ORDER BY object_id LIMIT 1", ref.SHA256).Scan(&relative, &size)
	if errors.Is(err, sql.ErrNoRows) {
		err = peer.root.db["state"].QueryRowContext(ctx, "SELECT bytes FROM sparse_objects WHERE sha256=? LIMIT 1", ref.SHA256).Scan(&size)
		if err == nil && int64(ref.Bytes) == size {
			return sparseObjects + "/" + ref.SHA256, nil
		}
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return "", err
		}
		return "", syncpeer.ErrWaiting
	}
	if err != nil {
		return "", err
	}
	if size != int64(ref.Bytes) {
		return "", ErrExternal
	}
	return "files/" + relative, nil
}

func (peer *PeerSync) retainOutgoing(ctx context.Context, refs []syncv1.BlobRef) error {
	if len(refs) == 0 {
		return nil
	}
	r := peer.root
	parent := syncBlobDirectory + "/durable"
	if err := r.ensureDirectory(syncBlobDirectory); err != nil {
		return err
	}
	if err := r.ensureDirectory(parent); err != nil {
		return err
	}
	for _, ref := range refs {
		source, err := peer.blobLocation(ctx, ref)
		if err != nil {
			return err
		}
		target := parent + "/" + ref.SHA256
		if source != target {
			if err := r.copyVerifiedSyncBlob(ctx, target, source, ref); err != nil {
				return err
			}
		}
	}
	return nil
}

func (peer *PeerSync) ReadBlob(ctx context.Context, ref syncv1.BlobRef, now time.Time) (io.ReadCloser, error) {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return nil, err
	}
	var approved syncv1.BlobRef
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "blob", ref.SHA256, &approved)
	if err != nil {
		return nil, err
	}
	if !found || approved != ref {
		return nil, ErrNotFound
	}
	location, err := peer.blobLocation(ctx, ref)
	if err != nil {
		return nil, err
	}
	if err := peer.root.check(location, false); err != nil {
		return nil, err
	}
	return peer.root.dir.Open(location)
}

func (peer *PeerSync) PutBlob(ctx context.Context, ref syncv1.BlobRef, source io.Reader, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.checkAccess(ctx, now); err != nil {
		return err
	}
	if !ref.Valid() {
		return syncpeer.ErrInvalid
	}
	parent := syncBlobDirectory + "/durable"
	if _, err := peer.root.receiveSyncBlob(ctx, parent, parent+"/"+ref.SHA256, ref, source); err != nil {
		return err
	}
	return peer.retry(ctx)
}

func (peer *PeerSync) recordProjectionState(ctx context.Context, tx *sql.Tx, op syncpeer.Operation, state string) error {
	id := op.ID()
	decision := syncpeer.Decision{Operation: id, Writer: op.Writer, RequestID: op.RequestID, State: "waiting", Code: state}
	if state == "applied" || state == "conflict" || state == "invalid" {
		decision.State = "needs_attention"
		if state == "applied" {
			decision.State, decision.Code = "accepted", ""
		}
		if err := peerRemove(ctx, tx, peer.namespace(), "waiting", id); err != nil {
			return err
		}
	} else if err := peerPut(ctx, tx, peer.namespace(), "waiting", id, true); err != nil {
		return err
	}
	return peerPut(ctx, tx, peer.namespace(), "decision", id, decision)
}

func (peer *PeerSync) retry(ctx context.Context) error {
	waiting, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), "waiting")
	if err != nil {
		return err
	}
	for len(waiting) > 0 {
		remaining := waiting[:0]
		for _, row := range waiting {
			operation, err := peer.operation(ctx, row.Key)
			if err != nil {
				return err
			}
			resolved, err := peer.materialize(ctx, operation)
			if err != nil {
				return err
			}
			if !resolved {
				remaining = append(remaining, row)
			}
		}
		if len(remaining) == len(waiting) {
			break
		}
		waiting = remaining
	}
	return peer.flush(ctx)
}

func (peer *PeerSync) materialize(ctx context.Context, op syncpeer.Operation) (bool, error) {
	r := peer.root
	if !r.canProject(op.Unit) {
		return false, nil
	}
	source := syncv1.Peer{DeviceID: op.Writer, Epoch: peer.binding.Trust.ModeEpoch}
	if err := r.stageSyncFileObjects(ctx, syncv1.Batch{Epoch: source.Epoch, Units: []syncv1.Unit{op.Unit}}); err != nil {
		if !errors.Is(err, ErrForbidden) && !errors.Is(err, ErrTypedRow) {
			return false, err
		}
		return true, peer.commit(ctx, func(tx *sql.Tx) error {
			if err := r.markTransaction(ctx, tx, op.Unit.Transaction.ID, "invalid"); err != nil {
				return err
			}
			return peer.recordProjectionState(ctx, tx, op, "invalid")
		})
	}
	var resolved bool
	err := peer.commit(ctx, func(tx *sql.Tx) error {
		projected, _, domains, files, err := r.projectTransaction(ctx, tx, source, op.RequestID, op.Unit)
		if err != nil {
			return err
		}
		var record transactionRecord
		found, err := graphValue(ctx, tx, "v2tx:"+op.Unit.Transaction.ID, &record)
		if err != nil || !found {
			return errors.Join(ErrIncompatible, err)
		}
		if record.State == "conflict" && peer.pairFile(op.Unit) != "" {
			prior, err := peer.competingFile(ctx, tx, op, record)
			if err != nil {
				return err
			}
			if prior != nil {
				projected, files, err = peer.projectFilePair(ctx, tx, source, op, *prior)
				if err != nil {
					return err
				}
				if files {
					record.State = "applied"
					domains = map[string]bool{"platform": true}
				}
			}
		}
		if err := peer.recordProjectionState(ctx, tx, op, record.State); err != nil {
			return err
		}
		resolved = record.State != "waiting"
		if record.State != "applied" && !(record.State == "conflict" && (files || mobileHomeFileID(record.Unit) != "")) {
			return nil
		}
		entry := syncv1.Entry{RequestID: op.RequestID, WriterID: op.Writer, Units: []syncv1.CommittedUnit{projected}}
		if err := r.observeSyncStamps(ctx, tx, source.Epoch, entry.Units); err != nil {
			return err
		}
		if err := advanceQueryDomains(ctx, tx, domains); err != nil {
			return err
		}
		if files {
			if err := bumpFileQueryRevision(ctx, tx); err != nil {
				return err
			}
		}
		return peerPut(ctx, tx, peer.namespace(), "publication", op.ID(), entry)
	})
	return resolved, err
}

func (peer *PeerSync) flush(ctx context.Context) error {
	r := peer.root
	pending, err := peerRows(ctx, r.db["state"], peer.namespace(), "publication")
	if err != nil {
		return err
	}
	for _, row := range pending {
		var entry syncv1.Entry
		if json.Unmarshal(row.Body, &entry) != nil {
			return ErrIncompatible
		}
		if err := r.beginSharedWrite(ctx); err != nil {
			return err
		}
		err = func() error {
			defer r.sharedWrites.Unlock()
			r.mu.Lock()
			defer r.mu.Unlock()
			if err := r.publishSyncFiles(ctx, entry.Units); err != nil {
				return err
			}
			tx, err := r.db["state"].BeginTx(ctx, nil)
			if err != nil {
				return err
			}
			defer tx.Rollback()
			if err := peerRemove(ctx, tx, peer.namespace(), "publication", row.Key); err != nil {
				return err
			}
			if err := r.commitSharedState(tx); err != nil {
				return err
			}
			r.publishSyncState(ctx, entry)
			return nil
		}()
		if err != nil {
			return err
		}
	}
	return nil
}

func (peer *PeerSync) Decision(ctx context.Context, writer, request string) (syncpeer.Decision, error) {
	var result syncpeer.Decision
	id := (syncpeer.Operation{Writer: writer, Mutation: syncpeer.Mutation{RequestID: request}}).ID()
	found, err := peerGet(ctx, peer.root.db["state"], peer.namespace(), "decision", id, &result)
	if err == nil && !found {
		err = ErrNotFound
	}
	return result, err
}
