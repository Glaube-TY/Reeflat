package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

func (h *Host) validateSyncAccounting(ctx context.Context, ledger *storage.SyncAccountingLedger) error {
	return h.validateLedger(ctx, ledger, false)
}

func (h *Host) OpenPeerSync(ctx context.Context, trust syncpeer.Trust, local syncpeer.SignedMember, proof *account.Proof, now time.Time) (*storage.PeerSync, error) {
	return h.root.OpenPeerSync(ctx, trust, local, proof, now, h.validatePeerAccounting)
}

func (h *Host) validatePeerAccounting(ctx context.Context, ledger *storage.SyncAccountingLedger, strict bool) error {
	err := h.validateLedger(ctx, ledger, strict)
	if err == nil || errors.Is(err, syncpeer.ErrConstraint) {
		return err
	}
	switch broker.ErrorCode(err) {
	case "conflict", "invalid_argument", "not_found":
		return syncpeer.ErrConstraint
	case "execution_limit", "timeout", "busy", "cancelled":
		return syncpeer.ErrWaiting
	}
	return err
}

func (h *Host) validateLedger(ctx context.Context, ledger *storage.SyncAccountingLedger, strict bool) error {
	h.mu.Lock()
	pkg := h.bundled["accounting"]
	selected := h.bindings["accounting"]
	h.mu.Unlock()
	if !h.activated.Load() || h.SafeMode() || pkg == nil || selected == nil || selected.closed.Load() || selected.backgroundFailed.Load() {
		return storage.ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil {
		return err
	}
	source, found := pkg.Resource(declaration.Entry)
	if !found {
		return storage.ErrIncompatible
	}
	engine, err := h.executionEngine(ctx)
	if err != nil {
		return err
	}
	service, err := engine.NewBulkService(ctx, declaration, string(source), func(_ context.Context, method string, input json.RawMessage) runner.HostReply {
		value, err := ledger.Read(method, input)
		if err == nil {
			var raw []byte
			raw, err = contract.MarshalJSON(value)
			if err == nil {
				return runner.HostReply{Value: raw}
			}
		}
		return runner.HostReply{Code: broker.ErrorCode(err)}
	})
	if err != nil {
		return err
	}
	defer service.Close()
	input := json.RawMessage("{}")
	seen := map[string]bool{}
	for {
		result, err := service.Invoke(ctx, "accounts", input)
		if err != nil || !strict {
			return err
		}
		var page struct {
			Items      []struct{ OpeningMinor, PostedMinor int64 }
			NextCursor *string
		}
		if json.Unmarshal(result, &page) != nil || page.Items == nil {
			return storage.ErrIncompatible
		}
		for _, account := range page.Items {
			if account.PostedMinor < -account.OpeningMinor {
				return syncpeer.ErrConstraint
			}
		}
		if page.NextCursor == nil {
			return nil
		}
		cursor := *page.NextCursor
		if seen[cursor] {
			return storage.ErrIncompatible
		}
		seen[cursor] = true
		input, _ = json.Marshal(map[string]string{"cursor": cursor})
	}
}
