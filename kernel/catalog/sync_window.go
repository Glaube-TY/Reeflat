package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (link *syncLink) negotiate(ctx context.Context) error {
	work, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	reply, err := link.request(work, http.MethodGet, "/capabilities", nil, 0, "")
	if err != nil {
		return err
	}
	defer reply.Body.Close()
	link.window, link.bulk = false, false
	if reply.StatusCode == http.StatusNotFound {
		return nil
	}
	if reply.StatusCode != http.StatusOK {
		return responseFailure(reply)
	}
	raw, err := io.ReadAll(io.LimitReader(reply.Body, 1025))
	if err != nil {
		return err
	}
	var limits syncv1.Capabilities
	if len(raw) > 1024 || syncv1.Decode(raw, &limits) != nil || limits != syncv1.PushLimits() {
		return storage.ErrIncompatible
	}
	link.window = true
	link.bulk = reply.Header.Get(syncv1.BulkHeader) == "v1-64"
	return nil
}

func (link *syncLink) pushWindow(ctx context.Context, window []storage.SyncOutgoing) ([]syncv1.Receipt, error) {
	if len(window) == 1 {
		var receipt syncv1.Receipt
		status, err := link.exchange(ctx, http.MethodPost, "/push", window[0].Body, &receipt, true)
		if err != nil {
			return nil, err
		}
		if status != http.StatusOK {
			return nil, storage.ErrIncompatible
		}
		return []syncv1.Receipt{receipt}, nil
	}
	bodies := make([][]byte, len(window))
	for i := range window {
		bodies[i] = window[i].Body
	}
	raw, err := syncv1.EncodeWindow(bodies)
	if err != nil {
		return nil, err
	}
	work, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	reply, err := link.request(work, http.MethodPost, "/push-window", bytes.NewReader(raw), int64(len(raw)), syncv1.EnvelopeMedia)
	if err != nil {
		return nil, err
	}
	defer reply.Body.Close()
	if reply.StatusCode != http.StatusOK {
		return nil, responseFailure(reply)
	}
	encoded, err := io.ReadAll(io.LimitReader(reply.Body, syncv1.MaxWindowReplyBytes+1))
	if err != nil {
		return nil, err
	}
	var result syncv1.WindowReply
	if len(encoded) > syncv1.MaxWindowReplyBytes || syncv1.Decode(encoded, &result) != nil || len(result.Receipts) == 0 || len(result.Receipts) > len(window) {
		return nil, storage.ErrIncompatible
	}
	for i, receipt := range result.Receipts {
		if receipt.ServerSeq == nil || *receipt.ServerSeq < 1 || receipt.RequestID != window[i].RequestID || len(receipt.Results) != 1 {
			return nil, storage.ErrIncompatible
		}
	}
	return result.Receipts, nil
}

var transferringBlobs = make(chan struct{}, syncv1.BlobWorkers())

func transferBlobs(ctx context.Context, refs []syncv1.BlobRef, run func(context.Context, syncv1.BlobRef) error) error {
	if len(refs) == 0 {
		return ctx.Err()
	}
	work, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	workers := make([]context.Context, min(len(refs), cap(transferringBlobs)))
	var group sync.WaitGroup
	var cursor, active atomic.Int64
	defer syncv1.Measure(ctx, "blob.window")()
	for i := range workers {
		worker := syncv1.TransferWorker(work)
		workers[i] = worker
		group.Go(func() {
			select {
			case <-worker.Done():
				return
			case transferringBlobs <- struct{}{}:
				defer func() { <-transferringBlobs }()
			}
			for worker.Err() == nil {
				index := int(cursor.Add(1)) - 1
				if index >= len(refs) {
					return
				}
				if active.Add(1) == 2 {
					syncv1.Count(worker, "blob.parallel", 1)
				}
				err := run(worker, refs[index])
				active.Add(-1)
				if err != nil {
					cancel(err)
					return
				}
			}
		})
	}
	group.Wait()
	syncv1.JoinTransfers(ctx, workers)
	return context.Cause(work)
}

func uniqueBlobs(refs []syncv1.BlobRef) ([]syncv1.BlobRef, error) {
	seen := map[string]syncv1.Sequence{}
	distinct := refs[:0]
	for _, ref := range refs {
		if !ref.Valid() {
			return nil, storage.ErrIncompatible
		}
		if size, ok := seen[ref.SHA256]; ok {
			if ref.Bytes != size {
				return nil, storage.ErrIncompatible
			}
			continue
		}
		seen[ref.SHA256] = ref.Bytes
		distinct = append(distinct, ref)
	}
	return distinct, nil
}

