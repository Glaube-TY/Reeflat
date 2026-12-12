package s3relay

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type Invitation struct {
	Trust           syncpeer.Trust        `json:"trust"`
	Administrator   syncpeer.SignedMember `json:"administrator"`
	Member          syncpeer.SignedMember `json:"member"`
	Checkpoint      string                `json:"checkpoint"`
	PasswordWrapped []byte                `json:"passwordWrapped,omitempty"`
	PeerAddress     *syncpeer.LANAddress  `json:"peerAddress,omitempty"`
}

func (invite Invitation) Valid() bool {
	return syncv1.ValidDigest(invite.Checkpoint) && invite.validMembership() &&
		(len(invite.PasswordWrapped) == 0 || len(invite.PasswordWrapped) == 76)
}

func (invite Invitation) validMembership() bool {
	return invite.Trust.IsAdministrator(invite.Administrator) &&
		invite.Trust.VerifyMember(invite.Member) == nil && !invite.Member.Revoked
}

func checkpointObject(id string) string { return "checkpoints/" + id + ".enc" }

func checkpointPage(id string, index int) string {
	return fmt.Sprintf("checkpoints/%s/%05d.enc", id, index)
}

func (relay *Relay) mobileHomeBaseline(ctx context.Context, proposal []byte) ([]byte, error) {
	const name = "checkpoints/mobile-home.enc"
	var winner bytes.Buffer
	err := relay.read(ctx, checkpointKind, name, &winner, 16384)
	if !errors.Is(err, ErrMissing) {
		return winner.Bytes(), err
	}
	var sealed bytes.Buffer
	if err := relay.keys.seal(ctx, checkpointKind, name, bytes.NewReader(proposal), &sealed, int64(len(proposal)), sha256.Sum256(proposal)); err != nil {
		return nil, err
	}
	writeErr := relay.client.put(ctx, name, &sealed, int64(sealed.Len()), syncpeer.Digest(sealed.Bytes()), true)
	if err := relay.read(ctx, checkpointKind, name, &winner, 16384); err != nil {
		return nil, errors.Join(writeErr, err)
	}
	return winner.Bytes(), nil
}

func (relay *Relay) ensureMobileHome(ctx context.Context, now time.Time) error {
	if relay.homeReady || !relay.trust.IsAdministrator(relay.local) {
		return nil
	}
	proposal, err := relay.peer.MobileHomeCheckpoint(ctx, now)
	if err != nil {
		return err
	}
	if proposal != nil {
		baseline, err := relay.mobileHomeBaseline(ctx, proposal)
		if err != nil {
			return err
		}
		if err := relay.peer.InstallMobileHomeCheckpoint(ctx, baseline, now); err != nil {
			return err
		}
	}
	relay.homeReady = true
	return nil
}

func (relay *Relay) WriteCheckpoint(ctx context.Context, now time.Time) (string, error) {
	if !relay.trust.IsAdministrator(relay.local) {
		return "", syncpeer.ErrDenied
	}
	if err := relay.ensureMobileHome(ctx, now); err != nil {
		return "", err
	}
	header, pages, err := relay.peer.Checkpoint(ctx, 128, now)
	if err != nil {
		return "", err
	}
	encoded, err := json.Marshal(header)
	if err != nil {
		return "", err
	}
	id := relay.keys.opaqueDigest("checkpoint", sha256.Sum256(encoded))
	refs, err := storage.CheckpointBlobs(relay.trust, header, pages, relay.local)
	if err != nil {
		return "", err
	}
	for _, ref := range refs {
		if err := relay.uploadBlob(ctx, ref, now); err != nil {
			return "", err
		}
	}
	for index, page := range pages {
		if err := relay.putBytes(ctx, checkpointKind, checkpointPage(id, index), page, true); err != nil {
			return "", err
		}
	}
	return id, relay.putBytes(ctx, checkpointKind, checkpointObject(id), encoded, true)
}

func (relay *Relay) Initialize(ctx context.Context, now time.Time) (string, error) {
	if !relay.trust.IsAdministrator(relay.local) {
		return "", syncpeer.ErrDenied
	}
	own := relay.memberKey(relay.local)
	err := relay.VerifyMember(ctx, relay.local)
	if errors.Is(err, ErrMissing) {
		if err := EmptyPrefix(ctx, relay.client); err != nil {
			return "", err
		}
		if err = relay.PublishMember(ctx, relay.local); err != nil {
			return "", err
		}
	} else if err != nil {
		return "", err
	} else if err := relay.client.ListObjectsV2(ctx, "", func(name string) error {
		if name == own || strings.HasPrefix(name, "checkpoints/") || strings.HasPrefix(name, "blobs/") {
			return nil
		}
		return ErrOccupied
	}); err != nil {
		return "", err
	}
	return relay.WriteCheckpoint(ctx, now)
}

func (relay *Relay) ReadCheckpoint(ctx context.Context, invite Invitation) (syncpeer.Checkpoint, [][]byte, []syncv1.BlobRef, error) {
	var header syncpeer.Checkpoint
	if !invite.Valid() {
		return header, nil, nil, syncpeer.ErrDenied
	}
	if err := relay.VerifyMember(ctx, invite.Administrator); err != nil {
		return header, nil, nil, err
	}
	if err := relay.VerifyMember(ctx, invite.Member); err != nil {
		return header, nil, nil, err
	}
	if err := relay.readJSON(ctx, checkpointKind, checkpointObject(invite.Checkpoint), &header, syncv1.MaxPullBytes); err != nil {
		return header, nil, nil, err
	}
	body, err := json.Marshal(header)
	if err != nil || relay.keys.opaqueDigest("checkpoint", sha256.Sum256(body)) != invite.Checkpoint ||
		len(header.Pages) < 1 || len(header.Pages) > 16384 {
		return header, nil, nil, ErrIntegrity
	}
	if header.Writer != invite.Administrator.DeviceID || header.StreamID != invite.Administrator.StreamID {
		return header, nil, nil, syncpeer.ErrDenied
	}
	if err := header.Verify(invite.Trust.Scope, invite.Administrator.PublicKey); err != nil {
		return header, nil, nil, err
	}
	pages := make([][]byte, len(header.Pages))
	for index := range pages {
		var page bytes.Buffer
		if err := relay.read(ctx, checkpointKind, checkpointPage(invite.Checkpoint, index), &page, syncv1.MaxPullBytes); err != nil {
			return header, nil, nil, err
		}
		pages[index] = page.Bytes()
	}
	refs, err := storage.CheckpointBlobs(relay.trust, header, pages, invite.Administrator)
	return header, pages, refs, err
}

func (relay *Relay) Join(ctx context.Context, invite Invitation, now time.Time) error {
	header, pages, refs, err := relay.ReadCheckpoint(ctx, invite)
	if err != nil {
		return err
	}
	if err := relay.peer.SetMember(ctx, invite.Administrator, now); err != nil {
		return err
	}
	if _, err := relay.members(ctx, now); err != nil {
		return err
	}
	for _, ref := range refs {
		if err := relay.fetchBlob(ctx, ref, now); err != nil {
			return err
		}
	}
	return relay.peer.RestoreCheckpoint(ctx, header, pages, now)
}
