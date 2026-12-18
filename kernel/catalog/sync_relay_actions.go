package catalog

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/s3relay"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type relayInput struct {
	Context     string               `json:"context"`
	Location    *s3relay.Location    `json:"location,omitempty"`
	Credentials *s3relay.Credentials `json:"credentials,omitempty"`
	Paused      *bool                `json:"paused,omitempty"`
	Password    string               `json:"password,omitempty"`
	Recovery    string               `json:"recovery,omitempty"`
	Code        string               `json:"code,omitempty"`
	FileID      string               `json:"fileId,omitempty"`
	Fingerprint string               `json:"fingerprint,omitempty"`
	BranchID    string               `json:"branchId,omitempty"`
	RequestID   string               `json:"requestId,omitempty"`
	Mode        string               `json:"mode,omitempty"`
	Enabled     *bool                `json:"enabled,omitempty"`
	DeviceID    string               `json:"deviceId,omitempty"`
	PeerAddress *syncpeer.LANAddress `json:"peerAddress,omitempty"`
	PlanID      string               `json:"planId,omitempty"`
	SealPending bool                 `json:"sealPending,omitempty"`
}

type relayDeviceCode struct {
	Identity contract.SyncDeviceIdentity `json:"identity"`
	Platform string                      `json:"platform"`
	Name     string                      `json:"name"`
}

func (h *Host) relayDefinitions() []broker.Definition {
	definitions := []broker.Definition{{
		Descriptor: broker.Descriptor{OperationID: "platform.sync.relay.refresh", DomainOperationKey: "write", Available: h.refreshAccess},
		Call:       h.refreshSync,
	}}
	for _, name := range []string{"read", "configure", "test", "initialize", "join", "device-code", "approve", "recovery", "pause", "check", "resolve-note", "acceleration", "members", "address", "revoke", "mode-review", "mode-preflight", "mode-apply"} {
		mode := "write"
		if name == "read" || name == "members" || name == "mode-review" {
			mode = "read"
		}
		definitions = append(definitions, broker.Definition{
			Descriptor: broker.Descriptor{OperationID: "platform.sync.relay." + name, DomainOperationKey: mode},
			Call:       func(ctx context.Context, input json.RawMessage) (any, error) { return h.relayCall(ctx, name, input) },
		})
	}
	return definitions
}

