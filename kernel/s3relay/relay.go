package s3relay

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type Relay struct {
	client      *Client
	keys        *Keys
	spool       *os.Root
	peer        *storage.PeerSync
	trust       syncpeer.Trust
	local       syncpeer.SignedMember
	confirmed   map[string]bool
	readBatches map[string]bool
	homeReady   bool
	fetchLAN    LANFetch
	onPublish   func(string)
}

func NewRelay(client *Client, keys *Keys, spool *os.Root, peer *storage.PeerSync, trust syncpeer.Trust, local syncpeer.SignedMember) *Relay {
	if client != nil && trust.Current() {
		scoped := *client
		scoped.location.Prefix += "/v1/" + trust.ModeEpoch
		client = &scoped
	}
	return &Relay{client: client, keys: keys, spool: spool, peer: peer, trust: trust, local: local, confirmed: map[string]bool{}, readBatches: map[string]bool{}}
}

func EmptyPrefix(ctx context.Context, client *Client) error {
	return client.ListObjectsV2(ctx, "", func(string) error { return ErrOccupied })
}

func (relay *Relay) read(ctx context.Context, purpose kind, name string, output io.Writer, limit int64) error {
	if relay.fetchLAN != nil && cacheable(purpose) {
		if used, err := relay.cachedRead(ctx, purpose, name, output, limit); used || err != nil {
			return err
		}
	}
	body, err := relay.client.GetObject(ctx, name)
	if err != nil {
		return err
	}
	defer body.Close()
	if relay.fetchLAN != nil && cacheable(purpose) {
		return relay.openAndCache(ctx, purpose, name, body, output, limit)
	}
	return relay.keys.open(ctx, purpose, name, body, output, limit)
}

func (relay *Relay) readJSON(ctx context.Context, purpose kind, name string, output any, limit int64) error {
	var plain bytes.Buffer
	if err := relay.read(ctx, purpose, name, &plain, limit); err != nil {
		return err
	}
	if syncv1.Decode(plain.Bytes(), output) != nil {
		return ErrIntegrity
	}
	return nil
}

func (relay *Relay) putJSON(ctx context.Context, purpose kind, name string, value any, immutable bool) error {
	plain, err := json.Marshal(value)
	if err != nil {
		return err
	}
	return relay.putBytes(ctx, purpose, name, plain, immutable)
}

func (relay *Relay) putBytes(ctx context.Context, purpose kind, name string, plain []byte, immutable bool) error {
	if !relay.trust.Current() {
		return syncpeer.ErrProtocol
	}
	digest := sha256.Sum256(plain)
	source := func() (io.ReadCloser, error) { return io.NopCloser(bytes.NewReader(plain)), nil }
	if immutable {
		return relay.putImmutable(ctx, purpose, name, int64(len(plain)), digest, source)
	}
	var sealed bytes.Buffer
	if err := relay.keys.seal(ctx, purpose, name, bytes.NewReader(plain), &sealed, int64(len(plain)), digest); err != nil {
		return err
	}
	return relay.client.PutObject(ctx, name, &sealed, int64(sealed.Len()), syncpeer.Digest(sealed.Bytes()))
}

func (relay *Relay) match(ctx context.Context, purpose kind, name string, size int64, expected [sha256.Size]byte) error {
	hash := sha256.New()
	if err := relay.read(ctx, purpose, name, hash, size); err != nil {
		return err
	}
	if [sha256.Size]byte(hash.Sum(nil)) != expected {
		return ErrIntegrity
	}
	return nil
}

