package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"hash"
	"io"
	"io/fs"
	"os"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const (
	sparseObjects        = "files/.platform/attachments"
	sparseIncoming       = "files/.platform/attachment-staging"
	sparseCapacity int64 = 8 << 30
	sparseInFlight int64 = 256 << 20
	sparseBuffer         = 128 << 10
)

type sparseStorage struct {
	backup   sync.RWMutex
	gate     sync.RWMutex
	mu       sync.Mutex
	active   map[string]bool
	prefixes map[string]hash.Hash
}
type uploadSlot struct {
	request, path, prefix string
	offset                int64
}

func sparseCopy(ctx context.Context, dst io.Writer, src io.Reader, n int64) (int64, error) {
	return io.CopyBuffer(dst, io.LimitReader(backupReader{ctx, src}, n), make([]byte, sparseBuffer))
}
func (r *Root) openSparseFile(path string, size int64) (*os.File, error) {
	if err := r.check(path, false); err != nil {
		return nil, err
	}
	file, err := r.dir.Open(path)
	if err != nil {
		return nil, err
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() != size {
		return nil, errors.Join(ErrIncompatible, err, file.Close())
	}
	if err = singleLink(file); err != nil {
		return nil, errors.Join(err, file.Close())
	}
	return file, nil
}
func (r *Root) streamObject(ctx context.Context, m f.Manifest, w io.Writer) error {
	if err := m.Validate(); err != nil {
		return err
	}
	return r.checkObject(ctx, m.SHA256, m.Bytes, w)
}
func (r *Root) checkObject(ctx context.Context, sum string, size int64, w io.Writer) error {
	file, err := r.openSparseFile(sparseObjects+"/"+sum, size)
	if err != nil {
		return err
	}
	defer file.Close()
	hash := sha256.New()
	n, err := sparseCopy(ctx, io.MultiWriter(hash, w), file, size+1)
	if err != nil {
		return err
	}
	if n != size || hex.EncodeToString(hash.Sum(nil)) != sum {
		return ErrIncompatible
	}
	return ctx.Err()
}

func (s *SparseReplica) objectAuthority(ctx context.Context, entry v.SparseEnvelope, index int) (f.Manifest, string, error) {
	var empty f.Manifest
	if err := s.authorize(ctx, s.hello); err != nil {
		return empty, "", err
	}
	t := entry.Transaction
	id, _, err := s.verifyEntry(entry)
	if err != nil {
		return empty, "", err
	}
	if index < 0 || index >= len(t.Operations) || t.Operations[index].Manifest == nil {
		return empty, "", f.ErrInvalid
	}
	return *t.Operations[index].Manifest, id, nil
}

func (r *Root) reserveSparse(ctx context.Context, t v.SparseTransaction, m f.Manifest, id string) (uploadSlot, error) {
	store := &r.attachments
	store.mu.Lock()
	defer store.mu.Unlock()
	slot := uploadSlot{request: t.Request + "/" + m.ObjectID, path: sparseIncoming + "/" + digest([]byte(id+m.ObjectID))}
	if store.active[slot.request] {
		return slot, f.ErrConflict
	}
	for _, name := range []string{sparseIncoming, sparseObjects} {
		if err := r.ensureDirectory(name); err != nil {
			return slot, err
		}
	}
	db := r.db["runtime"]
	var existing string
	err := db.QueryRowContext(ctx, "SELECT stage,received,prefix_hash FROM sparse_uploads WHERE request=?", slot.request).Scan(&existing, &slot.offset, &slot.prefix)
	if err == nil && existing != slot.path {
		return slot, f.ErrReuse
	}
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return slot, err
	}
	var reserved, remaining int64
	var count int
	if err = db.QueryRowContext(ctx, "SELECT coalesce(sum(bytes),0),coalesce(sum(bytes-received),0),count(*) FROM sparse_uploads WHERE request<>? AND received<bytes", slot.request).Scan(&reserved, &remaining, &count); err != nil {
		return slot, err
	}
	if count >= 16 || reserved+m.Bytes > sparseInFlight {
		return slot, f.ErrTooLarge
	}
	entries, err := fs.ReadDir(r.dir.FS(), sparseObjects)
	if err != nil {
		return slot, err
	}
	used := reserved + m.Bytes
	for _, entry := range entries {
		info, err := r.dir.Lstat(sparseObjects + "/" + entry.Name())
		if err != nil {
			return slot, err
		}
		used += info.Size()
		if used > sparseCapacity {
			return slot, f.ErrTooLarge
		}
	}
	free, err := availableStorage(r.path)
	if err != nil {
		return slot, err
	}
	if int64(free) < remaining+m.Bytes-slot.offset+(64<<20) {
		return slot, ErrInsufficientStorage
	}
	if existing == "" {
		slot.prefix = digest(nil)
		if _, err = db.ExecContext(ctx, "INSERT INTO sparse_uploads VALUES(?,?,?,?,?,?,?,?,?,?,?,?)", slot.request, t.Author, t.Dataset, m.AttachmentID, m.VersionID, m.ObjectID, m.SHA256, m.Bytes, 0, slot.prefix, slot.path, time.Now().Add(24*time.Hour).Unix()); err != nil {
			return slot, err
		}
	}
	if store.active == nil {
		store.active = map[string]bool{}
	}
	store.active[slot.request] = true
	return slot, nil
}

