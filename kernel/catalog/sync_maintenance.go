package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type syncMaintenanceInput struct {
	Context    string `json:"context"`
	Action     string `json:"action,omitempty"`
	DecisionID string `json:"decisionId,omitempty"`
	DeviceID   string `json:"deviceId,omitempty"`
	ID         string `json:"id,omitempty"`
	Offset     int64  `json:"offset,omitempty"`
	Chunk      string `json:"chunk,omitempty"`
}

func (h *Host) syncMaintenanceDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{Available: h.snapshotAccess, OperationID: "platform.sync.maintenance.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.syncMaintenanceCall(ctx, input, false)
		}},
		{Descriptor: broker.Descriptor{Available: h.snapshotAccess, OperationID: "platform.sync.maintenance.change", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.syncMaintenanceCall(ctx, input, true)
		}},
	}
}

func (h *Host) syncMaintenanceAccess(ctx context.Context, binding *storage.SyncBinding) bool {
	if binding == nil || binding.Role != "hub" {
		return false
	}
	if binding.Issuer == "" {
		return true
	}
	access, err := h.entitledAccountFor(ctx)
	authority := h.syncService.Load()
	return err == nil && access.id == binding.AccountID && authority != nil && authority.key == binding.ServerKey
}

func (h *Host) syncMaintenanceCall(ctx context.Context, input json.RawMessage, write bool) (any, error) {
	if !h.snapshotAccess(ctx) {
		return nil, storage.ErrForbidden
	}
	var request syncMaintenanceInput
	if len(input) > 16<<10 || contract.Decode(input, &request) != nil || write != (request.Action != "") {
		return nil, errors.New("invalid_argument")
	}
	if request.Context != h.catalogContext {
		return nil, storage.ErrConflict
	}
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if !write && request.ID != "" {
		return h.root.ReadSyncDifference(ctx, request.ID, request.Offset)
	}
	if write {
		if err := h.write(ctx); err != nil {
			return nil, err
		}
		if binding == nil {
			return nil, storage.ErrForbidden
		}
		if request.Action == "export" {
			return h.root.ExportSyncDifference(ctx, binding.Epoch)
		}
		if !h.syncMaintenanceAccess(ctx, binding) {
			return nil, storage.ErrForbidden
		}
		switch request.Action {
		case "upload":
			return h.root.UploadSyncDifference(ctx, binding.Epoch, request.ID, request.Offset, request.Chunk)
		case "import":
			err = h.root.ImportSyncDifference(ctx, binding.Epoch, request.DecisionID, request.ID)
		case "seal", "activate", "retire":
			err = h.root.ChangeSyncMaintenance(ctx, binding.Epoch, request.Action, request.DecisionID, request.DeviceID)
		default:
			return nil, errors.New("invalid_argument")
		}
		if err != nil {
			return nil, err
		}
	}
	review, err := h.root.ReviewSyncMaintenance(ctx)
	review.CanManage = review.CanManage && h.syncMaintenanceAccess(ctx, binding)
	return review, err
}