func (h *Host) uploadMissing(ctx context.Context, link *syncLink, peer syncv1.Peer, refs []syncv1.BlobRef) error {
	var singles []syncv1.BlobRef
	for link.bulk && len(refs) > 1 {
		n, size := 0, int64(1)
		for _, ref := range refs {
			size += 68 + int64(ref.Bytes)
			if n == syncv1.MaxPushFrames || size > syncv1.MaxEnvelopeBytes {
				break
			}
			n++
		}
		if n < 2 {
			singles = append(singles, refs[0])
			refs = refs[1:]
			continue
		}
		frames := make([][]byte, n)
		for i, ref := range refs[:n] {
			stream, length, err := h.root.SyncGetBlob(ctx, peer, ref.SHA256)
			if err != nil {
				return err
			}
			if length != int64(ref.Bytes) {
				stream.Close()
				return storage.ErrExternal
			}
			frame := make([]byte, 64+length)
			copy(frame, ref.SHA256)
			_, err = io.ReadFull(stream, frame[64:])
			if err = errors.Join(err, stream.Close()); err != nil {
				return err
			}
			frames[i] = frame
		}
		raw, err := syncv1.EncodeWindow(frames)
		if err != nil {
			return err
		}
		call, cancel := context.WithTimeout(ctx, 45*time.Second)
		reply, err := link.request(call, http.MethodPost, "/blob-window", bytes.NewReader(raw), int64(len(raw)), syncv1.BlobWindowMedia)
		if err != nil {
			cancel()
			return err
		}
		if reply.StatusCode != http.StatusNoContent {
			err = responseFailure(reply)
		}
		reply.Body.Close()
		cancel()
		if err != nil {
			return err
		}
		refs = refs[n:]
	}
	return transferBlobs(ctx, append(singles, refs...), func(work context.Context, ref syncv1.BlobRef) error { return h.uploadSyncBlob(work, link, peer, ref) })
}

func (h *Host) sendWindow(ctx context.Context, link *syncLink, limit int) (int, error) {
	if !link.window {
		limit = 1
	} else if !link.bulk {
		limit = min(limit, syncv1.PushLimits().Frames)
	}
	window, err := h.root.ClaimSyncWindow(ctx, link.binding.Epoch, limit)
	if err != nil || len(window) == 0 {
		return 0, err
	}
	peer := syncv1.Peer{DeviceID: h.root.DeviceID(), Epoch: link.binding.Epoch}
	var refs []syncv1.BlobRef
	for _, item := range window {
		for _, unit := range item.Batch.Units {
			if choice := unit.FileResolution; choice != nil && choice.Blob != nil {
				refs = append(refs, *choice.Blob)
			}
			for _, change := range unit.Changes {
				refs = append(refs, change.Blobs...)
			}
		}
	}
	refs, err = uniqueBlobs(refs)
	if err != nil {
		return 0, err
	}
	for page := range slices.Chunk(refs, syncv1.MaxChanges) {
		body, err := json.Marshal(syncv1.BlobList{Epoch: peer.Epoch, Blobs: page})
		if err != nil {
			return 0, err
		}
		var reply struct{ Missing []syncv1.BlobRef }
		status, err := link.exchange(ctx, http.MethodPost, "/blobs/missing", body, &reply, true)
		if err != nil || status != http.StatusOK {
			return 0, errors.Join(storage.ErrIncompatible, err)
		}
		if len(reply.Missing) > len(page) {
			return 0, storage.ErrIncompatible
		}
		missing, err := uniqueBlobs(reply.Missing)
		if err != nil {
			return 0, err
		}
		for _, ref := range missing {
			if !slices.Contains(page, ref) {
				return 0, storage.ErrIncompatible
			}
		}
		if err := h.uploadMissing(ctx, link, peer, missing); err != nil {
			return 0, err
		}
	}
	receipts, err := link.pushWindow(ctx, window)
	if err != nil {
		return 0, err
	}
	if err = h.root.ConfirmSyncWindow(ctx, window, receipts); err != nil {
		return 0, err
	}
	syncv1.Count(ctx, "window.confirmed", len(receipts))
	return len(receipts), nil
}