func (h *Host) relayCall(ctx context.Context, operation string, input json.RawMessage) (any, error) {
	var request relayInput
	if len(input) > 24000 || contract.Decode(input, &request) != nil || len(request.Code) > 8192 || len(request.Recovery) > 128 || len(request.Password) > 1024 {
		return nil, errors.New("invalid_argument")
	}
	transport, frontend := broker.Transport(ctx), platform.Frontend(ctx)
	if request.Context != h.catalogContext || transport != "" &&
		(transport != "http" || frontend != "browser-desktop" && frontend != "browser-mobile") {
		return nil, storage.ErrForbidden
	}
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	switch request.Mode {
	case "", "none", "hub", "s3":
	default:
		return nil, errors.New("invalid_argument")
	}
	manager := h.relay
	if operation == "read" {
		if status := manager.status.Load(); status != nil {
			result := *status
			binding, err := h.root.ReadSyncBinding(ctx)
			if err != nil {
				return nil, err
			}
			if binding != nil {
				result.Mode = "hub"
			}
			result.SwitchTarget, result.SwitchStage = h.root.ActiveSyncSwitch()
			return result, nil
		}
		return relayStatus{State: "saved_local"}, nil
	}
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	switch operation {
	case "mode-review":
		return h.modeReview(ctx)
	case "mode-preflight":
		return h.previewModeSwitch(ctx, request)
	case "initialize", "join":
		if request.Mode != "" && request.Mode != "s3" {
			return nil, errors.New("invalid_argument")
		}
	}
	if operation == "pause" && request.Paused != nil && *request.Paused {
		manager.paused.Store(true)
		manager.stopTransfer()
	}
	var expected *relayStateSnapshot
	var draft *modeSwitchDraft
	if operation == "acceleration" || operation == "mode-apply" {
		state, err := h.switchState()
		if err != nil {
			return nil, err
		}
		if operation == "mode-apply" {
			draft = manager.switchDraft.Load()
			if err := h.checkModeSwitch(ctx, draft, request); err != nil {
				return nil, err
			}
		} else if request.Enabled == nil {
			return nil, storage.ErrConflict
		}
		if err := h.beginRelayChange(ctx, state, draft); err != nil {
			return nil, err
		}
		defer h.endRelayChange()
		expected = state
	}
	manager.mu.Lock()
	defer manager.mu.Unlock()
	if expected != nil {
		if err := h.write(ctx); err != nil {
			return nil, err
		}
		if manager.snapshot.Load() != expected {
			return nil, storage.ErrConflict
		}
	}
	if manager.loadErr != nil {
		return nil, manager.loadErr
	}
	settings := manager.settings
	if settings.Phase != "" && !settings.Admission.Trust.Current() && operation != "recovery" && !(operation == "pause" && request.Paused != nil && *request.Paused) {
		return nil, syncpeer.ErrProtocol
	}
	if _, stage := h.root.ActiveSyncSwitch(); stage != "" {
		return nil, storage.ErrSyncSwitchPending
	}
	if operation == "pause" {
		if request.Paused == nil || settings.Phase == "" {
			manager.paused.Store(settings.Paused)
			return nil, storage.ErrConflict
		}
		settings.Paused = *request.Paused
		if err := h.storeRelay(ctx, settings); err != nil {
			manager.paused.Store(manager.settings.Paused)
			return nil, err
		}
		manager.paused.Store(settings.Paused)
		if settings.Paused {
			manager.stopLAN()
			return h.relayStatus(nil), nil
		}
		err := h.relayTransfer(ctx, func(ctx context.Context) error { return h.relayCheck(ctx, true) })
		return h.relayStatus(err), nil
	}
	var result any
	var err error
	switch operation {
	case "mode-apply":
		return h.confirmModeSwitch(ctx, draft, request)
	case "acceleration":
		settings.NoAcceleration = !*request.Enabled
		if err := h.storeRelay(ctx, settings); err != nil {
			return nil, err
		}
		if settings.NoAcceleration {
			manager.stopLAN()
		}
		h.syncNetworkMu.Lock()
		if h.syncLinkCancel != nil {
			h.syncLinkCancel()
		}
		h.syncNetworkMu.Unlock()
		h.wakeSync()
		h.wakePeerSync()
	case "members":
		return h.peerMemberSettings(ctx)
	case "address":
		if manager.peer == nil || request.PeerAddress == nil {
			return nil, storage.ErrConflict
		}
		member, err := manager.peer.Member(ctx, request.DeviceID)
		if err != nil || member.Revoked || member.DeviceID == h.root.DeviceID() {
			return nil, syncpeer.ErrDenied
		}
		if _, err := request.PeerAddress.Endpoint(); err != nil {
			return nil, err
		}
		if settings.PeerAddresses == nil {
			settings.PeerAddresses = map[string]syncpeer.LANAddress{}
		}
		settings.PeerAddresses[member.DeviceID] = *request.PeerAddress
		err = h.storeRelay(ctx, settings)
		if err == nil {
			h.wakePeerSync()
		}
	case "resolve-note":
		return nil, syncpeer.ErrProtocol
	case "recovery":
		master, err := h.relayMaster(ctx, settings)
		if err != nil {
			return nil, err
		}
		defer clear(master)
		return s3relay.RecoveryKey(master), nil
	case "configure":
		settings, err = h.relayCredentials(ctx, settings, request)
		if err == nil {
			err = h.storeRelay(ctx, settings)
		}
		if err == nil {
			manager.release()
		}
	case "device-code":
		if h.secrets == nil {
			return nil, storage.ErrForbidden
		}
		device := h.syncAccountDevice()
		identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, h.catalogContext, true)
		if err != nil {
			return nil, err
		}
		return relayEncode(relayDeviceCode{Identity: *identity, Platform: device.Platform, Name: device.DisplayName}), nil
	default:
		if manager.paused.Load() {
			return h.relayStatus(nil), nil
		}
		err = h.relayTransfer(ctx, func(ctx context.Context) error {
			switch operation {
			case "initialize", "join":
				return h.activateRelay(ctx, request, operation)
			case "check":
				if settings.Phase != "" {
					return h.relayCheck(ctx, true)
				}
				fallthrough
			case "test":
				if settings.Phase != "" {
					if manager.peer == nil {
						if err := h.connectRelay(ctx, settings, nil, time.Now()); err != nil {
							return err
						}
					}
					return h.relayCheck(ctx, false)
				}
				return h.testRelay(ctx, settings, request)
			case "approve":
				code, err := h.approveRelayDevice(ctx, request.Code)
				if err == nil {
					result = code
				}
				return err
			case "revoke":
				return h.revokeRelayDevice(ctx, request.DeviceID)
			default:
				return errors.New("invalid_argument")
			}
		})
	}
	if err != nil {
		h.relayStatus(err)
		return nil, errors.New(relayCode(err))
	}
	if result != nil {
		return result, nil
	}
	return h.relayStatus(nil), nil
}

