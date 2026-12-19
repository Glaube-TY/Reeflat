package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/lanpeer"
	"github.com/Glaube-TY/Reeflat/kernel/s3relay"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type relaySettings struct {
	Location       s3relay.Location               `json:"location"`
	Secrets        []byte                         `json:"credentials"`
	Master         []byte                         `json:"master,omitempty"`
	Admission      s3relay.Invitation             `json:"admission,omitzero"`
	Phase          string                         `json:"phase,omitempty"`
	Paused         bool                           `json:"paused"`
	LastChecked    time.Time                      `json:"lastChecked,omitzero"`
	VerifiedAt     time.Time                      `json:"verifiedAt,omitzero"`
	Mode           string                         `json:"mode,omitempty"`
	NoAcceleration bool                           `json:"noAcceleration,omitempty"`
	PeerAddresses  map[string]syncpeer.LANAddress `json:"peerAddresses,omitempty"`
}

type relayStatus struct {
	Location      *s3relay.Location `json:"location,omitempty"`
	State         string            `json:"state"`
	Phase         string            `json:"phase,omitempty"`
	Paused        bool              `json:"paused"`
	Administrator bool              `json:"administrator"`
	LastChecked   time.Time         `json:"lastChecked,omitzero"`
	Code          string            `json:"code,omitempty"`
	Mode          string            `json:"mode"`
	Acceleration  bool              `json:"acceleration"`
	SwitchTarget  string            `json:"switchTarget,omitempty"`
	SwitchStage   string            `json:"switchStage,omitempty"`
}

type relayStateSnapshot struct {
	generation uint64
	loadErr    error
	legacy     bool
}

type relayRuntime struct {
	mu             sync.Mutex
	transfer       sync.Mutex
	cancel         context.CancelFunc
	transferGen    uint64
	changing       bool
	snapshot       atomic.Pointer[relayStateSnapshot]
	paused         atomic.Bool
	status         atomic.Pointer[relayStatus]
	settings       relaySettings
	loadErr        error
	done           chan struct{}
	current        *s3relay.Relay
	peer           *storage.PeerSync
	close          func()
	lastAttempt    time.Time
	wake           chan struct{}
	refresh        chan *s3relay.Relay
	lastRefresh    time.Time
	lan            *peerLAN
	noAcceleration atomic.Bool
	switchDraft    atomic.Pointer[modeSwitchDraft]
}

func (h *Host) startRelay(ctx context.Context) {
	state := h.relay
	err := h.loadRelaySettings(ctx)
	h.relayStatus(err)
	state.done = make(chan struct{})
	state.wake = make(chan struct{}, 1)
	state.refresh = make(chan *s3relay.Relay, 1)
	go h.relayLoop()
}

func (h *Host) loadRelaySettings(ctx context.Context) error {
	state := h.relay
	raw, err := h.root.RelayLocal(ctx, nil)
	settings := relaySettings{}
	if err == nil && len(raw) != 0 {
		if contract.Decode(raw, &settings) != nil || settings.Mode != "" && settings.Mode != "s3" ||
			(settings.Phase != "" && settings.Phase != "initialize" && settings.Phase != "join" && settings.Phase != "ready") {
			err = storage.ErrIncompatible
			settings = relaySettings{}
		}
	}
	state.publishSettings(settings, err)
	state.paused.Store(settings.Paused)
	return err
}

func (state *relayRuntime) publishSettings(settings relaySettings, err error) {
	state.transfer.Lock()
	defer state.transfer.Unlock()
	next := &relayStateSnapshot{generation: 1, loadErr: err, legacy: settings.Phase != "" && !settings.Admission.Trust.Current()}
	if previous := state.snapshot.Load(); previous != nil {
		next.generation = previous.generation + 1
	}
	state.loadErr, state.settings = err, settings
	state.noAcceleration.Store(settings.NoAcceleration)
	state.switchDraft.Store(nil)
	state.snapshot.Store(next)
}

