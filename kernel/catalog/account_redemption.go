package catalog

import (
	"context"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type membershipRedemption struct {
	Status               *accountStatus     `json:"status,omitempty"`
	Redemption           account.Redemption `json:"redemption"`
	AuthorizationPending bool               `json:"authorizationPending"`
}

func (h *Host) redeemMembership(ctx context.Context, stored *storage.StoredAccountSession, code, portal string) (any, error) {
	next, redemption, err := h.account.Redeem(ctx, stored.Session, code)
	if err != nil {
		var failure *account.APIError
		if errors.As(err, &failure) && failure.RetryAfter > 0 {
			return map[string]int{"retryAfter": failure.RetryAfter}, err
		}
		return nil, err
	}
	reply := membershipRedemption{Redemption: redemption}
	if h.updateAccountSession(ctx, stored, next) == nil {
		h.accountSyncChanged(stored.Session)
		reply.Status = &accountStatus{true, portal, stored.Session.Status()}
	}
	return reply, nil
}

func (h *Host) refreshRedeemedAuthorization(ctx context.Context, accountID string) error {
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return err
	}
	device := h.syncAccountDevice()
	if binding != nil {
		if binding.AccountID != accountID {
			return storage.ErrForbidden
		}
		_, err := h.refreshRedeemedProof(ctx, accountID, device, time.Now().UTC())
		return err
	}
	relay := h.relay
	if relay == nil {
		return nil
	}
	relay.mu.Lock()
	defer relay.mu.Unlock()
	settings := relay.settings
	if _, stage := h.root.ActiveSyncSwitch(); stage != "" {
		return storage.ErrSyncSwitchPending
	}
	if settings.Phase == "" {
		return nil
	}
	invitation := settings.Admission
	if invitation.Trust.AccountID != accountID || invitation.Member.DeviceID != device.DeviceID {
		return storage.ErrForbidden
	}
	device.DataSpaceID = invitation.Trust.SpaceID
	now := time.Now().UTC()
	proof, err := h.refreshRedeemedProof(ctx, accountID, device, now)
	if err != nil {
		return err
	}
	peer, err := h.OpenPeerSync(ctx, invitation.Trust, invitation.Member, nil, now)
	if err != nil {
		return err
	}
	if err := peer.RefreshEntitlement(ctx, proof, nil, now); err != nil {
		return err
	}
	settings.VerifiedAt = time.Unix(proof.Claims().IssuedAt, 0).UTC()
	return h.storeRelay(ctx, settings)
}

func (h *Host) refreshRedeemedProof(ctx context.Context, accountID string, device account.Device, now time.Time) (*account.Proof, error) {
	h.accountMu.Lock()
	defer h.accountMu.Unlock()
	stored, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil {
		return nil, err
	}
	if stored.Session.AccountID() != accountID {
		return nil, account.ErrAuthentication
	}
	return h.account.RefreshBoundProof(ctx, stored.Session, device, now)
}
