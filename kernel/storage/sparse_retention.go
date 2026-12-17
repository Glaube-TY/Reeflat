package storage

import (
	"archive/zip"
	"context"
	"database/sql"
	"encoding/hex"
	"errors"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func sparseRestoreBudget(parent string, archive *zip.Reader) error {
	var total uint64
	for _, entry := range archive.File {
		name := strings.ToLower(entry.Name)
		if !strings.HasPrefix(name, sparseObjects+"/") && !strings.HasPrefix(name, sparseIncoming+"/") {
			continue
		}
		if !sparseDigest(filepath.Base(name)) || entry.UncompressedSize64 > f.MaxObjectBytes {
			return ErrIncompatible
		}
		total += entry.UncompressedSize64
		if total > uint64(sparseCapacity+sparseInFlight) {
			return ErrInsufficientStorage
		}
	}
	for {
		if _, err := os.Stat(parent); !errors.Is(err, os.ErrNotExist) {
			break
		}
		parent = filepath.Dir(parent)
	}
	free, err := availableStorage(parent)
	if err != nil {
		return err
	}
	if free < total+64<<20 {
		return ErrInsufficientStorage
	}
	return nil
}

func (v *SparseView) ReadAttachment(ctx context.Context, entity, field, version string, offset, length int64, out io.Writer) error {
	if !v.allowed(field, f.Read) {
		return f.ErrDenied
	}
	if offset < 0 || length < 0 || out == nil {
		return f.ErrInvalid
	}
	r := v.root
	r.attachments.gate.RLock()
	defer r.attachments.gate.RUnlock()
	var hash string
	var size int64
	err := r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		if _, _, err := v.current(ctx, tx); err != nil {
			return err
		}
		return tx.QueryRowContext(ctx, "SELECT o.sha256,o.bytes FROM sparse_assets a JOIN sparse_attachments b USING(version_id) JOIN sparse_objects o USING(object_id) JOIN sparse_records r ON r.entity_id=a.entity WHERE a.entity=? AND a.field=? AND a.version_id=? AND r.collection=? AND r.deleted=0 AND b.deleted=0", entity, field, version, v.access.Collection).Scan(&hash, &size)
	})
	if err != nil {
		return err
	}
	return r.readSparseRange(ctx, hash, size, offset, length, out)
}
func (r *Root) readSparseRange(ctx context.Context, hash string, size, offset, length int64, out io.Writer) error {
	if offset < 0 || length < 0 || !sparseDigest(hash) || offset > size || length > size-offset {
		return f.ErrInvalid
	}
	file, err := r.openSparseFile(sparseObjects+"/"+hash, size)
	if err != nil {
		return err
	}
	defer file.Close()
	n, err := sparseCopy(ctx, out, io.NewSectionReader(file, offset, length), length)
	if err == nil && n != length {
		return io.ErrUnexpectedEOF
	}
	return err
}

func sparseDigest(hash string) bool {
	if len(hash) != 64 || strings.ToLower(hash) != hash {
		return false
	}
	_, err := hex.DecodeString(hash)
	return err == nil
}

func sparseReferences(ctx context.Context, db *sql.DB) (map[string]int64, error) {
	refs := map[string]int64{}
	rows, err := db.QueryContext(ctx, "SELECT sha256,bytes FROM sparse_objects")
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var hash string
		var size int64
		if err = rows.Scan(&hash, &size); err != nil {
			return nil, err
		}
		if !sparseDigest(hash) || size < 0 || size > f.MaxObjectBytes {
			return nil, ErrIncompatible
		}
		refs[hash] = size
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	entries, err := db.QueryContext(ctx, "SELECT envelope FROM sparse_journal UNION ALL SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'sparse-review:*'")
	if err != nil {
		return nil, err
	}
	defer entries.Close()
	for entries.Next() {
		var raw []byte
		if err = entries.Scan(&raw); err != nil {
			return nil, err
		}
		entry, err := v.DecodeSparse(raw)
		if err != nil {
			return nil, err
		}
		for _, op := range entry.Transaction.Operations {
			if m := op.Manifest; m != nil {
				if err = m.Validate(); err != nil {
					return nil, err
				}
				if n, ok := refs[m.SHA256]; ok && n != m.Bytes {
					return nil, ErrIncompatible
				}
				refs[m.SHA256] = m.Bytes
			}
		}
	}
	return refs, entries.Err()
}

func (r *Root) verifySparseFiles(ctx context.Context, db *sql.DB) error {
	refs, err := sparseReferences(ctx, db)
	if err != nil {
		return err
	}
	for hash, size := range refs {
		if err = r.checkObject(ctx, hash, size, io.Discard); err != nil {
			return err
		}
	}
	return nil
}

type SparseRetention struct {
	Offline, Snapshot, Pending bool
}

func (r *Root) CollectSparseObjects(ctx context.Context, check func(context.Context, string) (SparseRetention, error)) (int, error) {
	if contract.IsReadOnly(ctx) || check == nil {
		return 0, ErrForbidden
	}
	r.attachments.gate.Lock()
	defer r.attachments.gate.Unlock()
	if r.closed.Load() || r.generation == nil || !r.generation.Features.Sparse() {
		return 0, ErrForbidden
	}
	refs, err := sparseReferences(ctx, r.db["state"])
	if err != nil {
		return 0, err
	}
	db := r.db["runtime"]
	rows, err := db.QueryContext(ctx, "SELECT request,sha256,stage,lease FROM sparse_uploads")
	if err != nil {
		return 0, err
	}
	defer rows.Close()
	stale := map[string]string{}
	now := time.Now().Unix()
	for rows.Next() {
		var request, hash, path string
		var lease int64
		if err = rows.Scan(&request, &hash, &path, &lease); err != nil {
			return 0, err
		}
		if !sparseDigest(hash) || !strings.HasPrefix(path, sparseIncoming+"/") || !sparseDigest(strings.TrimPrefix(path, sparseIncoming+"/")) {
			return 0, ErrIncompatible
		}
		if lease >= now {
			refs[hash] = 0
			continue
		}
		pins, err := check(ctx, hash)
		if err != nil {
			return 0, err
		}
		if pins != (SparseRetention{}) {
			refs[hash] = 0
			continue
		}
		stale[request] = path
	}
	if err = rows.Err(); err != nil {
		return 0, err
	}
	for request, path := range stale {
		if err = r.check(path, true); err != nil {
			return 0, err
		}
		if err = r.dir.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			return 0, err
		}
		if _, err = db.ExecContext(ctx, "DELETE FROM sparse_uploads WHERE request=?", request); err != nil {
			return 0, err
		}
	}
	files, err := fs.ReadDir(r.dir.FS(), sparseObjects)
	if errors.Is(err, os.ErrNotExist) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	removed := 0
	for _, entry := range files {
		hash := entry.Name()
		if _, ok := refs[hash]; ok || !sparseDigest(hash) || !entry.Type().IsRegular() {
			continue
		}
		pins, err := check(ctx, hash)
		if err != nil {
			return removed, err
		}
		if pins != (SparseRetention{}) {
			continue
		}
		name := sparseObjects + "/" + hash
		if err = r.check(name, false); err != nil {
			return removed, err
		}
		if err = ctx.Err(); err != nil {
			return removed, err
		}
		if err = r.dir.Remove(name); err != nil {
			return removed, err
		}
		removed++
	}
	return removed, r.synchronizeDirectory(sparseObjects)
}