func (relay *Relay) createSealed(ctx context.Context, purpose kind, name, stored string, size int64, expected [sha256.Size]byte, source func() (io.ReadCloser, error)) error {
	plain, err := source()
	if err != nil {
		return err
	}
	defer plain.Close()
	stage := "write-" + rand.Text()
	file, err := relay.spool.OpenFile(stage, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	defer relay.spool.Remove(stage)
	if err := relay.keys.seal(ctx, purpose, name, plain, file, size, expected); err != nil {
		file.Close()
		return err
	}
	if err := errors.Join(file.Sync(), file.Close()); err != nil {
		return err
	}
	return relay.spool.Rename(stage, stored)
}

func (relay *Relay) putImmutable(ctx context.Context, purpose kind, name string, size int64, expected [sha256.Size]byte, source func() (io.ReadCloser, error)) error {
	if !relay.trust.Current() {
		return syncpeer.ErrProtocol
	}
	if purpose == blobKind && relay.confirmed[name] {
		return nil
	}
	stored := syncpeer.Digest([]byte(name)) + ".enc"
	_, err := relay.client.HeadObject(ctx, name)
	if err == nil {
		if err = relay.match(ctx, purpose, name, size, expected); err != nil {
			return err
		}
	} else if errors.Is(err, ErrMissing) {
		if _, err := relay.spool.Stat(stored); errors.Is(err, os.ErrNotExist) {
			if err := relay.createSealed(ctx, purpose, name, stored, size, expected, source); err != nil {
				return err
			}
		} else if err != nil {
			return err
		}
		file, err := relay.spool.Open(stored)
		if err != nil {
			return err
		}
		defer file.Close()
		info, err := file.Stat()
		if err != nil || !info.Mode().IsRegular() || info.Size() > MaxObjectBytes {
			return ErrIntegrity
		}
		sealedHash, clearHash := sha256.New(), sha256.New()
		if err := relay.keys.open(ctx, purpose, name, io.TeeReader(file, sealedHash), clearHash, size); err != nil ||
			[sha256.Size]byte(clearHash.Sum(nil)) != expected {
			return errors.Join(ErrIntegrity, err)
		}
		if _, err := file.Seek(0, io.SeekStart); err != nil {
			return err
		}
		if err := relay.client.put(ctx, name, file, info.Size(), hex.EncodeToString(sealedHash.Sum(nil)), true); err != nil {
			remote := *relay
			remote.fetchLAN = nil
			if readErr := remote.match(ctx, purpose, name, size, expected); readErr != nil {
				return errors.Join(err, readErr)
			}
		}
		if err := file.Close(); err != nil {
			return err
		}
		if cacheable(purpose) {
			relay.cacheCiphertext(name, stored)
		}
	} else {
		return err
	}
	if err := relay.spool.Remove(stored); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if purpose == blobKind {
		if len(relay.confirmed) >= 32768 {
			clear(relay.confirmed)
		}
		relay.confirmed[name] = true
	}
	return nil
}

func (relay *Relay) fetchBlob(ctx context.Context, ref syncv1.BlobRef, now time.Time) error {
	have, err := relay.peer.HaveBlob(ctx, ref)
	if err != nil || have {
		return err
	}
	reader, writer := io.Pipe()
	defer reader.Close()
	received := make(chan error, 1)
	go func() {
		err := relay.read(ctx, blobKind, relay.keys.blobKey(ref.SHA256), writer, int64(ref.Bytes))
		writer.CloseWithError(err)
		received <- err
	}()
	err = relay.peer.PutBlob(ctx, ref, reader, now)
	reader.CloseWithError(err)
	return errors.Join(err, <-received)
}

func (relay *Relay) uploadBlob(ctx context.Context, ref syncv1.BlobRef, now time.Time) error {
	var digest [sha256.Size]byte
	if !ref.Valid() {
		return ErrIntegrity
	}
	hex.Decode(digest[:], []byte(ref.SHA256))
	return relay.putImmutable(ctx, blobKind, relay.keys.blobKey(ref.SHA256), int64(ref.Bytes), digest, func() (io.ReadCloser, error) {
		return relay.peer.ReadBlob(ctx, ref, now)
	})
}

func (relay *Relay) memberKey(member syncpeer.SignedMember) string {
	encoded, _ := json.Marshal(member)
	return fmt.Sprintf("members/%s/%020d-%s.enc", member.DeviceID, member.Revision, relay.keys.opaqueDigest("member", sha256.Sum256(encoded)))
}

func (relay *Relay) PublishMember(ctx context.Context, member syncpeer.SignedMember) error {
	if !relay.trust.IsAdministrator(relay.local) || relay.trust.VerifyMember(member) != nil {
		return syncpeer.ErrDenied
	}
	return relay.putJSON(ctx, memberKind, relay.memberKey(member), member, true)
}

func (relay *Relay) VerifyMember(ctx context.Context, member syncpeer.SignedMember) error {
	var remote syncpeer.SignedMember
	name := relay.memberKey(member)
	if err := relay.readJSON(ctx, memberKind, name, &remote, 4096); err != nil {
		return err
	}
	if relay.trust.VerifyMember(remote) != nil || relay.memberKey(remote) != name {
		return syncpeer.ErrDenied
	}
	return nil
}

func (relay *Relay) members(ctx context.Context, now time.Time) (map[string]syncpeer.SignedMember, error) {
	var names []string
	if err := relay.client.ListObjectsV2(ctx, "members", func(name string) error {
		parts := strings.Split(name, "/")
		if len(parts) != 3 || !contract.IsID(parts[1]) {
			return ErrIntegrity
		}
		names = append(names, name)
		return nil
	}); err != nil {
		return nil, err
	}
	slices.Sort(names)
	latest := map[string]syncpeer.SignedMember{}
	for _, name := range names {
		device, record, _ := strings.Cut(strings.TrimPrefix(name, "members/"), "/")
		revision, _, err := indexedKey(record)
		if err != nil {
			return nil, err
		}
		previous, found := latest[device]
		if !found {
			previous, err = relay.peer.Member(ctx, device)
			if err != nil && !errors.Is(err, storage.ErrNotFound) {
				return nil, err
			}
		}
		switch {
		case revision < previous.Revision:
			latest[device] = previous
			continue
		case revision == previous.Revision:
			if name != relay.memberKey(previous) {
				return nil, syncpeer.ErrFork
			}
			latest[device] = previous
			continue
		}
		var member syncpeer.SignedMember
		if err := relay.readJSON(ctx, memberKind, name, &member, 4096); err != nil {
			return nil, err
		}
		if member.DeviceID != device || relay.trust.VerifyMember(member) != nil || relay.memberKey(member) != name {
			return nil, syncpeer.ErrDenied
		}
		if err := relay.peer.SetMember(ctx, member, now); err != nil {
			return nil, err
		}
		latest[device] = member
	}
	if latest[relay.local.DeviceID].StreamID != relay.local.StreamID {
		return nil, syncpeer.ErrDenied
	}
	return latest, relay.peer.Authorize(ctx, now)
}

func indexedKey(name string) (syncv1.Sequence, string, error) {
	seq, suffix, found := strings.Cut(name, "-")
	hash, enc := strings.CutSuffix(suffix, ".enc")
	index, err := strconv.ParseInt(seq, 10, 64)
	if !found || !enc || err != nil || index < 1 || len(seq) != 20 || !syncv1.ValidDigest(hash) || fmt.Sprintf("%020d", index) != seq {
		return 0, "", ErrIntegrity
	}
	return syncv1.Sequence(index), hash, nil
}

func headKey(stream string) string { return "writers/" + stream + "/head.enc" }

func (relay *Relay) batchKey(batch syncpeer.SealedBatch) string {
	var digest [sha256.Size]byte
	hex.Decode(digest[:], []byte(batch.Digest))
	return fmt.Sprintf("writers/%s/batches/%020d-%s.enc", batch.StreamID, batch.Seq, relay.keys.opaqueDigest("batch", digest))
}

type headHint struct {
	Sequence syncv1.Sequence `json:"sequence"`
	Key      string          `json:"key"`
}

func (relay *Relay) Sync(ctx context.Context, now time.Time) error {
	if !relay.trust.Current() {
		return syncpeer.ErrProtocol
	}
	if err := relay.peer.Authorize(ctx, now); err != nil {
		return err
	}
	members, err := relay.members(ctx, now)
	if err != nil {
		return err
	}
	pullErr := relay.pull(ctx, members, now)
	if pullErr != nil && !errors.Is(pullErr, syncpeer.ErrWaiting) {
		return pullErr
	}
	if pullErr == nil {
		if err := relay.ensureMobileHome(ctx, now); err != nil {
			return err
		}
	}
	pending, err := relay.peer.Pending(ctx, now)
	if err != nil {
		return err
	}
	for _, wire := range pending {
		batch, err := relay.peer.VerifyBatch(ctx, wire, now)
		if err != nil || batch.StreamID != relay.local.StreamID {
			return errors.Join(syncpeer.ErrDenied, err)
		}
		for _, ref := range batch.Blobs {
			if err := relay.uploadBlob(ctx, ref, now); err != nil {
				return err
			}
		}
		name := relay.batchKey(batch)
		if err := relay.putBytes(ctx, batchKind, name, wire, true); err != nil {
			return err
		}
		if err := relay.putJSON(ctx, headKind, headKey(batch.StreamID), headHint{batch.Seq, name}, false); err != nil {
			return err
		}
		if err := relay.peer.ConfirmPublished(ctx, batch.Seq, batch.Digest, now); err != nil {
			return err
		}
		if relay.onPublish != nil {
			relay.onPublish(batch.Digest)
		}
	}
	return pullErr
}

func (relay *Relay) pull(ctx context.Context, members map[string]syncpeer.SignedMember, now time.Time) error {
	active := map[string]bool{}
	for _, member := range members {
		active[member.StreamID] = !member.Revoked
	}
	type streamObjects struct {
		names  []string
		hint   headHint
		listed bool
	}
	streams := map[string]*streamObjects{}
	if err := relay.client.ListObjectsV2(ctx, "writers", func(name string) error {
		parts := strings.Split(name, "/")
		if len(parts) < 3 || len(parts) > 4 || !contract.IsID(parts[1]) {
			return ErrIntegrity
		}
		stream := streams[parts[1]]
		if stream == nil {
			stream = &streamObjects{}
			streams[parts[1]] = stream
		}
		if name == headKey(parts[1]) {
			stream.listed = true
			return nil
		}
		if len(parts) != 4 || parts[2] != "batches" {
			return ErrIntegrity
		}
		stream.names = append(stream.names, name)
		return nil
	}); err != nil {
		return err
	}
	heads, err := relay.peer.Heads(ctx)
	if err != nil {
		return err
	}
	for _, head := range heads {
		if head.Paused {
			return syncpeer.ErrFork
		}
	}
	var waiting bool
	for _, stream := range slices.Sorted(maps.Keys(streams)) {
		items := streams[stream]
		if allowed, known := active[stream]; known && !allowed {
			continue
		}
		if items.listed {
			if err := relay.readJSON(ctx, headKind, headKey(stream), &items.hint, 4096); err != nil && !errors.Is(err, ErrMissing) {
				return err
			}
		}
		prefix := "writers/" + stream + "/batches/"
		if leaf, ok := strings.CutPrefix(items.hint.Key, prefix); ok {
			seq, _, err := indexedKey(leaf)
			if err == nil && seq == items.hint.Sequence && !slices.Contains(items.names, items.hint.Key) {
				items.names = append(items.names, items.hint.Key)
			}
		}
		slices.Sort(items.names)
		current := heads[stream].Sequence
		for _, name := range items.names {
			seq, _, err := indexedKey(strings.TrimPrefix(name, prefix))
			if err != nil {
				return err
			}
			if seq > current+1 {
				waiting = true
				break
			}
			if seq <= current {
				if relay.readBatches[name] {
					continue
				}
				saved, err := relay.peer.Batch(ctx, stream, seq, now)
				if err != nil {
					return err
				}
				var previous syncpeer.SealedBatch
				if json.Unmarshal(saved, &previous) != nil {
					return ErrIntegrity
				}
				if name == relay.batchKey(previous) {
					relay.rememberBatch(name)
					continue
				}
			}
			var plain bytes.Buffer
			if err := relay.read(ctx, batchKind, name, &plain, syncv1.MaxBatchBytes); err != nil {
				if errors.Is(err, ErrMissing) {
					waiting = true
					break
				}
				return err
			}
			batch, err := relay.peer.VerifyBatch(ctx, plain.Bytes(), now)
			if err != nil {
				return err
			}
			if batch.StreamID != stream || batch.Seq != seq || relay.batchKey(batch) != name {
				return ErrIntegrity
			}
			missingBlob := false
			if seq > current {
				for _, ref := range batch.Blobs {
					if err := relay.fetchBlob(ctx, ref, now); err != nil {
						if errors.Is(err, ErrMissing) {
							missingBlob = true
							break
						}
						return err
					}
				}
			}
			if missingBlob {
				waiting = true
				break
			}
			if err := relay.peer.Receive(ctx, plain.Bytes(), now); err != nil {
				return err
			}
			current = max(current, seq)
			relay.rememberBatch(name)
		}
	}
	if waiting {
		return syncpeer.ErrWaiting
	}
	return nil
}

func (relay *Relay) rememberBatch(key string) {
	if len(relay.readBatches) >= 32768 {
		clear(relay.readBatches)
	}
	relay.readBatches[key] = true
}
