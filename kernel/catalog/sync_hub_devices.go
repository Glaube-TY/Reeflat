package catalog

import (
	"context"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"time"
)

func (h *Host) hubDeviceSession(ctx context.Context, background bool, authorize func(context.Context) (*syncAccountAccess, error)) (*account.Session, error) {
	if background {
		if !h.accountMu.TryLock() {
			return nil, storage.ErrConflict
		}
	} else {
		h.accountMu.Lock()
	}
	defer h.accountMu.Unlock()
	access, err := authorize(ctx)
	if err != nil {
		return nil, err
	}
	if h.secrets == nil || h.account == nil || !h.account.HasInstallation() {
		return nil, account.ErrUnavailable
	}
	stored, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil {
		return nil, err
	}
	if stored.Session == nil || stored.Session.AccountID() != access.id || h.accountLimit != nil {
		return nil, account.ErrAuthentication
	}
	if !stored.Session.AccessExpired(time.Now()) {
		return stored.Session, nil
	}
	if contract.IsReadOnly(ctx) {
		return nil, account.ErrAuthentication
	}
	next, err := h.account.Refresh(ctx, stored.Session)
	if errors.Is(err, account.ErrAuthentication) {
		h.setSyncAccount(nil)
		if saveErr := h.updateAccountSession(ctx, &stored, nil); saveErr != nil {
			return nil, saveErr
		}
	}
	if err != nil {
		return nil, err
	}
	if err := h.updateAccountSession(ctx, &stored, next); err != nil {
		return nil, err
	}
	h.accountSyncChanged(stored.Session)
	if !syncAccountEntitled(stored.Session) {
		return nil, account.ErrEntitlement
	}
	return stored.Session, nil
}
