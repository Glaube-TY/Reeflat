package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) workspaceDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.read", DomainOperationKey: "read",
			Agent: &contract.AgentOperationPolicy{Safety: "read"}, Description: "Read workspace and panel IDs, names, preferences, context and CAS state.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{},"required":[],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var empty struct{}
			if contract.Decode(input, &empty) != nil {
				return nil, errors.New("invalid_argument")
			}
			workbench, err := h.root.ReadWorkbench(ctx)
			if err != nil {
				return nil, err
			}
			selection, err := h.root.ReadWorkspaceSelection(ctx, h.device)
			if err != nil {
				return nil, err
			}
			if selection.ActiveWorkspaceID != nil {
				visible := false
				for _, workspace := range workbench.Workspaces {
					visible = visible || workspace.ID == *selection.ActiveWorkspaceID
				}
				if !visible {
					selection.ActiveWorkspaceID = nil
				}
			}
			icons, err := h.root.ReadIconSettings(ctx, h.device)
			if err != nil {
				return nil, err
			}
			return struct {
				Icons storage.IconSettings `json:"icons"`
				storage.Workbench
				storage.WorkspaceSelection
				Context string `json:"context"`
			}{icons, workbench, selection, h.catalogContext}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.panels", DomainOperationKey: "read",
			Agent:        &contract.AgentOperationPolicy{Safety: "read"},
			Description:  "List panel references for an authorized plugin operation that takes a panel. Pass an item as panel. Use nextOffset to continue. A panel reference does not grant folder access.",
			InputSchema:  json.RawMessage(`{"type":"object","properties":{"pluginKey":{"type":"string"},"operation":{"type":"string","description":"Operation key from the plugin catalog, for example browse."},"offset":{"type":"integer","minimum":0}},"required":["pluginKey","operation"],"additionalProperties":false}`),
			OutputSchema: json.RawMessage(`{"type":"object","properties":{"items":{"type":"array","items":{"type":"object","properties":{"workspaceId":{"type":"string"},"panelId":{"type":"string"},"viewKey":{"type":"string"}},"required":["workspaceId","panelId","viewKey"],"additionalProperties":false}},"nextOffset":{"type":["integer","null"]}},"required":["items","nextOffset"]}`)}, Call: h.workspacePanelReferences},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.icons", DomainOperationKey: "write",
			Description: "Select an installed icon pack using workspace context and icon settings state.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string"},"key":{"type":"string"},"state":{"type":"string"}},"required":["context","key","state"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context string `json:"context"`
				Key     string `json:"key"`
				State   string `json:"state"`
			}
			if contract.Decode(input, &request) != nil {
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
			if request.Key != "reeflat-default" {
				record, err := h.selected(ctx, request.Key)
				if err != nil {
					return nil, err
				}
				if record == nil || !record.Installed() || !record.Enabled() {
					return nil, storage.ErrConflict
				}
				declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
				if err != nil {
					return nil, err
				}
				if declaration.ExtensionKind() != "icons" {
					return nil, errors.New("invalid_argument")
				}
				h.mu.Lock()
				binding := h.bindings[request.Key]
				h.mu.Unlock()
				if binding == nil || binding.current(ctx) != nil {
					return nil, storage.ErrConflict
				}
			}
			return h.root.SetIconSettings(ctx, h.device, request.Key, request.State)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.workspaces.change", DomainOperationKey: "write",
			Agent:       &contract.AgentOperationPolicy{Safety: contract.AgentHighImpact, Outcome: workspaceReceiptOperation},
			Description: "Create, rename, reorder or remove workspaces and add, remove or clear their panels. Use the context and state from platform.workspaces.read.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"requestId":{"type":"string"},"context":{"type":"string"},"state":{"type":"string"},"action":{"type":"string"},"workspaceId":{"type":"string"},"panelId":{"type":"string"},"moduleKey":{"type":"string"},"viewKey":{"type":"string"},"name":{"type":"string"},"order":{"type":"array","items":{"type":"string"}}},"required":["requestId","context","state","action"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				storage.WorkspaceChange
				Context string `json:"context"`
			}
			if len(input) > 16384 || contract.Decode(input, &request) != nil {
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
			if request.Action == "createPanel" {
				if mobileFrontend(ctx) {
					return nil, storage.ErrForbidden
				}
				h.mu.Lock()
				binding := h.bindings[request.ModuleKey]
				h.mu.Unlock()
				if binding == nil || binding.current(ctx) != nil {
					return nil, storage.ErrForbidden
				}
			}
			result, err := h.root.ChangeWorkspace(ctx, h.device, request.WorkspaceChange)
			if err == nil && (request.Action == "remove" || request.Action == "removePanel" || request.Action == "clearPanels") {
				h.closeWorkspaceViews(ctx, request.WorkspaceChange)
			}
			return result, err
		}},
	}
}
func (h *Host) workspacePanelReferences(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		PluginKey string `json:"pluginKey"`
		Operation string `json:"operation"`
		Offset    int    `json:"offset"`
	}
	if contract.Decode(input, &request) != nil || !contract.PluginKey(request.PluginKey) || !contract.PluginKey(request.Operation) || request.Offset < 0 {
		return nil, errors.New("invalid_argument")
	}
	h.mu.Lock()
	source := h.bindings[request.PluginKey]
	h.mu.Unlock()
	if source == nil || !h.pluginAPIAllowed(source.record.ID(), request.Operation) {
		return nil, storage.ErrForbidden
	}
	operationID := request.PluginKey + "/" + request.Operation
	operations := h.directory.Bind(nil, func(descriptor broker.Descriptor) bool {
		return descriptor.OperationID == operationID && descriptor.Provider == request.PluginKey && descriptor.APIContractKey != ""
	}).Discover(ctx)
	if len(operations) != 1 {
		return nil, errors.New("capability_unavailable")
	}
	var schema struct {
		Properties map[string]json.RawMessage
	}
	if json.Unmarshal(operations[0].InputSchema, &schema) != nil || schema.Properties["panel"] == nil {
		return nil, errors.New("invalid_argument")
	}
	workbench, err := h.root.ReadWorkbench(ctx)
	if err != nil {
		return nil, err
	}
	views := make(map[string]struct{}, len(source.declaration.Views))
	for _, view := range source.declaration.Views {
		views[view.Key] = struct{}{}
	}
	type panelReference struct {
		WorkspaceID string `json:"workspaceId"`
		PanelID     string `json:"panelId"`
		ViewKey     string `json:"viewKey"`
	}
	result := struct {
		Items      []panelReference `json:"items"`
		NextOffset *int             `json:"nextOffset"`
	}{Items: []panelReference{}}
	matchIndex := 0
	for _, panel := range workbench.Panels {
		_, declared := views[panel.ViewKey]
		if panel.ModuleKey != request.PluginKey || !declared {
			continue
		}
		if matchIndex >= request.Offset {
			if len(result.Items) == 20 {
				result.NextOffset = &matchIndex
				break
			}
			result.Items = append(result.Items, panelReference{panel.WorkspaceID, panel.PanelID, panel.ViewKey})
		}
		matchIndex++
	}
	if err := source.current(ctx); err != nil {
		return nil, err
	}
	if !h.pluginAPIAllowed(source.record.ID(), request.Operation) {
		return nil, storage.ErrForbidden
	}
	return result, nil
}

func (h *Host) closeWorkspaceViews(ctx context.Context, request storage.WorkspaceChange) {
	h.background.mu.Lock()
	leases := []*ViewLease{}
	for _, lease := range h.background.views {
		identity := lease.surface.identity
		if identity.WorkspaceID == request.WorkspaceID && (request.PanelID == "" || identity.PanelID == request.PanelID) {
			leases = append(leases, lease)
		}
	}
	h.background.mu.Unlock()
	for _, lease := range leases {
		// A replay of clear can arrive after new panels were added.
		if request.Action == "clearPanels" && !errors.Is(h.root.RequireWorkspacePanel(ctx, lease.surface.source.record.Key(), lease.surface.identity), storage.ErrForbidden) {
			continue
		}
		lease.Close()
	}
}
