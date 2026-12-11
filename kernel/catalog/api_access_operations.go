package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type apiAccessOperation struct {
	Key         string `json:"key"`
	Description string `json:"description"`
	Safety      string `json:"safety"`
}

func declaresPluginAPI(declaration *contract.PluginDeclaration, operation string) bool {
	return slices.ContainsFunc(declaration.ProvidedAPIs, func(api contract.PluginAPI) bool {
		return slices.Contains(api.Operations, operation)
	})
}

func (h *Host) apiAccessOperationsDefinition() broker.Definition {
	return broker.Definition{
		Descriptor: broker.Descriptor{
			OperationID: "platform.plugins.api-access.operations", DomainOperationKey: "read",
			Description: "List the available API access settings for a plugin or the platform.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"key":{"type":"string"}},"required":[],"additionalProperties":false}`),
		},
		Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Key string `json:"key"`
			}
			if contract.Decode(input, &request) != nil || request.Key != "" && !contract.PluginKey(request.Key) {
				return nil, errors.New("invalid_argument")
			}
			domain := agentDomain{host: h}
			var descriptors []broker.Descriptor
			if request.Key == "" {
				descriptors = h.agentPlatformOperations(ctx)
			} else {
				source := domain.binding(request.Key, "")
				if source == nil || source.current(ctx) != nil {
					return nil, storage.ErrForbidden
				}
				descriptors = domain.publicOperations(ctx, request.Key)
			}
			operations := make([]apiAccessOperation, 0, len(descriptors))
			for _, descriptor := range descriptors {
				if request.Key == "" && descriptor.OperationID == workspaceReceiptOperation {
					continue
				}
				safety := "read"
				if descriptor.DomainOperationKey == "write" {
					safety = contract.AgentHighImpact
					if descriptor.Agent != nil {
						safety = descriptor.Agent.Safety
					}
				}
				operations = append(operations, apiAccessOperation{Key: descriptor.OperationKey, Description: descriptor.Description, Safety: safety})
			}
			slices.SortFunc(operations, func(left, right apiAccessOperation) int { return strings.Compare(left.Key, right.Key) })
			return operations, nil
		},
	}
}
