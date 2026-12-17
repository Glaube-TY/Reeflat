package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"io"
	"os"
	"sync/atomic"
)

type sparsePart struct {
	Cut              string
	Sequence, Length int
	SHA256           string
}

func sparseFrame(cut string, i int, entry v.SparseEnvelope) (sparsePart, []byte, error) {
	body, err := json.Marshal(entry)
	if err != nil || len(body) > 5<<20 {
		return sparsePart{}, nil, f.ErrInvalid
	}
	return sparsePart{cut, i, len(body), digest(body)}, body, nil
}
func (pack SparsePack) signingBytes() ([]byte, error) {
	entries := pack.Checkpoint.Entries
	pack.Checkpoint.Entries = nil
	pack.Signature = nil
	h := sha256.New()
	enc := json.NewEncoder(h)
	if err := enc.Encode(pack); err != nil {
		return nil, err
	}
	for i, e := range entries {
		part, _, err := sparseFrame(pack.Checkpoint.Proof, i, e)
		if err != nil {
			return nil, err
		}
		if err = enc.Encode(part); err != nil {
			return nil, err
		}
	}
	return append([]byte("reeflat/sparse-records@1/checkpoint/segments\n"), h.Sum(nil)...), nil
}

type sparseHeader struct {
	Pack  SparsePack
	Count int
}

func writeSparseSegment(out io.Writer, header any) error {
	raw, err := json.Marshal(header)
	if err != nil || len(raw) > 16384 {
		return f.ErrInvalid
	}
	if err = binary.Write(out, binary.BigEndian, uint32(len(raw))); err != nil {
		return err
	}
	n, err := out.Write(raw)
	if err == nil && n != len(raw) {
		return io.ErrShortWrite
	}
	return err
}
func readSparseSegment(in io.Reader, header any) error {
	var size uint32
	if err := binary.Read(in, binary.BigEndian, &size); err != nil {
		return err
	}
	if size > 16384 {
		return f.ErrTooLarge
	}
	raw := make([]byte, size)
	if _, err := io.ReadFull(in, raw); err != nil {
		return err
	}
	return json.Unmarshal(raw, header)
}
func (s *SparseReplica) WriteSegments(ctx context.Context, out io.Writer, pack SparsePack) error {
	if err := s.authorize(ctx, s.hello); err != nil {
		return err
	}
	if err := s.verifyPack(pack); err != nil {
		return err
	}
	entries := pack.Checkpoint.Entries
	pack.Checkpoint.Entries = nil
	if err := writeSparseSegment(out, sparseHeader{pack, len(entries)}); err != nil {
		return err
	}
	for i, e := range entries {
		if err := ctx.Err(); err != nil {
			return err
		}
		part, body, err := sparseFrame(pack.Checkpoint.Proof, i, e)
		if err != nil {
			return err
		}
		if err = writeSparseSegment(out, part); err != nil {
			return err
		}
		n, err := out.Write(body)
		if err != nil {
			return err
		}
		if n != part.Length {
			return io.ErrShortWrite
		}
	}
	return nil
}
func (s *SparseReplica) ReadSegments(ctx context.Context, in io.Reader) (SparsePack, error) {
	var empty SparsePack
	if err := s.authorize(ctx, s.hello); err != nil {
		return empty, err
	}
	var header sparseHeader
	if err := readSparseSegment(in, &header); err != nil {
		return empty, err
	}
	pack := header.Pack
	if err := s.hello.Accept(pack.Checkpoint.Hello); err != nil {
		return empty, err
	}
	if header.Count < 0 || header.Count > pack.Checkpoint.Watermark || pack.Checkpoint.Entries != nil || pack.Binding != s.binding || !s.members[pack.Hub].Hub {
		return empty, f.ErrInvalid
	}
	seen := map[string]bool{}
	for i := range header.Count {
		if err := ctx.Err(); err != nil {
			return empty, err
		}
		var part sparsePart
		if err := readSparseSegment(in, &part); err != nil {
			return empty, err
		}
		if part.Length < 1 || part.Length > 5<<20 || part.Sequence != i || part.Cut != pack.Checkpoint.Proof {
			return empty, f.ErrInvalid
		}
		body := make([]byte, part.Length)
		if _, err := io.ReadFull(in, body); err != nil {
			return empty, err
		}
		if digest(body) != part.SHA256 {
			return empty, ErrIncompatible
		}
		entry, err := v.DecodeSparse(body)
		if err != nil {
			return empty, err
		}
		if seen[entry.Transaction.Request] {
			return empty, f.ErrReuse
		}
		seen[entry.Transaction.Request] = true
		if _, _, err = s.verifyEntry(entry); err != nil {
			return empty, err
		}
		pack.Checkpoint.Entries = append(pack.Checkpoint.Entries, entry)
	}
	if err := s.verifyPack(pack); err != nil {
		return empty, err
	}
	return pack, nil
}

