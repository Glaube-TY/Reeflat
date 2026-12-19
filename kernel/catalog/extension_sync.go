package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) extensionSyncDefinitions() []broker.Definition {
	return []broker.Definition{{Descriptor: broker.Descriptor{OperationID: "platform.plugins.sync-status", DomainOperationKey: "read", Description: "Read retained original package writes and package materialization issues; this method never retries a write.", InputSchema: json.RawMessage(`{"type":"object","properties":{},"required":[],"additionalProperties":false}`), OutputSchema: json.RawMessage(`{"type":"object","properties":{"pendingRequests":{"type":"array","items":{"type":"string","format":"uuid"}},"issues":{"type":"object","additionalProperties":{"type":"string"}}},"required":["pendingRequests","issues"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		var fields map[string]json.RawMessage
		if contract.Decode(input, &fields) != nil || fields == nil || len(fields) != 0 {
			return nil, errors.New("invalid_argument")
		}
		pending, err := h.root.PendingExtensionWrites(ctx)
		if err != nil {
			return nil, err
		}
		h.mu.Lock()
		defer h.mu.Unlock()
		issues := map[string]string{}
		for key, code := range h.extensionIssues {
			issues[key] = code
		}
		return map[string]any{"pendingRequests": pending, "issues": issues}, nil
	}}}
}

func (h *Host) extensionBlocked(key string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	code := h.extensionIssues[key]
	return code != "" && code != storage.ErrExtensionUpgrade.Error() && code != storage.ErrExtensionCleanup.Error()
}

func extensionIssueCodes(issues map[string]error) map[string]string {
	codes := map[string]string{}
	for key, err := range issues {
		codes[key] = broker.ErrorCode(err)
		if errors.Is(err, storage.ErrPackageReinstall) {
			codes[key] = storage.ErrPackageReinstall.Error()
		}
		if errors.Is(err, storage.ErrExtensionUpgrade) {
			codes[key] = storage.ErrExtensionUpgrade.Error()
		}
		if errors.Is(err, storage.ErrExtensionCleanup) {
			codes[key] = storage.ErrExtensionCleanup.Error()
		}
	}
	return codes
}

// The caller holds mutation; runtime selections are projections of the Shared package selection.
func (h *Host) reconcileExtensions(ctx context.Context) error {
	if h.SafeMode() || h.preparing.Load() {
		return nil
	}
	stamp, err := h.root.ExtensionStamp(ctx, h.device)
	if err != nil {
		return err
	}
	if stamp == h.extensionStamp {
		return nil
	}
	changed, issues, err := h.root.ReconcileExtensions(ctx, h.device)
	if err != nil {
		return err
	}
	h.mu.Lock()
	refresh := changed || len(h.extensionIssues) > 0
	h.mu.Unlock()
	h.updateExtensionIssues(issues)
	blocked := false
	for key, issue := range issues {
		if !errors.Is(issue, storage.ErrExtensionUpgrade) {
			blocked = true
			if !errors.Is(issue, storage.ErrExtensionCleanup) {
				h.detach(key)
			}
		}
	}
	if refresh {
		records, err := h.root.PluginInstallations(ctx, h.device)
		if err != nil {
			return err
		}
		if err := h.refresh(ctx, records, ""); err != nil {
			return err
		}
		h.background.invalidate(nil)
	}
	if blocked {
		h.extensionStamp = ""
		return nil
	}
	after, err := h.root.ExtensionStamp(ctx, h.device)
	if err != nil {
		return err
	}
	if after == stamp {
		h.extensionStamp = after
	} else {
		h.extensionStamp = ""
	}
	return nil
}
