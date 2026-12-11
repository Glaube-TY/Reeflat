package catalog

import (
	"context"
	"encoding/json"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type notificationAgentKey struct{}

const workspaceReceiptOperation = "platform.workspaces.outcome"
const contextInputSchema = `{"type":"object","properties":{"context":{"type":"string"}},"required":["context"],"additionalProperties":false}`

func platformApproval(operation string) *contract.AgentOperationPolicy {
	switch operation {
	case "identity.allocate", "system.environment", "platform.settings.shared.read", "platform.ui.mobile.read", "platform.ui.sidebars.read",
		"platform.plugins.list", "platform.plugins.inspect", "platform.plugins.configuration.read",
		"platform.notifications.settings", "platform.notifications.list", "platform.notifications.conflicts", "platform.backup.list", "platform.sync.connection.read", "platform.sync.devices.list":
		return &contract.AgentOperationPolicy{Safety: "read"}
	case "platform.workspaces.select", "platform.workspaces.icons", "platform.workspaces.layout.write", "platform.workspaces.layout.batch",
		"platform.ui.mobile.write", "platform.ui.sidebars.write", "platform.notifications.dismiss":
		return &contract.AgentOperationPolicy{Safety: contract.AgentRoutine, UseResult: true}
	case "platform.settings.shared.change", "platform.plugins.configuration.write", "platform.plugins.install", "platform.plugins.enable",
		"platform.plugins.uninstall", "platform.backup.create", "platform.backup.restore", "platform.sync.connection.write":
		return &contract.AgentOperationPolicy{Safety: contract.AgentHighImpact, UseResult: true}
	default:
		return nil
	}
}

func (h *Host) agentPlatformOperations(ctx context.Context) []broker.Descriptor {
	operations := h.directory.Bind(nil, func(descriptor broker.Descriptor) bool {
		return descriptor.Provider == "" && (descriptor.Agent != nil || descriptor.OperationID == workspaceReceiptOperation)
	}).Discover(broker.WithTransport(ctx, ""))
	for index := range operations {
		operations[index].OperationKey = operations[index].OperationID
	}
	return operations
}

func (h *Host) authorizedAgentPlatformOperations(ctx context.Context) []broker.Descriptor {
	operations := h.agentPlatformOperations(ctx)
	return slices.DeleteFunc(operations, func(descriptor broker.Descriptor) bool {
		return descriptor.OperationID != workspaceReceiptOperation && !h.pluginAPIAllowed("", descriptor.OperationID)
	})
}

func (h *Host) invokeAgentPlatform(ctx context.Context, operation string, input any) (any, error) {
	scope := operation
	receipt := operation == workspaceReceiptOperation
	if receipt {
		scope = agent.ReceiptAction(ctx)
		if scope != "platform.workspaces.change" && scope != "platform.workspaces.preferences" {
			return nil, storage.ErrForbidden
		}
		args, ok := input.(map[string]any)
		if !ok {
			return nil, storage.ErrForbidden
		}
		input = map[string]any{"context": h.catalogContext, "requestId": args["requestId"]}
	}
	if !h.pluginAPIAllowed("", scope) {
		return nil, storage.ErrForbidden
	}
	descriptors := h.agentPlatformOperations(ctx)
	index := slices.IndexFunc(descriptors, func(descriptor broker.Descriptor) bool { return descriptor.OperationID == operation })
	if index < 0 {
		return nil, storage.ErrForbidden
	}
	authorized := h.directory.Bind(nil, func(descriptor broker.Descriptor) bool {
		return descriptor.Provider == "" && descriptor.OperationID == operation && h.pluginAPIAllowed("", scope)
	})
	body, err := json.Marshal(input)
	if err != nil {
		return nil, err
	}
	if strings.HasPrefix(operation, "platform.notifications.") {
		ctx = context.WithValue(ctx, notificationAgentKey{}, true)
	}
	result, err := authorized.Invoke(broker.WithTransport(ctx, ""), operation, body)
	if err == nil && !h.pluginAPIAllowed("", scope) {
		if descriptors[index].DomainOperationKey == "write" {
			return nil, storage.ErrUnknown
		}
		return nil, storage.ErrForbidden
	}
	return result, err
}
