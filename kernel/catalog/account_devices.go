package catalog

import (
	"context"
	"errors"
	"os"
	"runtime"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type accountLoginLimit struct {
	challenge     *account.DeviceLimitError
	revision      string
	unclaimed     bool
	deviceID      string
	requestID     string
	session       *account.Session
	terminalError error
}

func (h *Host) retainAccountLimit(failure error, revision string, unclaimed bool) {
	var challenge *account.DeviceLimitError
	if errors.As(failure, &challenge) {
		h.accountLimit = &accountLoginLimit{challenge: challenge, revision: revision, unclaimed: unclaimed}
		h.setSyncAccount(nil)
	}
}

func (h *Host) updateAccountSession(ctx context.Context, stored *storage.StoredAccountSession, session *account.Session) error {
	if err := h.current(ctx); err != nil {
		return errors.Join(storage.ErrUnknown, err)
	}
	saved, err := h.root.StoreAccountSession(ctx, h.secrets, h.account.Origin(), stored.Revision, session)
	if err != nil {
		if errors.Is(err, storage.ErrUnknown) {
			h.setSyncAccount(nil)
		}
		return errors.Join(storage.ErrUnknown, err)
	}
	*stored = saved
	return nil
}

func (h *Host) replaceAccountLogin(ctx context.Context, stored *storage.StoredAccountSession, deviceID string) error {
	pending := h.accountLimit
	if pending == nil {
		return &account.APIError{Code: account.DeviceReplacementExpired}
	}
	if !pending.challenge.HasDevice(deviceID) || pending.deviceID != "" && pending.deviceID != deviceID {
		return storage.ErrConflict
	}
	if pending.session != nil && pending.session.SameCredentials(stored.Session) {
		h.accountLimit = nil
		h.accountSyncChanged(stored.Session)
		return nil
	}
	if pending.revision != stored.Revision && (pending.terminalError == nil || stored.Session != nil) {
		return storage.ErrConflict
	}
	retrying := pending.requestID != ""
	if !retrying {
		requestID, err := contract.NewID()
		if err != nil {
			return err
		}
		pending.requestID, pending.deviceID = requestID, deviceID
	}
	if pending.session == nil && pending.terminalError == nil {
		session, err := h.account.ReplaceLogin(ctx, pending.challenge, deviceID, pending.requestID)
		var failure *account.APIError
		switch {
		case err == nil:
			pending.session = session
		case errors.Is(err, account.ErrAuthentication) || errors.As(err, &failure) && failure.Code == account.DeviceReplacementExpired:
			pending.terminalError = err
		default:
			var challenge *account.DeviceLimitError
			if errors.As(err, &challenge) && !retrying {
				h.retainAccountLimit(err, stored.Revision, pending.unclaimed)
			} else if !retrying && !errors.Is(err, account.ErrUnknown) {
				pending.requestID, pending.deviceID = "", ""
			}
			return err
		}
	}
	if pending.terminalError != nil {
		if pending.unclaimed && stored.Session != nil {
			if err := h.updateAccountSession(ctx, stored, nil); err != nil {
				return err
			}
		}
		h.accountLimit = nil
		h.accountSyncChanged(stored.Session)
		return pending.terminalError
	}
	if err := h.updateAccountSession(ctx, stored, pending.session); err != nil {
		return err
	}
	h.accountLimit = nil
	h.accountSyncChanged(stored.Session)
	return nil
}

func (h *Host) claimExistingAccount(ctx context.Context, stored *storage.StoredAccountSession, claimed bool, failure error) (bool, error) {
	if errors.Is(failure, account.ErrAuthentication) && stored.Session != nil {
		next, err := h.account.Refresh(ctx, stored.Session)
		if err == nil {
			if err := h.updateAccountSession(ctx, stored, next); err != nil {
				return false, err
			}
			claimed, failure = h.account.ClaimLogin(ctx, next)
		} else {
			failure = err
		}
	}
	if errors.Is(failure, account.ErrAuthentication) {
		h.setSyncAccount(nil)
		if err := h.updateAccountSession(ctx, stored, nil); err != nil {
			return false, err
		}
	}
	h.retainAccountLimit(failure, stored.Revision, true)
	return claimed, failure
}

func (h *Host) watchAccountLogin() {
	if h.account == nil || h.secrets == nil || !h.account.HasInstallation() {
		return
	}
	ticker := time.NewTicker(5 * time.Minute)
	defer ticker.Stop()
	spaceBindingChecked := false
	for {
		ctx, cancel := context.WithTimeout(h.lanLife, 20*time.Second)
		_, done := h.root.UpdateGate.Enter(ctx, false)
		if done != nil {
			session := h.checkAccountLogin(ctx)
			if !spaceBindingChecked && session != nil {
				spaceBindingChecked = h.checkAccountSpaceBinding(ctx, session)
			}
			done()
		}
		cancel()
		select {
		case <-h.lanLife.Done():
			return
		case <-ticker.C:
		}
	}
}

func (h *Host) checkAccountLogin(ctx context.Context) *account.Session {
	if !h.accountMu.TryLock() {
		return nil
	}
	blocked := h.accountLimit != nil
	h.accountMu.Unlock()
	if blocked {
		return nil
	}
	stored, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil || stored.Session == nil {
		return nil
	}
	claimed, failure := h.account.ClaimLogin(ctx, stored.Session)
	if claimed {
		return stored.Session
	}
	var limited *account.DeviceLimitError
	if !errors.Is(failure, account.ErrAuthentication) && !errors.As(failure, &limited) {
		return nil
	}
	h.accountMu.Lock()
	defer h.accountMu.Unlock()
	if h.current(ctx) != nil || h.accountLimit != nil {
		return nil
	}
	current, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil || current.Revision != stored.Revision {
		return nil
	}
	claimed, failure = h.claimExistingAccount(ctx, &current, claimed, failure)
	if failure == nil {
		h.accountSyncChanged(current.Session)
	}
	if claimed {
		return current.Session
	}
	return nil
}

func (h *Host) checkAccountSpaceBinding(ctx context.Context, session *account.Session) bool {
	if !syncAccountEntitled(session) {
		return true
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return false
	}
	if binding == nil || binding.AccountID != session.AccountID() {
		return true
	}
	name, err := os.Hostname()
	if err != nil || name == "" {
		return false
	}
	err = h.account.BindDevice(ctx, session, account.Device{
		DeviceID: h.root.DeviceID(), DataSpaceID: h.root.SpaceID(), DisplayName: name, Platform: runtime.GOOS,
	})
	return err == nil || errors.Is(err, account.ErrEntitlement)
}