func (h *Host) relayCredentials(ctx context.Context, settings relaySettings, request relayInput) (relaySettings, error) {
	if request.Location == nil || h.secrets == nil || settings.Phase != "" && settings.Location != *request.Location {
		return settings, storage.ErrConflict
	}
	if request.Credentials == nil && settings.Location == *request.Location && len(settings.Secrets) != 0 {
		return settings, nil
	}
	if request.Credentials == nil {
		return settings, s3relay.ErrConfig
	}
	client, err := s3relay.NewClient(*request.Location, *request.Credentials, nil)
	if err != nil {
		return settings, err
	}
	client.Close()
	plain, err := json.Marshal(request.Credentials)
	if err != nil {
		return settings, err
	}
	defer clear(plain)
	sealed, err := h.secrets.Protect(ctx, plain, h.relayScope("credentials"))
	if err != nil {
		return settings, err
	}
	settings.Location, settings.Secrets = *request.Location, sealed
	return settings, nil
}

func (h *Host) testRelay(ctx context.Context, settings relaySettings, request relayInput) error {
	if request.Location != nil {
		var err error
		settings, err = h.relayCredentials(ctx, settings, request)
		if err != nil {
			return err
		}
	}
	client, err := h.relayClient(ctx, settings, nil)
	if err != nil {
		return err
	}
	defer client.Close()
	err = s3relay.EmptyPrefix(ctx, client)
	if errors.Is(err, s3relay.ErrOccupied) {
		return nil
	}
	return err
}

func (h *Host) activateRelay(ctx context.Context, request relayInput, phase string) error {
	settings := h.relay.settings
	if settings.Phase != "" {
		if settings.Phase != phase {
			return storage.ErrConflict
		}
		return h.relayCheck(ctx, true)
	}
	if err := h.root.CheckRelayRoot(ctx); err != nil {
		return err
	}
	settings.Mode = "s3"
	if request.Location != nil {
		var err error
		settings, err = h.relayCredentials(ctx, settings, request)
		if err != nil {
			return err
		}
	}
	identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, h.catalogContext, true)
	if err != nil {
		return err
	}
	public, err := base64.RawURLEncoding.Strict().DecodeString(identity.PublicKey)
	if err != nil {
		return err
	}
	now := time.Now().UTC()
	device := h.syncAccountDevice()
	invite := s3relay.Invitation{}
	if phase != "join" && request.Recovery != "" {
		return syncpeer.ErrDenied
	}
	if phase == "join" {
		if relayDecode(request.Code, &invite) != nil || !invite.Valid() ||
			invite.Member.DeviceID != device.DeviceID || !bytes.Equal(public, invite.Member.PublicKey) {
			return syncpeer.ErrDenied
		}
		device.DataSpaceID = invite.Trust.SpaceID
		if invite.PeerAddress != nil {
			if _, err := invite.PeerAddress.Endpoint(); err != nil {
				return err
			}
			settings.PeerAddresses = map[string]syncpeer.LANAddress{invite.Administrator.DeviceID: *invite.PeerAddress}
		}
	}
	proof, err := h.relayProof(ctx, device, invite.Trust.AccountID, true, now)
	if err != nil {
		return err
	}
	client, err := h.relayClient(ctx, settings, nil)
	if err != nil {
		return err
	}
	defer client.Close()
	var master []byte
	if phase == "join" {
		if _, err := invite.Trust.WithEntitlementAuthority(h.account).Refresh(device.DeviceID, syncpeer.OfflineProof{}, proof, nil, now); err != nil {
			return err
		}
		if request.Recovery != "" && request.Password == "" {
			master, err = s3relay.ReadRecoveryKey(request.Recovery)
		} else if request.Password != "" && request.Recovery == "" {
			master, err = s3relay.UnwrapKey(invite.PasswordWrapped, request.Password, invite.Trust.SpaceID, invite.Trust.ModeEpoch)
		} else {
			err = s3relay.ErrUnlock
		}
		if err != nil {
			return err
		}
		defer clear(master)
		keys, err := s3relay.NewKeys(master, invite.Trust.SpaceID, invite.Trust.ModeEpoch)
		if err != nil {
			return err
		}
		preflight := s3relay.NewRelay(client, keys, nil, nil, invite.Trust, invite.Member)
		if err := preflight.VerifyMember(ctx, invite.Administrator); err != nil {
			return err
		}
		if err := preflight.VerifyMember(ctx, invite.Member); err != nil {
			return err
		}
	} else {
		if err := s3relay.EmptyPrefix(ctx, client); err != nil {
			return err
		}
		epoch, err := contract.NewID()
		if err != nil {
			return err
		}
		invite.Trust = syncpeer.Trust{Scope: syncpeer.Scope{RequiredFeatures: syncpeer.CurrentFeatures, SpaceID: device.DataSpaceID, ModeEpoch: epoch, Protocol: syncpeer.ProtocolVersion}, AccountID: proof.Claims().AccountID,
			Issuer: proof.Claims().Issuer, EntitlementKey: proof.TrustedKey(), Administrator: public}
		member, err := newRelayMember(invite.Trust, device.DeviceID, public)
		if err != nil {
			return err
		}
		invite.Member, err = h.root.SignPeerMember(ctx, invite.Trust, member, proof, now)
		if err != nil {
			return err
		}
		invite.Administrator = invite.Member
		master = s3relay.GenerateKey()
		defer clear(master)
		if request.Password != "" {
			invite.PasswordWrapped, err = s3relay.WrapKey(master, request.Password, invite.Trust.SpaceID, epoch)
			if err != nil {
				return err
			}
		}
	}
	settings.Master, err = h.secrets.Protect(ctx, master, h.relayScope("master"))
	if err != nil {
		return err
	}
	settings.Admission, settings.Phase = invite, phase
	settings.VerifiedAt = time.Unix(proof.Claims().IssuedAt, 0)
	if err := h.storeRelay(ctx, settings); err != nil {
		return err
	}
	if err := h.connectRelay(ctx, settings, proof, now); err != nil {
		return err
	}
	return h.relayCheck(ctx, false)
}

