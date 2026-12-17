package catalog

import (
	"context"
	"encoding/json"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

func (h *Host) OpenPeerSync(ctx context.Context, trust syncpeer.Trust, local syncpeer.SignedMember, proof *account.Proof, now time.Time) (*storage.PeerSync, error) {
	return h.root.OpenPeerSync(ctx, trust, local, proof, now)
}

type projectionReplayKey struct{}

type ledgerReplay struct {
	pkg     *contract.PackageEnvelope
	service *runner.Service
	files   *storage.ProjectionFiles
}

func (replay *ledgerReplay) close() {
	if replay.service != nil {
		replay.service.Close()
		replay.service = nil
	}
	replay.files = nil
}

func beginProjectionReplay(ctx context.Context) (context.Context, func()) {
	replay := &ledgerReplay{}
	return context.WithValue(ctx, projectionReplayKey{}, replay), replay.close
}

func (h *Host) validateLedger(ctx context.Context, ledger *storage.ProjectionFiles, strict bool) error {
	h.mu.Lock()
	pkg := h.bundled["accounting"]
	selected := h.bindings["accounting"]
	h.mu.Unlock()
	if !h.activated.Load() || h.SafeMode() || pkg == nil || selected == nil || selected.closed.Load() || selected.backgroundFailed.Load() {
		return storage.ErrForbidden
	}
	replay, _ := ctx.Value(projectionReplayKey{}).(*ledgerReplay)
	if replay == nil {
		replay = &ledgerReplay{}
		defer replay.close()
	}
	if replay.pkg != pkg {
		replay.close()
		replay.pkg = pkg
	}
	replay.files = ledger
	defer func() { replay.files = nil }()
	if replay.service == nil {
		if err := h.startLedgerValidation(ctx, replay); err != nil {
			return err
		}
	}
	err := validateAccounts(ctx, replay.service, strict)
	if err != nil {
		replay.close()
	}
	return err
}

func (h *Host) startLedgerValidation(ctx context.Context, replay *ledgerReplay) error {
	pkg := replay.pkg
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
		value, err := replay.files.Read(method, input)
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
	replay.service = service
	return nil
}

func validateAccounts(ctx context.Context, service *runner.Service, strict bool) error {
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
