package storage

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"encoding/json/jsontext"
	jsonv2 "encoding/json/v2"
	"errors"
	"io"
	"strconv"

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
			if len(input.entry.Units) != 1 || !r.includeBoundedUnit(&group, input.entry.Units[0].Original, domains, 64, "") {
				break
			}
			n++
		}
		if n == 0 {
			n = 1
			for _, change := range page[0].entry.Units[0].Original.Changes {
				if change.Wire() == "platform:managed-file" {
					group.files = true
					break
				}
			}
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

var coldClocks = jsonv2.WithUnmarshalers(jsonv2.UnmarshalFromFunc(func(d *jsontext.Decoder, stamp *syncv1.TimeStamp) error {
	begin, err := d.ReadToken()
	if err != nil || begin.Kind() != '[' {
		return ErrIncompatible
	}
	millis, err := d.ReadToken()
	if err != nil || millis.Kind() != '"' {
		return ErrIncompatible
	}
	stamp.Millis, err = syncv1.ParseSequence(millis.String())
	if err != nil {
		return err
	}
	logical, err := d.ReadToken()
	if err != nil || logical.Kind() != '0' {
		return ErrIncompatible
	}
	n, err := strconv.ParseUint(logical.String(), 10, 16)
	if err != nil {
		return err
	}
	stamp.Logical = uint16(n)
	end, err := d.ReadToken()
	if err != nil || end.Kind() != ']' {
		return ErrIncompatible
	}
	return nil
}))

func decodeColdOriginal(body []byte, entry *syncv1.Entry) error {
	var wire struct {
		Seq       syncv1.Sequence `json:"seq"`
		WriterID  string          `json:"writerId"`
		RequestID string          `json:"requestId"`
		Units     []struct {
			Original       *syncv1.Unit           `json:"original"`
			WorkspaceClear *syncv1.WorkspaceClear `json:"workspaceClear"`
		} `json:"units"`
	}
	if err := jsonv2.Unmarshal(body, &wire, coldClocks); err != nil || len(wire.Units) != 1 {
		return ErrIncompatible
	}
	u := wire.Units[0]
	if u.WorkspaceClear != nil && u.WorkspaceClear.Stamp.Writer != wire.WriterID {
		return ErrIncompatible
	}
	*entry = syncv1.Entry{Seq: wire.Seq, WriterID: wire.WriterID, RequestID: wire.RequestID, Units: []syncv1.CommittedUnit{{Original: u.Original}}}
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
	if projection := r.projection.Load(); projection != nil && projection.BeginReplay != nil {
		var finish func()
		ctx, finish = projection.BeginReplay(ctx)
		defer finish()
	}
	var page SyncPage
	var group syncGroup
	var objects []coldObject
	var history []byte
	total = 0
	var pending <-chan error
	wait := func() error {
		if pending == nil {
			return nil
		}
		err := <-pending
		pending = nil
		return err
	}
	defer wait()
	flush := func() error {
		if len(page) == 0 {
			return nil
		}
		var prepared *coldPreparation
		if group.count > 0 {
			var err error
			prepared, err = r.prepareCreations(ctx, cut.Epoch, page)
			if err != nil {
				return err
			}
		}
		if err := wait(); err != nil {
			return err
		}
		if prepared == nil {
			if err := r.commitColdPage(ctx, cut.Epoch, domains, page, objects, nil); err != nil {
				return err
			}
		} else {
			done := make(chan error, 1)
			pending = done
			work := syncv1.TransferWorker(ctx)
			go func(batch SyncPage, files []coldObject) {
				done <- r.commitColdPage(work, cut.Epoch, domains, batch, files, prepared)
			}(page, objects)
		}
		page, objects, group, total = nil, nil, syncGroup{}, 0
		return nil
	}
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
		if err := syncv1.Timed(ctx, "cold.decode", func() error { return decodeColdOriginal(body, &entry) }); err != nil || entry.Seq != seq || entry.WriterID != author.Writer || !contract.IsID(entry.RequestID) || len(entry.Units) != 1 {
			return ErrIncompatible
		}
		unit := entry.Units[0]
		if unit.Original == nil || unit.Original.Transaction == nil || !bytes.Equal(unit.Original.Transaction.PublicKey, author.Key) || syncUnitUnavailable(unit, domains, nil) || !r.canProject(*unit.Original) {
			return ErrForbidden
		}
		refs := syncEntryBlobs(entry)
		object, direct := coldObjectFor(unit.Original, refs)
		direct = direct && r.coldCreation(unit.Original)
		if len(page) > 0 && (direct != (group.count > 0) || total+len(body) > 4<<20 || len(page) >= 128) {
			if err := flush(); err != nil {
				return err
			}
		}
		if direct && !r.includeBoundedUnit(&group, unit.Original, domains, 128, coldNoteTree) {
			if err := flush(); err != nil {
				return err
			}
			direct = r.includeBoundedUnit(&group, unit.Original, domains, 128, coldNoteTree)
		}
		if !direct {
			if err := wait(); err != nil {
				return err
			}
			if err := r.coldObjects(ctx, content, refs); err != nil {
				return err
			}
		} else if object.name != "" {
			object.content = make([]byte, int(object.ref.Bytes))
			if _, err := io.ReadFull(content, object.content); err != nil || digest(object.content) != object.ref.SHA256 {
				return ErrIncompatible
			}
			objects = append(objects, object)
		}
		page = append(page, syncInput{entry, body})
		total += len(body)
	}
	if err := flush(); err != nil {
		return err
	}
	if err := wait(); err != nil {
		return err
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

func (r *Root) commitColdPage(ctx context.Context, epoch string, domains map[string]int, page SyncPage, objects []coldObject, prepared *coldPreparation) (result error) {
	defer func() {
		if result == nil {
			coldProgress(ctx, "", int64(len(page)))
		}
	}()
	defer syncv1.Measure(ctx, "cold.derive")()
	if prepared != nil {
		applied, err := r.applyColdCreations(ctx, epoch, page, objects, prepared)
		if err != nil || applied {
			return err
		}
		for _, object := range objects {
			if err := r.coldObjects(ctx, bytes.NewReader(object.content), []syncv1.BlobRef{object.ref}); err != nil {
				return err
			}
		}
	}
	if _, err := r.dir.Lstat(syncBlobDirectory + "/durable"); err == nil {
		if err := r.synchronizeDirectory(syncBlobDirectory + "/durable"); err != nil {
			return err
		}
	}
	return r.coldBatch(ctx, epoch, domains, page)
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
	paused := map[string]bool{}
	modules, err := queryRows(ctx, r.db["state"], "SELECT DISTINCT module_key FROM managed_files WHERE deleted_at IS NULL")
	if err != nil {
		return err
	}
	for _, module := range modules {
		if err := r.checkExtensionProjection(ctx, r.db["state"], module.(map[string]any)["module_key"].(string), paused); err != nil {
			return err
		}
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
		if paused[key.module] {
			continue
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
	if unit == nil || unit.Transaction == nil || !r.canProject(*unit) {
		return "", ErrForbidden
	}
	proof, err := json.Marshal(coldAuthor{entry.WriterID, unit.Transaction.PublicKey})
	if err != nil {
		return "", err
	}
	next, err := appendColdHistory(chain, proof, raw)
	return hex.EncodeToString(next), err
}