func (s *SparseReplica) Upload(ctx context.Context, entry v.SparseEnvelope, index int, offset int64, src io.Reader) (int64, error) {
	if contract.IsReadOnly(ctx) {
		return 0, ErrForbidden
	}
	m, id, err := s.objectAuthority(ctx, entry, index)
	if err != nil {
		return 0, err
	}
	r := s.root
	store := &r.attachments
	store.gate.RLock()
	defer store.gate.RUnlock()
	store.backup.RLock()
	defer store.backup.RUnlock()
	if r.closed.Load() {
		return 0, ErrConflict
	}
	if err = r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		var bound bool
		if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sparse_replica WHERE binding=?)", s.binding).Scan(&bound); err != nil {
			return err
		}
		if !bound {
			return f.ErrDenied
		}
		return nil
	}); err != nil {
		return 0, err
	}
	if err = r.streamObject(ctx, m, io.Discard); err == nil {
		return m.Bytes, nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return 0, err
	}
	return r.writeSparseObject(ctx, entry.Transaction, m, id, offset, src, func() error { return s.authorize(ctx, s.hello) }, false)
}
func (r *Root) writeSparseObject(ctx context.Context, t v.SparseTransaction, m f.Manifest, id string, offset int64, src io.Reader, authorize func() error, framed bool) (int64, error) {
	store := &r.attachments
	slot, err := r.reserveSparse(ctx, t, m, id)
	if err != nil {
		return 0, err
	}
	defer func() { store.mu.Lock(); delete(store.active, slot.request); store.mu.Unlock() }()
	if framed && slot.offset == m.Bytes && slot.prefix == m.SHA256 {
		if err = r.streamObject(ctx, m, io.Discard); err == nil {
			return m.Bytes, authorize()
		} else if !errors.Is(err, os.ErrNotExist) {
			return 0, err
		}
	}
	if framed && src == nil {
		return slot.offset, nil
	}
	if err = r.check(slot.path, true); err != nil {
		return 0, err
	}
	flags := os.O_RDWR
	if slot.offset == 0 {
		flags |= os.O_CREATE
	}
	file, err := r.dir.OpenFile(slot.path, flags, 0600)
	if err != nil {
		return 0, err
	}
	defer file.Close()
	if err = singleLink(file); err != nil {
		return 0, err
	}
	var prefix hash.Hash
	if framed {
		store.mu.Lock()
		prefix = store.prefixes[slot.path]
		delete(store.prefixes, slot.path)
		store.mu.Unlock()
	}
	n := int64(0)
	if prefix == nil || hex.EncodeToString(prefix.Sum(nil)) != slot.prefix {
		prefix = sha256.New()
		n, err = sparseCopy(ctx, prefix, file, slot.offset)
	} else {
		info, statErr := file.Stat()
		if statErr != nil {
			return 0, statErr
		}
		if info.Size() < slot.offset {
			return 0, ErrIncompatible
		}
		n, err = file.Seek(slot.offset, io.SeekStart)
	}
	if err != nil {
		return 0, err
	}
	if n != slot.offset || hex.EncodeToString(prefix.Sum(nil)) != slot.prefix {
		return 0, ErrIncompatible
	}
	if err = file.Truncate(n); err != nil {
		return 0, err
	}
	if src == nil {
		return n, nil
	}
	if n != offset {
		return n, f.ErrBasis
	}
	progress := func() error {
		if err := file.Sync(); err != nil {
			return err
		}
		_, err := r.db["runtime"].ExecContext(ctx, "UPDATE sparse_uploads SET received=?,prefix_hash=?,lease=? WHERE request=?", n, hex.EncodeToString(prefix.Sum(nil)), time.Now().Add(24*time.Hour).Unix(), slot.request)
		return err
	}
	buf := make([]byte, sparseBuffer)
	pending := int64(0)
	for {
		if err = ctx.Err(); err != nil {
			return n, err
		}
		size, readErr := src.Read(buf[:min(int64(len(buf)), m.Bytes-n+1)])
		if size < 0 || size > len(buf) || n+int64(size) > m.Bytes {
			return n, f.ErrTooLarge
		}
		if size > 0 {
			if _, err = file.Write(buf[:size]); err != nil {
				return n, err
			}
			prefix.Write(buf[:size])
			n += int64(size)
			pending += int64(size)
		} else if readErr == nil {
			return n, io.ErrNoProgress
		}
		if n < m.Bytes && (pending >= 1<<20 || readErr != nil) {
			if err = progress(); err != nil {
				return n, err
			}
			pending = 0
		}
		if readErr != nil {
			if !errors.Is(readErr, io.EOF) {
				return n, readErr
			}
			break
		}
	}
	if n != m.Bytes {
		if framed {
			store.mu.Lock()
			if store.prefixes == nil || len(store.prefixes) >= 16 {
				store.prefixes = map[string]hash.Hash{}
			}
			store.prefixes[slot.path] = prefix
			store.mu.Unlock()
		}
		return n, io.ErrUnexpectedEOF
	}
	if hex.EncodeToString(prefix.Sum(nil)) != m.SHA256 {
		if _, err = r.db["runtime"].ExecContext(ctx, "UPDATE sparse_uploads SET received=0,prefix_hash=? WHERE request=?", digest(nil), slot.request); err != nil {
			return 0, err
		}
		return 0, ErrIncompatible
	}
	if framed {
		if _, err = file.Seek(0, io.SeekStart); err != nil {
			return n, err
		}
		checked := sha256.New()
		copied, err := sparseCopy(ctx, checked, file, m.Bytes+1)
		if err != nil {
			return n, err
		}
		if copied != m.Bytes || hex.EncodeToString(checked.Sum(nil)) != m.SHA256 {
			if _, err = r.db["runtime"].ExecContext(ctx, "UPDATE sparse_uploads SET received=0,prefix_hash=? WHERE request=?", digest(nil), slot.request); err != nil {
				return 0, err
			}
			return 0, ErrIncompatible
		}
	}
	if err = authorize(); err != nil {
		return n, err
	}
	if err = file.Sync(); err != nil {
		return n, err
	}
	if err = file.Close(); err != nil {
		return n, err
	}
	store.mu.Lock()
	defer store.mu.Unlock()
	destination := sparseObjects + "/" + m.SHA256
	if _, err = r.dir.Lstat(destination); errors.Is(err, os.ErrNotExist) {
		if err = r.dir.Rename(slot.path, destination); err != nil {
			return n, err
		}
		if err = r.synchronizeDirectory(sparseObjects); err != nil {
			return n, err
		}
	} else if err != nil {
		return n, err
	} else {
		if err = r.streamObject(ctx, m, io.Discard); err != nil {
			return n, err
		}
		if err = r.dir.Remove(slot.path); err != nil {
			return n, err
		}
	}
	_, err = r.db["runtime"].ExecContext(ctx, "UPDATE sparse_uploads SET received=bytes,prefix_hash=sha256 WHERE request=?", slot.request)
	return n, err
}
