package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) workspaceRecoveryDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, operation := range []string{"pending", "outcome", "forget"} {
		mode := "read"
		if operation == "forget" {
			mode = "write"
		}
		descriptor := broker.Descriptor{OperationID: "platform.workspaces." + operation, DomainOperationKey: mode}
		if operation == "outcome" {
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"requestId":{"type":"string"}},"required":["context","requestId"],"additionalProperties":false}`)
		}
		definitions = append(definitions, broker.Definition{
			Descriptor: descriptor,
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Context   string `json:"context"`
					RequestID string `json:"requestId,omitempty"`
				}
				if len(input) > 1024 || contract.Decode(input, &request) != nil || operation == "pending" && request.RequestID != "" || operation != "pending" && !contract.IsID(request.RequestID) {
					return nil, errors.New("invalid_argument")
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				if operation == "forget" {
					if err := h.write(ctx); err != nil {
						return nil, err
					}
				}
				if request.Context != h.catalogContext {
					return nil, storage.ErrConflict
				}
				switch operation {
				case "pending":
					return h.root.PendingPlatformCommands(ctx, h.device)
				case "outcome":
					return h.root.PlatformCommandOutcome(ctx, h.device, request.RequestID)
				default:
					return nil, h.root.ForgetPlatformCommand(ctx, h.device, request.RequestID)
				}
			},
		})
	}
	return definitions
}
