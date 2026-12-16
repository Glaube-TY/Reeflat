package storage

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) coldObjects(ctx context.Context, src io.Reader, refs []syncv1.BlobRef) error {
	defer syncv1.Measure(ctx, "cold.objects")()
	for _, ref := range refs {
		if !ref.Valid() {
			return ErrIncompatible
		}
		folder := syncBlobDirectory + "/durable"
		if _, err := r.receiveSyncBlob(ctx, syncBlobDirectory, folder+"/"+ref.SHA256, ref, io.LimitReader(src, int64(ref.Bytes))); err != nil {
			return err
		}
	}
	return nil
}

func (r *Root) coldBatch(ctx context.Context, epoch string, domains map[string]int, page SyncPage) error {
	for len(page) > 0 {
		var group syncGroup
		n := 0
		for _, input := range page {
			if len(input.entry.Units) != 1 || !r.includeBoundedUnit(&group, input.entry.Units[0].Original, domains, 64) {
				break
			}
			n++
		}
		if n == 0 {
			n = 1
			group.files = hasSyncFileChanges(page[0].entry.Units)
		}
		stage := syncv1.Measure(ctx, "cold.immutable")
		err := r.stageObjects(ctx, n, group.files, func(work context.Context, i int) error { return r.stageSyncCommitted(work, epoch, page[i].entry.Units) })
		stage()
		if err != nil {
			return err
		}
		if err := r.applyReceived(ctx, epoch, page[:n], domains, false, group.files); err != nil {
			return err
		}
		if err := r.fileWriteCheckpoint(ctx, "cold-batch"); err != nil {
			return err
		}
		page = page[n:]
	}
	return nil
}

func (r *Root) deriveCold(ctx context.Context, cut syncv1.ColdCut, src io.Reader, domains map[string]int) error {
	buffered := bufio.NewReader(src)
	pack, err := gzip.NewReader(buffered)
	if err != nil {
		return err
	}
	defer pack.Close()
	pack.Multistream(false)
	content := &io.LimitedReader{R: pack, N: coldPackLimit}
	hash := sha256.New()
	for {
		row, err := readColdFrame(content, syncv1.MaxPullBytes)
		if err != nil {
			return err
		}
		if len(row) == 0 {
			break
		}
		hash.Write(row)
	}
	if hex.EncodeToString(hash.Sum(nil)) != cut.State {
		return ErrIncompatible
	}
	var baseline []syncv1.Entity
	total := 0
	for {
		body, err := readColdFrame(content, syncv1.MaxPullBytes)
		if err != nil {
			return err
		}
		if len(body) == 0 {
			break
		}
		total += len(body)
		var entity syncv1.Entity
		if cut.FloorSeq != 1 || total > 16<<20 || syncv1.Decode(body, &entity) != nil || !entity.EntityKey.Valid() || !syncAllowed(domains, entity.Domain) {
			return ErrIncompatible
		}
		if err := r.coldObjects(ctx, content, entity.References()); err != nil {
			return err
		}
		baseline = append(baseline, entity)
	}
	if cut.FloorSeq != 0 {
		if len(baseline) == 0 {
			return ErrIncompatible
		}
		if err := r.StageSyncBaseline(ctx, cut.Epoch, baseline); err != nil {
			return err
		}
		if err := r.ApplySyncBaseline(ctx, cut.Epoch, cut.FloorSeq, baseline, domains); err != nil {
			return err
		}
	}
	var page SyncPage
	var history []byte
	total = 0
	for seq := cut.FloorSeq + 1; seq <= cut.LatestSeq; seq++ {
		proof, err := readColdFrame(content, 1024)
		if err != nil {
			return err
		}
		var author coldAuthor
		if syncv1.Decode(proof, &author) != nil || !contract.IsID(author.Writer) {
			return ErrForbidden
		}
		body, err := readColdFrame(content, syncv1.MaxPullBytes)
		if err != nil {
			return err
		}
		var entry syncv1.Entry
		history, err = appendColdHistory(history, proof, body)
		if err != nil {
			return err
		}
		if err := syncv1.Timed(ctx, "cold.decode", func() error { return json.Unmarshal(body, &entry) }); err != nil || entry.Seq != seq || entry.WriterID != author.Writer || !contract.IsID(entry.RequestID) || len(entry.Units) != 1 {
			return ErrIncompatible
		}
		unit := entry.Units[0]
		if unit.Original == nil || unit.Original.Transaction == nil || !bytes.Equal(unit.Original.Transaction.PublicKey, author.Key) || syncUnitUnavailable(unit, domains, nil) || !r.projectionAvailable(transactionOwner(*unit.Original)) {
			return ErrForbidden
		}
		if err := r.coldObjects(ctx, content, syncEntryBlobs(entry)); err != nil {
			return err
		}
		page = append(page, syncInput{entry, body})
		total += len(body)
		if total >= 4<<20 || len(page) >= 128 || seq == cut.LatestSeq {
			if _, err := r.dir.Lstat(syncBlobDirectory + "/durable"); err == nil {
				if err := r.synchronizeDirectory(syncBlobDirectory + "/durable"); err != nil {
					return err
				}
			}
			if err := syncv1.Timed(ctx, "cold.derive", func() error { return r.coldBatch(ctx, cut.Epoch, domains, page) }); err != nil {
				return err
			}
			page = nil
			total = 0
		}
	}
	if hex.EncodeToString(history) != cut.History {
		return ErrForbidden
	}
	var extra [1]byte
	if n, err := content.Read(extra[:]); n != 0 || err != io.EOF || content.N == 0 {
		return ErrIncompatible
	}
	if _, err := buffered.Peek(1); err != io.EOF {
		return ErrIncompatible
	}
	return r.verifyCold(ctx, cut)
}