func (h *Host) relayLoop() {
	defer close(h.relay.done)
	ticker := time.NewTicker(20 * time.Second)
	defer ticker.Stop()
	var refresh *s3relay.Relay
	for {
		_, done := h.root.UpdateGate.Enter(h.lanLife, false)
		if done != nil {
			h.relay.mu.Lock()
			if refresh != nil {
				if refresh == h.relay.current && h.refreshBlocked() == "" && h.relayRefreshBlock(h.lanLife) == "" {
					h.relayStatus(h.relayTransfer(h.lanLife, func(ctx context.Context) error {
						return refresh.Sync(ctx, time.Now().UTC())
					}))
				}
				refresh = nil
			} else if _, stage := h.root.ActiveSyncSwitch(); stage != "" {
				h.relayStatus(h.finishModeSwitch(h.lanLife))
			} else if !h.relay.paused.Load() && h.relay.loadErr == nil && h.relay.settings.Phase != "" {
				h.relayStatus(h.relayTransfer(h.lanLife, func(ctx context.Context) error { return h.relayCheck(ctx, false) }))
			}
			h.relay.mu.Unlock()
			done()
		}
		select {
		case <-h.lanLife.Done():
			return
		case <-ticker.C:
		case <-h.relay.wake:
		case refresh = <-h.relay.refresh:
		}
	}
}

func (h *Host) stopRelay() {
	if h.relay == nil {
		return
	}
	h.relay.stopTransfer()
	if h.relay.done != nil {
		<-h.relay.done
	}
	h.relay.mu.Lock()
	defer h.relay.mu.Unlock()
	h.relay.release()
}

func (state *relayRuntime) stopTransfer() {
	state.transfer.Lock()
	defer state.transfer.Unlock()
	state.cancelTransferLocked()
}

func (state *relayRuntime) cancelTransferLocked() {
	if state.cancel != nil {
		state.cancel()
		state.cancel = nil
	}
}

func (state *relayRuntime) release() {
	state.stopLAN()
	if state.close != nil {
		state.close()
	}
	state.current, state.peer, state.close = nil, nil, nil
}

func (state *relayRuntime) stopLAN() {
	if state.lan != nil {
		state.lan.stop()
		state.lan = nil
	}
}

func (h *Host) relayTransfer(ctx context.Context, work func(context.Context) error) error {
	runtime := h.relay
	access, err := h.syncAccountFor(ctx)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithCancel(ctx)
	stop := context.AfterFunc(access.life, cancel)
	runtime.transfer.Lock()
	if runtime.paused.Load() || runtime.changing {
		changing := runtime.changing
		runtime.transfer.Unlock()
		stop()
		cancel()
		if changing {
			return storage.ErrConflict
		}
		return nil
	}
	runtime.transferGen = runtime.snapshot.Load().generation
	runtime.cancel = cancel
	runtime.transfer.Unlock()
	defer func() {
		runtime.transfer.Lock()
		runtime.cancel = nil
		runtime.transfer.Unlock()
		stop()
		cancel()
	}()
	return work(ctx)
}

func relayCode(err error) string {
	for _, candidate := range []error{account.ErrEntitlementKeyRetired, account.ErrEntitlementKeyUnknown, syncpeer.ErrProtocol, s3relay.ErrConfig, s3relay.ErrRemote, s3relay.ErrUnlock, s3relay.ErrIntegrity, s3relay.ErrOccupied,
		storage.ErrPeerRootNotEmpty, storage.ErrSyncSwitchPending, storage.ErrSyncSwitchUnsettled, syncpeer.ErrEntitlement, syncpeer.ErrDenied, syncpeer.ErrFork, syncpeer.ErrWaiting, lanpeer.ErrUnreachable, errServicePortUnavailable} {
		if errors.Is(err, candidate) {
			return candidate.Error()
		}
	}
	if errors.Is(err, s3relay.ErrMissing) {
		return s3relay.ErrIntegrity.Error()
	}
	return broker.ErrorCode(err)
}

