package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) syncIdentityDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, operation := range []string{"read", "prepare"} {
		mode := "read"
		if operation == "prepare" {
			mode = "write"
		}
		definitions = append(definitions, broker.Definition{
			Descriptor: broker.Descriptor{OperationID: "platform.sync.identity." + operation, DomainOperationKey: mode},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Context string `json:"context"`
				}
				if len(input) > 1024 || contract.Decode(input, &request) != nil {
					return nil, errors.New("invalid_argument")
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				if operation == "prepare" {
					if err := h.write(ctx); err != nil {
						return nil, err
					}
				}
				if request.Context != h.catalogContext {
					return nil, storage.ErrConflict
				}
				return h.root.SyncDeviceIdentity(ctx, h.secrets, h.catalogContext, operation == "prepare")
			},
		})
	}
	return definitions
}