func newRelayMember(trust syncpeer.Trust, device string, public []byte) (syncpeer.Member, error) {
	stream, err := contract.NewID()
	if err != nil {
		return syncpeer.Member{}, err
	}
	generation, err := contract.NewID()
	return syncpeer.Member{Scope: trust.Scope, AccountID: trust.AccountID, DeviceID: device, StreamID: stream, Generation: generation, Revision: 1, PublicKey: public}, err
}

func (h *Host) approveRelayDevice(ctx context.Context, code string) (string, error) {
	settings := h.relay.settings
	invite := settings.Admission
	if settings.Phase != "ready" || !invite.Trust.IsAdministrator(invite.Member) {
		return "", storage.ErrForbidden
	}
	var target relayDeviceCode
	if relayDecode(code, &target) != nil || target.Identity.Verify() != nil {
		return "", syncpeer.ErrDenied
	}
	if err := h.relayCheck(ctx, false); err != nil {
		return "", err
	}
	now := time.Now().UTC()
	public, err := base64.RawURLEncoding.Strict().DecodeString(target.Identity.PublicKey)
	if err != nil {
		return "", err
	}
	peer := h.relay.peer
	record, err := peer.Member(ctx, target.Identity.DeviceID)
	if errors.Is(err, storage.ErrNotFound) {
		device := h.syncAccountDevice()
		device.DeviceID, device.DataSpaceID, device.DisplayName, device.Platform = target.Identity.DeviceID, invite.Trust.SpaceID, target.Name, target.Platform
		proof, err := h.relayProof(ctx, device, invite.Trust.AccountID, true, now)
		if err != nil {
			return "", err
		}
		member, err := newRelayMember(invite.Trust, device.DeviceID, public)
		if err != nil {
			return "", err
		}
		record, err = h.root.SignPeerMember(ctx, invite.Trust, member, proof, now)
		if err != nil {
			return "", err
		}
		if err := peer.SetMember(ctx, record, now); err != nil {
			return "", err
		}
	} else if err != nil {
		return "", err
	}
	if record.Revoked || !bytes.Equal(record.PublicKey, public) {
		return "", syncpeer.ErrDenied
	}
	if h.relay.lan != nil {
		invite.PeerAddress = &h.relay.lan.address
	}
	checkpoint, err := h.relay.current.WriteCheckpoint(ctx, now)
	if err != nil {
		return "", err
	}
	if err := h.relay.current.PublishMember(ctx, record); err != nil {
		return "", err
	}
	invite.Member, invite.Checkpoint = record, checkpoint
	return relayEncode(invite), nil
}