func (r *Root) verifyCold(ctx context.Context, cut syncv1.ColdCut) error {
	defer syncv1.Measure(ctx, "cold.verify")()
	var valid bool
	err := r.db["state"].QueryRowContext(ctx, "SELECT last_applied_seq=? AND pending_entry IS NULL AND held_entries IS NULL FROM sync_cursor WHERE space_id=? AND epoch=?", cut.LatestSeq, r.spaceID, cut.Epoch).Scan(&valid)
	if err != nil || !valid {
		return errors.Join(ErrConflict, err)
	}
	state, err := coldState(ctx, r.db["state"], nil)
	if err != nil || state != cut.State {
		return errors.Join(ErrIncompatible, err)
	}
	if err := r.verifyImmutableFileClosure(r.db["state"]); err != nil {
		return err
	}
	if err := r.verifyColdFiles(ctx); err != nil {
		return err
	}
	return r.admitPlatformStores()
}

func (r *Root) verifyColdFiles(ctx context.Context) error {
	store := r.db["runtime"]
	if err := requireProjectionBudget(ctx, store); err != nil {
		return err
	}
	rows, err := queryRows(ctx, store, "SELECT "+projectionColumns+" FROM plugin_file_projections")
	if err != nil {
		return err
	}
	ready := make(map[projectionKey]*fileProjection, len(rows))
	for _, row := range rows {
		projection, err := projectionFromRow(row.(map[string]any))
		if err != nil || projection.phase != "ready" {
			return errors.Join(ErrIncompatible, err)
		}
		key := projectionKey{projection.module, projection.fileID}
		if ready[key] != nil {
			return ErrIncompatible
		}
		ready[key] = projection
	}
	active, err := r.db["state"].QueryContext(ctx, `SELECT f.module_key,f.file_id,v.version_id,o.content_hash,o.size
		FROM managed_files f LEFT JOIN managed_file_versions v ON f.file_id=v.file_id AND f.revision=v.revision
		LEFT JOIN file_objects o ON v.object_id=o.object_id WHERE f.deleted_at IS NULL`)
	if err != nil {
		return err
	}
	defer active.Close()
	buffer := make([]byte, 32<<10)
	for active.Next() {
		var key projectionKey
		var version, hash string
		var size int64
		if err := active.Scan(&key.module, &key.fileID, &version, &hash, &size); err != nil {
			return err
		}
		p := ready[key]
		if p == nil || p.baseline == nil || p.baseline.VersionID != version || p.baseline.ContentHash != hash || p.baseline.Size != size {
			return ErrIncompatible
		}
		location := "files/" + key.module + "/" + p.location
		if err := r.check(location, false); err != nil {
			return err
		}
		if err := verifyImmutableObject(r.dir, location, size, hash, buffer); err != nil {
			return err
		}
	}
	return active.Err()
}

func (r *Root) ExtendColdHistory(previous string, raw json.RawMessage) (string, error) {
	chain, err := hex.DecodeString(previous)
	var entry syncv1.Entry
	if err != nil || len(chain) != sha256.Size || syncv1.Decode(raw, &entry) != nil || len(entry.Units) != 1 {
		return "", ErrIncompatible
	}
	unit := entry.Units[0].Original
	if unit == nil || unit.Transaction == nil || !r.projectionAvailable(transactionOwner(*unit)) {
		return "", ErrForbidden
	}
	proof, err := json.Marshal(coldAuthor{entry.WriterID, unit.Transaction.PublicKey})
	if err != nil {
		return "", err
	}
	next, err := appendColdHistory(chain, proof, raw)
	return hex.EncodeToString(next), err
}
