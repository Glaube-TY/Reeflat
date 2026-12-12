package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type mobileHomeBaseline struct {
	Key       string          `json:"key"`
	FileID    string          `json:"fileId"`
	RequestID string          `json:"requestId"`
	Value     json.RawMessage `json:"value"`
}

func (r *Root) mobileHomeFile(ctx context.Context) (string, error) {
	var id string
	err := r.db["state"].QueryRowContext(ctx, "SELECT file_id FROM managed_files WHERE module_key='platform' AND logical_path=? COLLATE NOCASE", mobileHomePath).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return id, err
}

func (r *Root) prepareMobileHome(ctx context.Context, administrator bool) (*mobileHomeBaseline, string, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.recoveryOffline || r.syncSwitch.Load() != nil || r.SpaceJoinPending() || contract.IsReadOnly(ctx) {
		return nil, "", nil
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, "", err
	}
	epoch := ""
	if !administrator {
		binding, err := r.readSyncBinding(ctx)
		if err != nil {
			return nil, "", err
		}
		if binding != nil {
			if binding.Role != "hub" {
				return nil, "", nil
			}
			decision, err := readSyncDecision(ctx, r.db["state"], binding.Epoch)
			if err != nil || decision.Stage != "active" {
				return nil, "", err
			}
			epoch = binding.Epoch
		} else if peer, err := readPeerBinding(ctx, r.db["state"], r.spaceID); err != nil || peer != nil {
			return nil, "", err
		}
	}
	var request string
	err := r.db["runtime"].QueryRowContext(ctx, "SELECT request_id FROM plugin_file_write_intents WHERE installation_id=? AND module_key='platform' AND logical_path=? AND expected_revision=0", r.coreID, mobileHomePath).Scan(&request)
	if err == nil {
		pending, err := r.sharedSettingFiles().protectedInput(ctx, request)
		if err != nil {
			return nil, "", err
		}
		var document sharedSettingDocument
		if contract.Decode(pending.body, &document) != nil || document.PriorState != r.sharedSettingState(mobileHomePath, "") {
			return nil, "", ErrIncompatible
		}
		return &mobileHomeBaseline{mobileHomeKey, pending.control.FileID, request, document.Value}, epoch, nil
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return nil, "", err
	}
	if id, err := r.mobileHomeFile(ctx); err != nil || id != "" {
		return nil, "", err
	}
	if !administrator && epoch == "" {
		if err := r.checkEmptyForSpaceJoinLocked(ctx); !errors.Is(err, ErrSpaceNotEmpty) {
			return nil, "", err
		}
	}
	fileID, err := contract.NewID()
	if err != nil {
		return nil, "", err
	}
	request, err = contract.NewID()
	if err != nil {
		return nil, "", err
	}
	value, err := newMobileHome()
	return &mobileHomeBaseline{mobileHomeKey, fileID, request, value}, epoch, err
}

func (r *Root) installMobileHome(ctx context.Context, baseline mobileHomeBaseline) error {
	if baseline.Key != mobileHomeKey || !contract.IsID(baseline.FileID) || !contract.IsID(baseline.RequestID) || validateMobileHome(baseline.Value) != nil {
		return ErrIncompatible
	}
	change := SharedSettingChange{Key: mobileHomeKey, RequestID: baseline.RequestID, State: r.sharedSettingState(mobileHomePath, ""), Value: baseline.Value}
	_, err := r.changeSharedSetting(ctx, change, baseline.FileID)
	return err
}

func (r *Root) ensureMobileHome(ctx context.Context) error {
	baseline, epoch, err := r.prepareMobileHome(ctx, false)
	if err != nil || baseline == nil {
		return err
	}
	if err := r.installMobileHome(ctx, *baseline); err != nil {
		if !errors.Is(err, ErrConflict) {
			return err
		}
		if id, readErr := r.mobileHomeFile(ctx); readErr != nil || id == "" {
			return errors.Join(err, readErr)
		}
	}
	if epoch != "" {
		return r.PublishSyncPending(ctx, epoch)
	}
	return nil
}

type mobileHomeCheckpoint struct {
	Header syncpeer.Checkpoint `json:"header"`
	Pages  [][]byte            `json:"pages"`
}

func (peer *PeerSync) MobileHomeCheckpoint(ctx context.Context, now time.Time) ([]byte, error) {
	if !peer.binding.Trust.IsAdministrator(peer.binding.Local) {
		return nil, syncpeer.ErrDenied
	}
	if err := peer.Authorize(ctx, now); err != nil {
		return nil, err
	}
	baseline, _, err := peer.root.prepareMobileHome(ctx, true)
	if err != nil || baseline == nil {
		return nil, err
	}
	record, err := json.Marshal(baseline)
	if err != nil {
		return nil, err
	}
	local := peer.binding.Local
	header := syncpeer.Checkpoint{Scope: peer.binding.Trust.Scope, Writer: local.DeviceID, StreamID: local.StreamID}
	header, pages, err := syncpeer.SealCheckpoint(header, []json.RawMessage{record}, 1, func(body []byte) ([]byte, error) {
		return peer.root.signSyncBytes(ctx, body)
	})
	if err != nil {
		return nil, err
	}
	return json.Marshal(mobileHomeCheckpoint{header, pages})
}

func (peer *PeerSync) InstallMobileHomeCheckpoint(ctx context.Context, source []byte, now time.Time) error {
	peer.root.peerWork.Lock()
	defer peer.root.peerWork.Unlock()
	if err := peer.Authorize(ctx, now); err != nil {
		return err
	}
	local := peer.binding.Local
	var checkpoint mobileHomeCheckpoint
	if !peer.binding.Trust.IsAdministrator(local) || len(source) > 16384 || contract.Decode(source, &checkpoint) != nil ||
		checkpoint.Header.Writer != local.DeviceID || checkpoint.Header.StreamID != local.StreamID || len(checkpoint.Header.Heads) != 0 {
		return syncpeer.ErrDenied
	}
	records, err := syncpeer.VerifyCheckpoint(checkpoint.Header, checkpoint.Pages, peer.binding.Trust.Scope, local.PublicKey)
	if err != nil {
		return err
	}
	var baseline mobileHomeBaseline
	if len(records) != 1 || contract.Decode(records[0], &baseline) != nil {
		return syncpeer.ErrInvalid
	}
	if id, err := peer.root.mobileHomeFile(ctx); err != nil || id != "" && id != baseline.FileID {
		return errors.Join(ErrConflict, err)
	}
	return peer.root.installMobileHome(ctx, baseline)
}