type sparseTransfer struct {
	entry    v.SparseEnvelope
	index    int
	manifest f.Manifest
}

func (s *SparseReplica) objects(ctx context.Context, entries []v.SparseEnvelope) ([]sparseTransfer, error) {
	var objects []sparseTransfer
	seen := map[string]int64{}
	for _, entry := range entries {
		for i, op := range entry.Transaction.Operations {
			if op.Manifest == nil {
				continue
			}
			m, _, err := s.objectAuthority(ctx, entry, i)
			if err != nil {
				return nil, err
			}
			if n, ok := seen[m.SHA256]; ok {
				if n != m.Bytes {
					return nil, f.ErrInvalid
				}
				continue
			}
			seen[m.SHA256] = m.Bytes
			objects = append(objects, sparseTransfer{entry, i, m})
		}
	}
	return objects, nil
}
func (s *SparseReplica) verifyObjects(ctx context.Context, entries []v.SparseEnvelope) error {
	objects, err := s.objects(ctx, entries)
	if err != nil {
		return err
	}
	for _, obj := range objects {
		if err = s.root.streamObject(ctx, obj.manifest, io.Discard); err != nil {
			return err
		}
	}
	return nil
}
func (s *SparseReplica) FetchSparse(ctx context.Context, source *SparseReplica, pack SparsePack) (int64, error) {
	if source == nil || s.root == source.root {
		return 0, f.ErrInvalid
	}
	if err := s.verifyPack(pack); err != nil {
		return 0, err
	}
	if err := source.verifyPack(pack); err != nil {
		return 0, err
	}
	return s.fetchEntries(ctx, source, pack.Checkpoint.Entries)
}
func (s *SparseReplica) FetchIncremental(ctx context.Context, source *SparseReplica, entries ...v.SparseEnvelope) (int64, error) {
	if source == nil || source.root == s.root || source.binding != s.binding {
		return 0, f.ErrDenied
	}
	if err := s.authorize(ctx, s.hello); err != nil {
		return 0, err
	}
	if err := source.authorize(ctx, source.hello); err != nil {
		return 0, err
	}
	err := source.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		for _, entry := range entries {
			id, _, err := source.verifyEntry(entry)
			if err != nil {
				return err
			}
			var found bool
			if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sparse_journal WHERE id=? AND pending=0)", id).Scan(&found); err != nil {
				return err
			}
			if !found {
				return f.ErrParent
			}
		}
		return nil
	})
	if err != nil {
		return 0, err
	}
	return s.fetchEntries(ctx, source, entries)
}
func (s *SparseReplica) fetchEntries(ctx context.Context, source *SparseReplica, entries []v.SparseEnvelope) (int64, error) {
	if err := s.hello.Accept(source.hello); err != nil {
		return 0, err
	}
	if err := source.authorize(ctx, source.hello); err != nil {
		return 0, err
	}
	if err := s.authorize(ctx, s.hello); err != nil {
		return 0, err
	}
	source.root.attachments.gate.RLock()
	defer source.root.attachments.gate.RUnlock()
	return s.fetchObjects(ctx, entries, func(work context.Context, _ string, _ int, m f.Manifest, offset int64) (io.ReadCloser, error) {
		if err := source.authorize(work, source.hello); err != nil {
			return nil, err
		}
		return source.openSparseRange(m, offset)
	})
}

