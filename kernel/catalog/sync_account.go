package catalog

import (
	"context"
	"encoding/json"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/account"
)

type syncAccountAccess struct {
	id     string
	life   context.Context
	cancel context.CancelFunc
}

type syncAccountKey struct{}

// setSyncAccount runs at Host initialization or under accountMu after observing the sealed session.
func (h *Host) setSyncAccount(session *account.Session) *syncAccountAccess {
	id := session.AccountID()
	entitled := syncAccountEntitled(session)
	if current := h.syncAccount.Load(); current != nil && current.id == id && (current.life != nil) == entitled {
		return nil
	}
	previous := h.syncAccount.Swap(nil)
	if previous != nil && previous.cancel != nil {
		previous.cancel()
	}
	if previous == nil || previous.id != id {
		defer h.notificationAccountChanged()
	}
	h.syncRoute.Store(nil)
	if server := h.syncService.Load(); server != nil {
		server.Notify()
	}
	if id == "" || h.lanLife.Err() != nil {
		return nil
	}
	if !entitled {
		h.syncAccount.Store(&syncAccountAccess{id: id})
		return nil
	}
	life, cancel := context.WithCancel(h.lanLife)
	access := &syncAccountAccess{id, life, cancel}
	h.syncAccount.Store(access)
	return access
}

func syncAccountEntitled(session *account.Session) bool {
	return slices.Contains(session.Status().Entitlements, account.SelfHostedMultiDevice)
}

func (h *Host) accountSyncChanged(session *account.Session) {
	if access := h.setSyncAccount(session); access != nil {
		h.resumeAccountSync(access.life)
	}
}

func (h *Host) syncAccountActive() bool {
	_, err := h.syncAccountFor(context.Background())
	return err == nil
}

func (h *Host) syncAccountFor(ctx context.Context) (*syncAccountAccess, error) {
	if h.account == nil {
		return nil, account.ErrUnavailable
	}
	return h.entitledAccountFor(ctx)
}

func (h *Host) entitledAccountFor(ctx context.Context) (*syncAccountAccess, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	access := h.syncAccount.Load()
	admitted, _ := ctx.Value(syncAccountKey{}).(*syncAccountAccess)
	if access == nil || admitted != nil && admitted != access {
		return nil, account.ErrAuthentication
	}
	if access.life == nil {
		return nil, account.ErrEntitlement
	}
	if access.life.Err() != nil {
		return nil, account.ErrAuthentication
	}
	return access, nil
}

func syncAccountRequired(operation string) bool {
	name, sync := strings.CutPrefix(operation, "platform.sync.")
	if !sync {
		return false
	}
	if strings.HasPrefix(name, "relay.") || name == "maintenance.read" || name == "maintenance.change" {
		return false
	}
	switch name {
	case "status.read", "connection.read", "connection.pause", "connection.check", "identity.read", "conflicts.list", "conflicts.version", "conflicts.outcome":
		return false
	}
	return true
}

func (h *Host) withSyncAccount(call func(context.Context, json.RawMessage) (any, error)) func(context.Context, json.RawMessage) (any, error) {
	return h.withAccountAccess(call, h.syncAccountFor)
}

func (h *Host) withAccountAccess(call func(context.Context, json.RawMessage) (any, error), authorize func(context.Context) (*syncAccountAccess, error)) func(context.Context, json.RawMessage) (any, error) {
	return func(ctx context.Context, input json.RawMessage) (any, error) {
		access, err := authorize(ctx)
		if err != nil {
			return nil, err
		}
		ctx, cancel := context.WithCancel(context.WithValue(ctx, syncAccountKey{}, access))
		stop := context.AfterFunc(access.life, cancel)
		defer func() { stop(); cancel() }()
		return call(ctx, input)
	}
}
