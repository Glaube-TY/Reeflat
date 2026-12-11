package catalog

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) systemActionRecord(ctx context.Context, id string) (*storage.PluginInstallation, error) {
	if !contract.IsID(id) {
		return nil, platform.ErrInvalid
	}
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return nil, err
	}
	for _, record := range records {
		if record.ID() == id {
			return record, nil
		}
	}
	return nil, storage.ErrNotFound
}
func (h *Host) systemActionDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.system.actions.list", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				InstallationID string `json:"installationId"`
			}
			if !systemInput(input, &args, "installationId") {
				return nil, platform.ErrInvalid
			}
			record, err := h.systemActionRecord(ctx, args.InstallationID)
			if err != nil {
				return nil, err
			}
			return h.root.SystemActions(ctx, record)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.system.actions.observe", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				InstallationID string   `json:"installationId"`
				RequestIDs     []string `json:"requestIds"`
				AllowUnknown   bool     `json:"allowUnknown"`
			}
			if !systemInput(input, &args, "installationId", "requestIds", "allowUnknown") {
				return nil, platform.ErrInvalid
			}
			record, err := h.systemActionRecord(ctx, args.InstallationID)
			if err != nil {
				return nil, err
			}
			return nil, h.root.ObserveSystemActions(ctx, record, args.RequestIDs, args.AllowUnknown)
		}},
	}
}
