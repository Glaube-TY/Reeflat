package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) workspaceLayoutDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.layout.read", DomainOperationKey: "read",
			Agent: &contract.AgentOperationPolicy{Safety: "read"}, Description: "Read the layout for a panel in this workspace and device.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"workspaceId":{"type":"string"},"panelId":{"type":"string"}},"required":["workspaceId","panelId"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				WorkspaceID string `json:"workspaceId"`
				PanelID     string `json:"panelId"`
			}
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			return h.root.ReadPanelLayout(ctx, h.device, request.WorkspaceID, request.PanelID)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.layout.batch", DomainOperationKey: "write",
			Description: "Apply a batch of panel geometry changes using each panel's current layout state.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"workspaceId":{"type":"string"},"complete":{"type":"boolean"},"updates":{"type":"array","items":{}}},"required":["context","workspaceId","updates"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context     string                        `json:"context"`
				WorkspaceID string                        `json:"workspaceId"`
				Complete    bool                          `json:"complete"`
				Updates     []storage.PanelGeometryUpdate `json:"updates"`
			}
			if mobileFrontend(ctx) {
				return nil, storage.ErrForbidden
			}
			if len(input) > 65536 || contract.Decode(input, &request) != nil {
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
			return h.root.SetPanelGeometries(ctx, h.device, request.WorkspaceID, request.Complete, request.Updates)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.layout.write", DomainOperationKey: "write",
			Description: "Resize, move, lock or reorder a panel using its current layout state.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"workspaceId":{"type":"string"},"panelId":{"type":"string"},"layoutState":{"type":"string"},"layout":{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"},"width":{"type":"number"},"height":{"type":"number"},"zIndex":{"type":"integer"},"locked":{"type":"boolean"},"viewConfigJson":{"type":"string"}},"required":["x","y","width","height","zIndex","locked","viewConfigJson"],"additionalProperties":false}},"required":["context","workspaceId","panelId","layoutState","layout"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context     string          `json:"context"`
				WorkspaceID string          `json:"workspaceId"`
				PanelID     string          `json:"panelId"`
				State       string          `json:"layoutState"`
				Layout      json.RawMessage `json:"layout"`
			}
			var fields map[string]any
			var layout storage.PanelLayout
			if mobileFrontend(ctx) {
				return nil, storage.ErrForbidden
			}
			if len(input) > 65536 || contract.Decode(input, &request) != nil || contract.Decode(request.Layout, &fields) != nil || len(fields) != 7 || contract.Decode(request.Layout, &layout) != nil {
				return nil, errors.New("invalid_argument")
			}
			for _, key := range []string{"x", "y", "width", "height", "zIndex"} {
				if _, ok := fields[key].(json.Number); !ok {
					return nil, errors.New("invalid_argument")
				}
			}
			if _, ok := fields["locked"].(bool); !ok {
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
			return h.root.SetPanelLayout(ctx, h.device, request.WorkspaceID, request.PanelID, request.State, layout)
		}},
	}
}
