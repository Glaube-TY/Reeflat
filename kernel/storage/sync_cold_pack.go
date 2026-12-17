package storage

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const coldBlockSize = 1 << 20
const coldPackLimit int64 = sparseCapacity + (512 << 20)
const coldSegmentSize = 64 << 20

type coldAuthor struct {
	Writer string
	Key    []byte
}

func (r *Root) coldProof(ctx context.Context, epoch, writer string, authors map[string][]byte) ([]byte, error) {
	if proof := authors[writer]; proof != nil {
		return proof, nil
	}
	record, err := r.readSyncMember(ctx, r.db["core"], epoch, writer)
	if err != nil {
		return nil, err
	}
	key, err := base64.RawURLEncoding.Strict().DecodeString(record.PublicKey)
	if err != nil || len(key) != ed25519.PublicKeySize {
		return nil, ErrForbidden
	}
	proof, err := json.Marshal(coldAuthor{writer, key})
	if err != nil {
		return nil, err
	}
	authors[writer] = proof
	return proof, nil
}

func appendColdHistory(previous, proof, body []byte) ([]byte, error) {
	h := sha256.New()
	h.Write(previous)
	if err := errors.Join(coldFrame(h, proof), coldFrame(h, body)); err != nil {
		return nil, err
	}
	return h.Sum(nil), nil
}

type coldSnapshot struct {
	proof     journalValidation
	watermark syncv1.Watermark
	state     string
	history   string
	authors   map[string][]byte
}

func (r *Root) coldHistory(ctx context.Context, tx *sql.Tx, cut syncv1.ColdCut, authors map[string][]byte) (string, error) {
	rows, err := tx.QueryContext(ctx, "SELECT server_seq,writer_id,body FROM hub_sync_log WHERE server_seq>? AND server_seq<=? AND published=1 ORDER BY server_seq", cut.FloorSeq, cut.LatestSeq)
	if err != nil {
		return "", err
	}
	defer rows.Close()
	var history []byte
	after := cut.FloorSeq
	for rows.Next() {
		var seq syncv1.Sequence
		var writer string
		var body []byte
		if err := rows.Scan(&seq, &writer, &body); err != nil {
			return "", err
		}
		proof, err := r.coldProof(ctx, cut.Epoch, writer, authors)
		if err != nil || seq != after+1 {
			return "", errors.Join(ErrForbidden, err)
		}
		history, err = appendColdHistory(history, proof, body)
		if err != nil {
			return "", err
		}
		after = seq
	}
	if after != cut.LatestSeq {
		return "", ErrConflict
	}
	return hex.EncodeToString(history), rows.Err()
}

func coldState(ctx context.Context, db stateReader, emit func([]byte) error) (string, error) {
	rows, err := db.QueryContext(ctx, `SELECT json_array(domain,type,entity_id,revision,deleted,
		CAST(tombstone_stamp AS TEXT),CAST(fields AS TEXT),CAST(opaque AS TEXT),
		CASE WHEN domain='platform' AND type='managed-file' AND json_type(CAST(fields AS TEXT),'$.body') IS NOT NULL
		THEN json_extract(CAST(fields AS TEXT),'$.body.value')
		ELSE NULLIF(NULLIF(CAST(blobs AS TEXT),'[]'),'null') END,
		NULLIF(NULLIF(CAST(conflicts AS TEXT),'[]'),'null'))
		FROM sync_entity_clock ORDER BY domain,type,entity_id`)
	if err != nil {
		return "", err
	}
	defer rows.Close()
	h := sha256.New()
	for rows.Next() {
		var row []byte
		if err := rows.Scan(&row); err != nil {
			return "", err
		}
		if len(row) > syncv1.MaxPullBytes {
			return "", ErrBodyTooLarge
		}
		h.Write(row)
		if emit != nil {
			if err := emit(row); err != nil {
				return "", err
			}
		}
	}
	return hex.EncodeToString(h.Sum(nil)), rows.Err()
}

