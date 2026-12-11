package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net"
	"strconv"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/s3relay"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type modeSwitchDraft struct {
	plan        storage.SyncSwitchPlan
	expires     time.Time
	hubKey      account.EntitlementKey
	previousHub *storage.SyncBinding
}

type modeSwitchReview struct {
	storage.SyncSwitchReview
	CanHost  bool   `json:"canHost"`
	PlanID   string `json:"planId,omitempty"`
	Target   string `json:"target,omitempty"`
	Occupied bool   `json:"occupied,omitempty"`
}

func (h *Host) modeReview(ctx context.Context) (modeSwitchReview, error) {
	review, err := h.root.SyncSwitchReview(ctx)
	if review.Mode == "peer" {
		review.Mode = "s3"
	}
	return modeSwitchReview{SyncSwitchReview: review, CanHost: h.hubHost != nil || h.syncService.Load() != nil}, err
}

func (h *Host) previewModeSwitch(ctx context.Context, request relayInput) (modeSwitchReview, error) {
	h.relay.switchDraft.Store(nil)
	view, err := h.modeReview(ctx)
	if err != nil {
		return view, err
	}
	if request.Mode == view.Mode {
		return view, storage.ErrConflict
	}
	original := view.SyncSwitchReview
	if original.Mode == "s3" {
		original.Mode = "peer"
	}
	epoch, err := contract.NewID()
	if err != nil {
		return view, err
	}
	now := time.Now().UTC()
	draft := modeSwitchDraft{plan: storage.SyncSwitchPlan{ID: epoch, Target: request.Mode, Review: original}, expires: now.Add(5 * time.Minute)}
	settings := relaySettings{NoAcceleration: h.relay.noAcceleration.Load()}
	switch request.Mode {
	case "none":
	case "hub", "s3":
		if h.secrets == nil || request.Mode == "hub" && !view.CanHost {
			return view, storage.ErrForbidden
		}
		if request.Mode == "s3" {
			settings, err = h.relayCredentials(ctx, settings, request)
			if err == nil {
				err = h.checkSwitchDestination(ctx, settings, epoch, true)
			}
			if errors.Is(err, s3relay.ErrOccupied) {
				view.Target, view.Occupied = request.Mode, true
				return view, nil
			}
			if err != nil {
				return view, errors.New(relayCode(err))
			}
		}
		identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, h.catalogContext, true)
		if err != nil {
			return view, err
		}
		device := h.syncAccountDevice()
		proof, err := h.relayDeviceProof(ctx, device, "", true, now)
		if err != nil {
			return view, errors.New(relayCode(err))
		}
		if request.Mode == "hub" {
			draft.hubKey = proof.TrustedKey()
			err = h.prepareModeHub(ctx, &draft.plan, identity.PublicKey, proof)
		} else {
			err = h.prepareModePeer(ctx, &draft.plan, &settings, request, identity.PublicKey, proof, now)
		}
		if err != nil {
			return view, errors.New(relayCode(err))
		}
	default:
		return view, errors.New("invalid_argument")
	}
	draft.plan.Settings, err = json.Marshal(settings)
	if err == nil {
		h.relay.switchDraft.Store(&draft)
		view.PlanID, view.Target = epoch, request.Mode
	}
	return view, err
}

func (h *Host) prepareModeHub(ctx context.Context, plan *storage.SyncSwitchPlan, public string, proof *account.Proof) error {
	claims := proof.Claims()
	binding := storage.SyncBinding{Role: "hub", AccountID: claims.AccountID, Epoch: plan.ID, Issuer: claims.Issuer}
	if h.hubHost != nil {
		network, err := h.root.ServiceNetwork(ctx, h.device)
		if err != nil {
			return err
		}
		ip, err := h.hubHost.address()
		if err != nil {
			return err
		}
		if !network.RemoteEnabled {
			listener, err := net.Listen("tcp4", net.JoinHostPort(ip.String(), strconv.Itoa(network.Port)))
			if err != nil {
				return errServicePortUnavailable
			}
			_ = listener.Close()
		}
		preferences, err := h.root.EmbeddedHubPreferences(ctx, nil, "", true)
		if err != nil {
			return err
		}
		if preferences.AccountID != "" && preferences.AccountID != claims.AccountID {
			return storage.ErrConflict
		}
		binding.ServerKey, err = h.embeddedHubServerKey(ctx, preferences)
		if err != nil {
			return err
		}
		preferences.Enabled, preferences.AccountID = true, claims.AccountID
		plan.HubPreferences = &preferences
	} else if authority := h.syncService.Load(); authority != nil {
		binding.ServerKey = authority.key
	} else {
		return storage.ErrForbidden
	}
	plan.Hub, plan.HubPublicKey, plan.HubPlatform = &binding, public, h.backend
	return nil
}