func (h *Host) relayStatus(err error) relayStatus {
	runtime := h.relay
	settings := runtime.settings
	status := relayStatus{State: "saved_local", Phase: settings.Phase, Paused: settings.Paused, LastChecked: settings.LastChecked, Acceleration: !settings.NoAcceleration}
	if settings.Location.Endpoint != "" {
		status.Location = &settings.Location
	}
	if settings.Phase != "" {
		status.Mode = "s3"
		status.Administrator = settings.Admission.Trust.IsAdministrator(settings.Admission.Member)
		if !settings.Admission.Trust.Current() {
			err = syncpeer.ErrProtocol
		}
		status.State = "waiting"
		if settings.Paused {
			status.State = "saved_local"
		} else if err == nil && settings.Phase == "ready" && !settings.LastChecked.IsZero() {
			status.State = "relayed"
			if runtime.peer != nil {
				status.State, err = runtime.peer.RelayState(h.lanLife)
			}
		}
	}
	if err != nil && !status.Paused {
		status.Code = relayCode(err)
		switch status.Code {
		case "peer_waiting_dependency", "relay_object_store_unavailable", "peer_unreachable":
			status.State = "waiting"
		default:
			status.State = "needs_attention"
		}
	}
	runtime.status.Store(&status)
	return status
}

func (h *Host) storeRelay(ctx context.Context, settings relaySettings) error {
	raw, err := json.Marshal(settings)
	if err != nil {
		return err
	}
	if _, err := h.root.RelayLocal(ctx, raw); err != nil {
		return err
	}
	h.relay.publishSettings(settings, nil)
	return nil
}

func (h *Host) relayScope(purpose string) string {
	return "s3-relay:" + purpose + ":" + h.root.SpaceID() + ":" + h.root.DeviceID()
}

func (h *Host) relayClient(ctx context.Context, settings relaySettings, gate func(context.Context) error) (*s3relay.Client, error) {
	if h.secrets == nil || len(settings.Secrets) == 0 {
		return nil, s3relay.ErrConfig
	}
	plain, err := h.secrets.Unprotect(ctx, settings.Secrets, h.relayScope("credentials"))
	defer clear(plain)
	var keys s3relay.Credentials
	if err != nil || contract.Decode(plain, &keys) != nil {
		return nil, s3relay.ErrUnlock
	}
	return s3relay.NewClient(settings.Location, keys, gate)
}

func (h *Host) relayProof(ctx context.Context, device account.Device, accountID string, bind bool, now time.Time) (*account.Proof, error) {
	if h.relay.paused.Load() {
		return nil, storage.ErrForbidden
	}
	return h.relayDeviceProof(ctx, device, accountID, bind, now)
}

func (h *Host) relayDeviceProof(ctx context.Context, device account.Device, accountID string, bind bool, now time.Time) (*account.Proof, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	h.accountMu.Lock()
	defer h.accountMu.Unlock()
	access, err := h.syncAccountFor(ctx)
	if err != nil {
		return nil, err
	}
	if accountID != "" && access.id != accountID {
		return nil, account.ErrAuthentication
	}
	stored, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil {
		return nil, err
	}
	if stored.Session == nil || stored.Session.AccountID() != access.id {
		return nil, account.ErrAuthentication
	}
	authorize := h.account.AuthorizeBoundDevice
	if bind {
		authorize = h.account.AuthorizeDevice
	}
	proof, current, err := authorize(ctx, stored.Session, device, now)
	if current != nil {
		if _, saveErr := h.root.StoreAccountSession(ctx, h.secrets, h.account.Origin(), stored.Revision, current); saveErr != nil {
			return nil, saveErr
		}
		h.accountSyncChanged(current)
	}
	return proof, err
}

func (h *Host) relayMaster(ctx context.Context, settings relaySettings) ([]byte, error) {
	if h.secrets == nil || len(settings.Master) == 0 {
		return nil, s3relay.ErrUnlock
	}
	master, err := h.secrets.Unprotect(ctx, settings.Master, h.relayScope("master"))
	if err != nil || len(master) != s3relay.KeyBytes {
		clear(master)
		return nil, s3relay.ErrUnlock
	}
	return master, nil
}