func (r *Root) ColdPosition(ctx context.Context, peer syncv1.Peer) (syncv1.ColdCut, error) {
	defer syncv1.Measure(ctx, "cold.position")()
	cut := syncv1.ColdCut{Space: r.spaceID, Hub: r.localDeviceID, Receiver: peer.DeviceID, Generation: peer.Generation}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "hub" || binding.Epoch != peer.Epoch || binding.Paused {
		return cut, ErrForbidden
	}
	member, err := r.SyncMember(ctx, peer.DeviceID)
	if err != nil || member.Generation != peer.Generation || time.Now().UnixMilli() >= peer.Expires {
		return cut, ErrForbidden
	}
	material, err := r.readLocalSyncMaterial(ctx, r.db["core"])
	if err != nil || material == nil {
		return cut, ErrForbidden
	}
	cut.Key = material.public
	cut.Epoch = peer.Epoch
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return cut, err
	}
	defer tx.Rollback()
	verify, err := r.guardStateRead(ctx, tx)
	if err != nil {
		return cut, err
	}
	var latest syncv1.Sequence
	var signed bool
	err = tx.QueryRowContext(ctx, `SELECT visible_seq,floor_seq,latest_seq,EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*') FROM sync_cursor WHERE space_id=? AND epoch=?`, r.spaceID, peer.Epoch).Scan(&cut.LatestSeq, &cut.FloorSeq, &latest, &signed)
	if err != nil {
		return cut, err
	}
	if !signed || cut.FloorSeq > 1 || cut.LatestSeq != latest || latest <= cut.FloorSeq {
		return cut, &syncv1.ProtocolError{Status: 409, Code: "cold_unavailable"}
	}
	proof, err := r.journalValidationState(ctx, tx)
	if err != nil {
		return cut, err
	}
	authors := map[string][]byte{}
	if prior := r.coldSnapshot.Load(); prior != nil && prior.proof == proof && prior.watermark == cut.Watermark {
		matching := true
		for writer, expected := range prior.authors {
			current, err := r.coldProof(ctx, cut.Epoch, writer, authors)
			if err != nil {
				return cut, errors.Join(ErrForbidden, err)
			}
			if !bytes.Equal(current, expected) {
				matching = false
				break
			}
		}
		if matching {
			cut.State, cut.History = prior.state, prior.history
			syncv1.Count(ctx, "cold.positionReused", 1)
			return cut, verify()
		}
	}
	cut.State, err = coldState(ctx, tx, nil)
	if err != nil {
		return cut, err
	}
	cut.History, err = r.coldHistory(ctx, tx, cut, authors)
	if err = errors.Join(err, verify()); err != nil {
		return cut, err
	}
	r.coldSnapshot.Store(&coldSnapshot{proof: proof, watermark: cut.Watermark, state: cut.State, history: cut.History, authors: authors})
	return cut, nil
}

func coldFrame(dst io.Writer, body []byte) error {
	if len(body) > syncv1.MaxPullBytes {
		return ErrBodyTooLarge
	}
	if err := binary.Write(dst, binary.BigEndian, uint32(len(body))); err != nil {
		return err
	}
	_, err := dst.Write(body)
	return err
}

func readColdFrame(src io.Reader, limit int) ([]byte, error) {
	var length uint32
	if err := binary.Read(src, binary.BigEndian, &length); err != nil {
		return nil, err
	}
	if length > uint32(limit) {
		return nil, ErrBodyTooLarge
	}
	body := make([]byte, length)
	_, err := io.ReadFull(src, body)
	return body, err
}

type coldBlocks struct {
	dst     io.Writer
	chain   []byte
	size    int64
	segment int
}

func (blocks *coldBlocks) closeSegment() error {
	if blocks.segment != coldSegmentSize {
		return nil
	}
	if err := coldFrame(blocks.dst, nil); err != nil {
		return err
	}
	blocks.chain = coldChain(blocks.chain, []byte("segment"))
	if _, err := blocks.dst.Write(blocks.chain); err != nil {
		return err
	}
	blocks.segment = 0
	return nil
}
func (blocks *coldBlocks) Write(body []byte) (int, error) {
	total := len(body)
	for len(body) > 0 {
		if err := blocks.closeSegment(); err != nil {
			return 0, err
		}
		n := min(len(body), coldBlockSize, coldSegmentSize-blocks.segment)
		blocks.segment += n
		blocks.size += int64(n)
		if blocks.size > coldPackLimit {
			return 0, ErrBodyTooLarge
		}
		blocks.chain = coldChain(blocks.chain, body[:n])
		if err := coldFrame(blocks.dst, body[:n]); err != nil {
			return 0, err
		}
		if _, err := blocks.dst.Write(blocks.chain); err != nil {
			return 0, err
		}
		body = body[n:]
	}
	return total, nil
}

func coldChain(prior, body []byte) []byte {
	h := sha256.New()
	h.Write(prior)
	h.Write(body)
	return h.Sum(nil)
}

func coldSeal(chain []byte) []byte {
	return append([]byte(syncv1.ColdMedia+"\nseal\n"), chain...)
}

