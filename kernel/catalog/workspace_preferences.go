package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) workspacePreferenceDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.preferences", DomainOperationKey: "write",
			Agent:       &contract.AgentOperationPolicy{Safety: contract.AgentRoutine, Outcome: workspaceReceiptOperation},
			Description: "Write the complete workspace preferences with their current revision and context from platform.workspaces.read.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"requestId":{"type":"string"},"context":{"type":"string"},"preferences":{}},"required":["requestId","context","preferences"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				RequestID   string          `json:"requestId"`
				Context     string          `json:"context"`
				Preferences json.RawMessage `json:"preferences"`
			}
			if len(input) > 4096 || contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			var fields map[string]any
			var preferences storage.WorkspacePreferences
			if contract.Decode(request.Preferences, &fields) != nil || len(fields) != 5 || contract.Decode(request.Preferences, &preferences) != nil {
				return nil, errors.New("invalid_argument")
			}
			if _, ok := fields["workspaceSidebarVisible"].(bool); !ok {
				return nil, errors.New("invalid_argument")
			}
			if _, ok := fields["panelHeadersVisible"].(bool); !ok {
				return nil, errors.New("invalid_argument")
			}
			if _, ok := fields["globalThemeKey"].(string); !ok {
				return nil, errors.New("invalid_argument")
			}
			if _, ok := fields["revision"].(json.Number); !ok {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			if request.Context != h.catalogContext {
				return nil, storage.ErrConflict
			}
			return h.root.SetWorkspacePreferences(ctx, h.device, request.RequestID, preferences)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.select", DomainOperationKey: "write",
			Description: "Select the workspace saved for this device using its selection state.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"workspaceId":{"type":"string"},"selectionState":{"type":"string"}},"required":["context","workspaceId","selectionState"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context     string `json:"context"`
				WorkspaceID string `json:"workspaceId"`
				State       string `json:"selectionState"`
			}
			if len(input) > 4096 || contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			if request.Context != h.catalogContext {
				return nil, storage.ErrConflict
			}
			return h.root.SetWorkspaceSelection(ctx, h.device, request.WorkspaceID, request.State)
		}},
	}
}