func (h *Host) connectRelay(ctx context.Context, settings relaySettings, proof *account.Proof, now time.Time) error {
	invite := settings.Admission
	if !invite.Trust.Current() {
		return syncpeer.ErrProtocol
	}
	master, err := h.relayMaster(ctx, settings)
	if err != nil {
		return err
	}
	defer clear(master)
	keys, err := s3relay.NewKeys(master, invite.Trust.SpaceID, invite.Trust.ModeEpoch)
	if err != nil {
		return err
	}
	peer, err := h.OpenPeerSync(ctx, invite.Trust, invite.Member, proof, now)
	if err != nil {
		return err
	}
	client, err := h.relayClient(ctx, settings, func(ctx context.Context) error {
		if h.relay.paused.Load() {
			return storage.ErrForbidden
		}
		access, err := h.syncAccountFor(ctx)
		if err != nil {
			return err
		}
		if access.id != invite.Trust.AccountID {
			return syncpeer.ErrDenied
		}
		return peer.Authorize(ctx, time.Now())
	})
	if err != nil {
		return err
	}
	spool, err := h.root.OpenRelaySpool(invite.Trust.ModeEpoch)
	if err != nil {
		client.Close()
		return err
	}
	h.relay.close = func() { client.Close(); _ = spool.Close() }
	h.relay.peer = peer
	h.relay.current = s3relay.NewRelay(client, keys, spool, peer, invite.Trust, invite.Member)
	return nil
}

func (h *Host) relayCheck(ctx context.Context, renew bool) error {
	manager := h.relay
	settings := manager.settings
	now := time.Now().UTC()
	if h.account != nil {
		call, cancel := context.WithTimeout(ctx, 2*time.Second)
		_ = h.account.RefreshEntitlementKeys(call)
		cancel()
	}
	invite := settings.Admission
	if !invite.Trust.Current() {
		return syncpeer.ErrProtocol
	}
	device := h.syncAccountDevice()
	device.DataSpaceID = invite.Trust.SpaceID
	if manager.peer == nil {
		err := h.connectRelay(ctx, settings, nil, now)
		if errors.Is(err, syncpeer.ErrEntitlement) && settings.Phase != "ready" &&
			!now.After(settings.VerifiedAt.Add(syncpeer.OfflineWindow)) {
			proof, proofErr := h.relayProof(ctx, device, invite.Trust.AccountID, true, now)
			if proofErr != nil {
				return proofErr
			}
			err = h.connectRelay(ctx, settings, proof, now)
		}
		if err != nil {
			return err
		}
	}
	access := manager.peer.Authorize(ctx, now)
	needsProof := errors.Is(access, syncpeer.ErrEntitlement) || access == nil && now.Sub(settings.VerifiedAt) >= 24*time.Hour
	if needsProof && (renew || now.Sub(manager.lastAttempt) >= time.Hour) {
		manager.lastAttempt = now
		proof, err := h.relayProof(ctx, device, invite.Trust.AccountID, false, now)
		err = manager.peer.RefreshEntitlement(ctx, proof, err, now)
		if err == nil {
			settings.VerifiedAt = time.Unix(proof.Claims().IssuedAt, 0)
			if err := h.storeRelay(ctx, settings); err != nil {
				return err
			}
		}
		access = manager.peer.Authorize(ctx, now)
	}
	if access != nil {
		manager.stopLAN()
		return access
	}
	ctx, cancel := context.WithDeadline(ctx, settings.VerifiedAt.Add(syncpeer.OfflineWindow))
	defer cancel()
	if !settings.NoAcceleration && !h.coldPending.Load() {
		if err := h.startPeerLAN(ctx); err == nil {
			stop := h.serveS3ThroughLAN(settings)
			defer stop()
		}
	}
	switch settings.Phase {
	case "initialize":
		checkpoint, err := manager.current.Initialize(ctx, now)
		if err != nil {
			return err
		}
		settings.Admission.Checkpoint = checkpoint
	case "join":
		if err := manager.current.Join(ctx, invite, now); err != nil {
			return err
		}
	}
	if settings.Phase != "ready" {
		settings.Phase = "ready"
		if err := h.storeRelay(ctx, settings); err != nil {
			return err
		}
	}
	if err := manager.current.Sync(ctx, now); err != nil {
		return err
	}
	settings.LastChecked = now
	return h.storeRelay(ctx, settings)
}

func relayEncode(value any) string {
	raw, _ := json.Marshal(value)
	return base64.RawURLEncoding.EncodeToString(raw)
}

func relayDecode(value string, output any) error {
	raw, err := base64.RawURLEncoding.Strict().DecodeString(strings.TrimSpace(value))
	if err != nil || contract.Decode(raw, output) != nil {
		return errors.New("invalid_argument")
	}
	return nil
}