func (r *Root) ExportCold(ctx context.Context, peer syncv1.Peer, cut syncv1.ColdCut, dst io.Writer) error {
	defer syncv1.Measure(ctx, "cold.export")()
	blocks := &coldBlocks{dst: dst, chain: []byte(cut.ID())}
	buffered := bufio.NewWriterSize(blocks, coldBlockSize)
	pack, err := gzip.NewWriterLevel(buffered, gzip.BestSpeed)
	if err != nil {
		return err
	}
	state, err := coldState(ctx, r.db["state"], func(row []byte) error { return coldFrame(pack, row) })
	if err != nil || state != cut.State {
		return errors.Join(ErrConflict, err)
	}
	if err := coldFrame(pack, nil); err != nil {
		return err
	}
	if cut.FloorSeq > 0 {
		var after string
		for {
			page, next, err := r.SyncCheckpoint(ctx, peer.Epoch, cut.FloorSeq, after, 128)
			if err != nil {
				return err
			}
			for _, entity := range page.Entities {
				raw, err := syncv1.Encode(entity)
				if err != nil {
					return err
				}
				if err := coldFrame(pack, raw); err != nil {
					return err
				}
				if err := r.exportColdObjects(ctx, peer, entity.References(), pack); err != nil {
					return err
				}
			}
			if next == "" {
				break
			}
			after = next
		}
	}
	if err := coldFrame(pack, nil); err != nil {
		return err
	}
	authors := map[string][]byte{}
	for after := cut.FloorSeq; after < cut.LatestSeq; {
		page, err := r.SyncPull(ctx, cut.Epoch, after, int(min(64, cut.LatestSeq-after)))
		if err != nil || len(page.Entries) == 0 {
			return errors.Join(ErrConflict, err)
		}
		for _, raw := range page.Entries {
			var entry syncv1.Entry
			if decodeColdOriginal(raw, &entry) != nil || entry.Seq != after+1 || len(entry.Units) != 1 || entry.Units[0].Original == nil {
				return ErrIncompatible
			}
			proof, err := r.coldProof(ctx, cut.Epoch, entry.WriterID, authors)
			if err != nil {
				return err
			}
			if err := coldFrame(pack, proof); err != nil {
				return err
			}
			if err := coldFrame(pack, raw); err != nil {
				return err
			}
			if err := r.exportColdObjects(ctx, peer, syncEntryBlobs(entry), pack); err != nil {
				return err
			}
			after++
		}
	}
	if err := errors.Join(pack.Close(), buffered.Flush()); err != nil {
		return err
	}
	current, err := r.SyncMember(ctx, peer.DeviceID)
	if err != nil || current.Generation != peer.Generation || time.Now().UnixMilli() >= peer.Expires {
		return ErrForbidden
	}
	if err := blocks.closeSegment(); err != nil {
		return err
	}
	signature, err := r.signSyncBytes(ctx, coldSeal(blocks.chain))
	if err != nil {
		return err
	}
	if err := coldFrame(dst, nil); err != nil {
		return err
	}
	_, err = dst.Write(signature)
	return err
}

func (r *Root) exportColdObjects(ctx context.Context, peer syncv1.Peer, refs []syncv1.BlobRef, dst io.Writer) error {
	for _, ref := range refs {
		if !ref.Valid() {
			return ErrIncompatible
		}
		file, size, err := r.SyncGetBlob(ctx, peer, ref.SHA256)
		if err != nil {
			return err
		}
		if size != int64(ref.Bytes) {
			file.Close()
			return ErrIncompatible
		}
		_, copyErr := io.CopyN(dst, file, size)
		if err := errors.Join(copyErr, file.Close()); err != nil {
			return err
		}
	}
	return nil
}

func receiveColdPack(ctx context.Context, src io.Reader, cut syncv1.ColdCut, dst io.Writer) error {
	if len(cut.Key) != ed25519.PublicKeySize || !contract.IsID(cut.Generation) || !contract.IsID(cut.Hub) || !syncv1.ValidDigest(cut.State) || !syncv1.ValidDigest(cut.History) || cut.FloorSeq < 0 || cut.FloorSeq > 1 || cut.LatestSeq <= cut.FloorSeq {
		return ErrIncompatible
	}
	chain := []byte(cut.ID())
	var size int64
	segment := 0
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		body, err := readColdFrame(src, coldBlockSize)
		if err != nil {
			return err
		}
		if len(body) == 0 {
			if segment != coldSegmentSize {
				break
			}
			chain = coldChain(chain, []byte("segment"))
			var marker [32]byte
			if _, err = io.ReadFull(src, marker[:]); err != nil || !bytes.Equal(marker[:], chain) {
				return ErrIncompatible
			}
			segment = 0
			continue
		}
		segment += len(body)
		if segment > coldSegmentSize {
			return ErrBodyTooLarge
		}
		size += int64(len(body))
		syncv1.Count(ctx, "cold.bytes", len(body))
		if size > coldPackLimit {
			return ErrBodyTooLarge
		}
		var check [32]byte
		chain = coldChain(chain, body)
		if _, err := io.ReadFull(src, check[:]); err != nil || !bytes.Equal(chain, check[:]) {
			return ErrIncompatible
		}
		if _, err := dst.Write(body); err != nil {
			return err
		}
	}
	var seal [ed25519.SignatureSize]byte
	if _, err := io.ReadFull(src, seal[:]); err != nil || !ed25519.Verify(cut.Key, coldSeal(chain), seal[:]) {
		return ErrForbidden
	}
	var extra [1]byte
	if n, err := src.Read(extra[:]); n != 0 || err != io.EOF {
		return ErrIncompatible
	}
	return nil
}