type SparseObjectSource func(context.Context, string, int, f.Manifest, int64) (io.ReadCloser, error)

type sparseRangeReader struct {
	*io.SectionReader
	file *os.File
}

func (reader *sparseRangeReader) Close() error { return reader.file.Close() }

func (s *SparseReplica) OpenSparseObject(ctx context.Context, peer v.SparseHello, transaction string, index int, offset int64) (io.ReadCloser, error) {
	if err := s.hello.Accept(peer); err != nil {
		return nil, err
	}
	if offset < 0 || !sparseDigest(transaction) {
		return nil, f.ErrInvalid
	}
	s.root.attachments.gate.RLock()
	defer s.root.attachments.gate.RUnlock()
	var manifest f.Manifest
	err := s.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		var body []byte
		if err := tx.QueryRowContext(ctx, "SELECT envelope FROM sparse_journal JOIN sparse_replica ON binding=? WHERE id=? AND pending=0", s.binding, transaction).Scan(&body); err != nil {
			return err
		}
		entry, err := v.DecodeSparse(body)
		if err != nil {
			return err
		}
		m, id, err := s.objectAuthority(ctx, entry, index)
		if err != nil {
			return err
		}
		if id != transaction || offset > m.Bytes {
			return f.ErrInvalid
		}
		manifest = m
		return nil
	})
	if err != nil {
		return nil, err
	}
	return s.openSparseRange(manifest, offset)
}
func (s *SparseReplica) openSparseRange(manifest f.Manifest, offset int64) (io.ReadCloser, error) {
	file, err := s.root.openSparseFile(sparseObjects+"/"+manifest.SHA256, manifest.Bytes)
	if err != nil {
		return nil, err
	}
	return &sparseRangeReader{io.NewSectionReader(file, offset, manifest.Bytes-offset), file}, nil
}

func (s *SparseReplica) FetchSparseObjects(ctx context.Context, pack SparsePack, open SparseObjectSource) (int64, error) {
	if err := s.verifyPack(pack); err != nil {
		return 0, err
	}
	return s.fetchObjects(ctx, pack.Checkpoint.Entries, open)
}

func (s *SparseReplica) fetchObjects(ctx context.Context, entries []v.SparseEnvelope, open SparseObjectSource) (int64, error) {
	if open == nil {
		return 0, f.ErrInvalid
	}
	if err := s.authorize(ctx, s.hello); err != nil {
		return 0, err
	}
	objects, err := s.objects(ctx, entries)
	if err != nil {
		return 0, err
	}

	var transferred atomic.Int64
	for start := 0; start < len(objects); start += 2 {
		batch := objects[start:min(start+2, len(objects))]
		err = s.root.stageObjects(ctx, len(batch), true, func(work context.Context, i int) error {
			obj := batch[i]
			m := obj.manifest
			offset, err := s.Upload(work, obj.entry, obj.index, 0, nil)
			if err != nil {
				return err
			}
			if offset == m.Bytes {
				if m.Bytes > 0 {
					return nil
				}
				if err = s.root.streamObject(work, m, io.Discard); err == nil {
					return nil
				} else if !errors.Is(err, os.ErrNotExist) {
					return err
				}
			}
			id, _, err := s.verifyEntry(obj.entry)
			if err != nil {
				return err
			}
			reader, err := open(work, id, obj.index, m, offset)
			if err != nil {
				return err
			}
			if reader == nil {
				return io.ErrUnexpectedEOF
			}
			n, err := s.Upload(work, obj.entry, obj.index, offset, reader)
			transferred.Add(max(n-offset, 0))
			return errors.Join(err, reader.Close())
		})
		if err != nil {
			return transferred.Load(), err
		}
	}
	return transferred.Load(), nil
}