func (h *Host) prepareModePeer(ctx context.Context, plan *storage.SyncSwitchPlan, settings *relaySettings, request relayInput, publicKey string, proof *account.Proof, now time.Time) error {
	public, err := base64.RawURLEncoding.Strict().DecodeString(publicKey)
	if err != nil {
		return err
	}
	claims := proof.Claims()
	trust := syncpeer.Trust{Scope: syncpeer.Scope{SpaceID: h.root.SpaceID(), ModeEpoch: plan.ID, StrictBalances: request.StrictBalances},
		AccountID: claims.AccountID, Issuer: claims.Issuer, EntitlementKey: proof.TrustedKey(), Administrator: public}
	member, err := newRelayMember(trust, h.root.DeviceID(), public)
	if err != nil {
		return err
	}
	record, err := h.root.SignPeerMember(ctx, trust, member, proof, now)
	if err != nil {
		return err
	}
	plan.Proof, err = trust.Refresh(member.DeviceID, syncpeer.OfflineProof{}, proof, nil, now)
	if err != nil {
		return err
	}
	plan.Trust, plan.Member = &trust, &record
	invite := s3relay.Invitation{Trust: trust, Member: record, Administrator: record}
	master := s3relay.GenerateKey()
	defer clear(master)
	settings.Master, err = h.secrets.Protect(ctx, master, h.relayScope("master"))
	if err != nil {
		return err
	}
	if request.Password != "" {
		invite.PasswordWrapped, err = s3relay.WrapKey(master, request.Password, trust.SpaceID, trust.ModeEpoch)
		if err != nil {
			return err
		}
	}
	settings.Mode, settings.Phase, settings.Admission = "s3", "initialize", invite
	settings.VerifiedAt = time.Unix(claims.IssuedAt, 0)
	return nil
}

func (h *Host) checkSwitchDestination(ctx context.Context, settings relaySettings, epoch string, probe bool) error {
	client, err := h.relayClient(ctx, settings, nil)
	if err != nil {
		return err
	}
	defer client.Close()
	if err := s3relay.EmptyPrefix(ctx, client); err != nil || !probe {
		return err
	}
	return s3relay.CheckWritable(ctx, client, h.root.SpaceID(), epoch)
}

func (h *Host) confirmModeSwitch(ctx context.Context, request relayInput) (relayStatus, error) {
	draft := h.relay.switchDraft.Load()
	if draft == nil || draft.plan.Target == "hub-client" || draft.plan.ID != request.PlanID || time.Now().After(draft.expires) {
		return relayStatus{}, storage.ErrConflict
	}
	if draft.plan.Target == "s3" {
		var settings relaySettings
		if contract.Decode(draft.plan.Settings, &settings) != nil {
			return relayStatus{}, storage.ErrIncompatible
		}
		if err := h.checkSwitchDestination(ctx, settings, draft.plan.ID, false); err != nil {
			return relayStatus{}, errors.New(relayCode(err))
		}
	}
	plan := draft.plan
	plan.SealPending = request.SealPending
	if err := h.root.SealSyncSwitch(ctx, plan); err != nil {
		return relayStatus{}, errors.New(relayCode(err))
	}
	h.relay.switchDraft.CompareAndSwap(draft, nil)
	if draft.plan.Hub != nil {
		h.syncSigningKey.Store(&draft.hubKey)
	}
	h.wakePeerSync()
	err := h.finishModeSwitch(ctx)
	return h.relayStatus(err), nil
}

func (h *Host) finishModeSwitch(ctx context.Context) error {
	target, _ := h.root.ActiveSyncSwitch()
	h.relay.release()
	h.syncNetworkMu.Lock()
	if h.syncLinkCancel != nil {
		h.syncLinkCancel()
	}
	h.syncRoute.Store(nil)
	h.syncNetworkMu.Unlock()
	if err := h.root.PrepareSyncSwitch(ctx); err != nil {
		return err
	}
	if err := h.root.ActivateSyncSwitch(ctx); err != nil {
		return err
	}
	if err := h.loadRelaySettings(ctx); err != nil {
		return err
	}
	if h.hubHost != nil {
		if err := h.refreshEmbeddedHub(ctx); err != nil {
			return err
		}
	}
	if target == "s3" {
		h.wakePeerSync()
	}
	if target == "hub-client" {
		if access, err := h.entitledAccountFor(ctx); err == nil {
			h.resumeAccountSync(access.life)
			h.wakeSync()
		}
	}
	return nil
}
