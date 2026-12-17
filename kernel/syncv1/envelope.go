package syncv1

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"net/http"
	"runtime"
	"sync"
)

const MaxPushFrames = 64
const MaxEnvelopeBytes = MaxBatchBytes + 4*16 + 1
const BulkHeader = "Reeflat-Bulk"
const BlobWindowMedia = "application/vnd.reeflat.blobs-v1"
const EnvelopeMedia = "application/vnd.reeflat.push-v1"

type Capabilities struct {
	Version int `json:"envelope"`
	Frames  int `json:"frames"`
	Bytes   int `json:"bytes"`
}

func PushLimits() Capabilities { return Capabilities{1, 16, MaxEnvelopeBytes} }

type WindowReply struct {
	Receipts []Receipt `json:"receipts"`
}

const MaxWindowReplyBytes = 2 << 20

type PushRequest struct {
	Batch Batch
	Hash  string
}

type pushBackend interface {
	SyncPushWindow(context.Context, Peer, []PushRequest) ([]Receipt, error)
}

func EncodeWindow(bodies [][]byte) ([]byte, error) {
	size := 1
	if len(bodies) == 0 || len(bodies) > MaxPushFrames {
		return nil, &ProtocolError{Status: 413, Code: "batch_too_large"}
	}
	for _, body := range bodies {
		if len(body) == 0 || len(body) > MaxBatchBytes || size+len(body)+4 > MaxEnvelopeBytes {
			return nil, &ProtocolError{Status: 413, Code: "batch_too_large"}
		}
		size += 4 + len(body)
	}
	out := make([]byte, 1, size)
	out[0] = byte(len(bodies))
	for _, body := range bodies {
		out = binary.BigEndian.AppendUint32(out, uint32(len(body)))
		out = append(out, body...)
	}
	return out, nil
}

func decodeFrames(raw []byte) ([][]byte, error) {
	invalid := &ProtocolError{Status: 400, Code: "invalid_envelope"}
	if len(raw) < 1 || len(raw) > MaxEnvelopeBytes || raw[0] == 0 || raw[0] > MaxPushFrames {
		return nil, invalid
	}
	frames := make([][]byte, int(raw[0]))
	raw = raw[1:]
	for i := range frames {
		if len(raw) < 4 {
			return nil, invalid
		}
		length := binary.BigEndian.Uint32(raw)
		raw = raw[4:]
		if length == 0 || length > MaxBatchBytes || int(length) > len(raw) {
			return nil, invalid
		}
		frames[i], raw = raw[:length], raw[length:]
	}
	if len(raw) != 0 {
		return nil, invalid
	}
	return frames, nil
}

func decodeWindow(raw []byte, epoch string) ([]PushRequest, error) {
	frames, err := decodeFrames(raw)
	if err != nil {
		return nil, err
	}
	invalid := &ProtocolError{Status: 400, Code: "invalid_envelope"}
	requests := make([]PushRequest, len(frames))
	failures := make([]error, len(frames))
	var workers sync.WaitGroup
	count := min(BlobWorkers(), len(frames))
	for worker := range count {
		workers.Go(func() {
			for i := worker; i < len(frames); i += count {
				frame := frames[i]
				batch := &requests[i].Batch
				if Decode(frame, batch) != nil || len(batch.Units) != 1 || batch.Validate() != nil {
					failures[i] = invalid
					return
				}
				if batch.Epoch != epoch {
					failures[i] = &ProtocolError{Status: 409, Code: "epoch_mismatch"}
					return
				}
				hash := sha256.Sum256(frame)
				requests[i].Hash = hex.EncodeToString(hash[:])
			}
		})
	}
	workers.Wait()
	for _, err := range failures {
		if err != nil {
			return nil, err
		}
	}
	return requests, nil
}

type blobWindowBackend interface {
	SyncPutBlobs(context.Context, Peer, []BlobRef, [][]byte) error
}

func (s *Server) serveBlobWindow(w http.ResponseWriter, r *http.Request, peer Peer) error {
	backend, ok := s.Backend.(blobWindowBackend)
	if !ok || r.Header.Get("Content-Type") != BlobWindowMedia {
		return &ProtocolError{Status: 415, Code: "invalid_envelope"}
	}
	raw, err := readBody(w, r, MaxEnvelopeBytes)
	if err != nil {
		return err
	}
	frames, err := decodeFrames(raw)
	if err != nil {
		return err
	}
	refs := make([]BlobRef, len(frames))
	seen := make(map[string]bool, len(frames))
	for i, frame := range frames {
		if len(frame) < 64 {
			return &ProtocolError{Status: 400, Code: "invalid_blob_digest"}
		}
		hash := string(frame[:64])
		frames[i] = frame[64:]
		sum := sha256.Sum256(frames[i])
		if seen[hash] || hex.EncodeToString(sum[:]) != hash {
			return &ProtocolError{Status: 400, Code: "invalid_blob_digest"}
		}
		seen[hash] = true
		refs[i] = BlobRef{SHA256: hash, Bytes: Sequence(len(frames[i]))}
	}
	if err := backend.SyncPutBlobs(r.Context(), peer, refs, frames); err != nil {
		return err
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

func (s *Server) serveWindow(w http.ResponseWriter, r *http.Request, peer Peer) error {
	backend, ok := s.Backend.(pushBackend)
	if !ok {
		http.NotFound(w, r)
		return nil
	}
	if r.Method == http.MethodGet {
		if _, ok := s.Backend.(blobWindowBackend); ok {
			w.Header().Set(BulkHeader, "v1-64")
		}
		writeJSON(w, http.StatusOK, PushLimits())
		return nil
	}
	if r.Header.Get("Content-Type") != EnvelopeMedia {
		return &ProtocolError{Status: 415, Code: "invalid_envelope"}
	}
	raw, err := readBody(w, r, MaxEnvelopeBytes)
	if err != nil {
		return err
	}
	requests, err := decodeWindow(raw, peer.Epoch)
	if err != nil {
		return err
	}
	receipts, err := backend.SyncPushWindow(r.Context(), peer, requests)
	if err != nil {
		return err
	}
	if len(receipts) == 0 || len(receipts) > len(requests) {
		return &ProtocolError{Status: 503, Code: "invalid_prefix"}
	}
	encoded, err := Encode(WindowReply{Receipts: receipts})
	if err != nil || len(encoded) > MaxWindowReplyBytes {
		return &ProtocolError{Status: 503, Code: "invalid_prefix"}
	}
	w.Header().Set("Content-Type", "application/json")
	_, err = w.Write(encoded)
	return err
}

func StopsWindow(receipt Receipt) bool {
	if len(receipt.Results) != 1 {
		return true
	}
	switch receipt.Results[0].State {
	case "accepted", "merged", "unchanged":
		return false
	default:
		return true
	}
}

func BlobWorkers() int {
	if runtime.GOOS == "android" {
		return 2
	}
	return 4
}
