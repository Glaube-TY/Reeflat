package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type pluginBindingKey struct{}
type pluginStackKey struct{}
type apiDiscoveryRequest struct {
	Provider string `json:"provider"`
	Contract string `json:"apiContractKey"`
}
type apiInvocationRequest struct {
	Provider  string          `json:"provider"`
	Contract  string          `json:"apiContractKey"`
	Operation string          `json:"operationId"`
	Input     json.RawMessage `json:"input"`
}

func (b *binding) apiGrant(provider, api, effect string) bool {
	if provider == b.record.Key() {
		for _, provided := range b.declaration.ProvidedAPIs {
			if provided.APIContractKey == api {
				return true
			}
		}
	}
	for _, dependency := range b.declaration.APIDependencies {
		if dependency.Provider == provider && dependency.APIContractKey == api && (effect == "" || dependency.OperationKey == effect) {
			return true
		}
	}
	return false
}
func (h *Host) apiBinding(ctx context.Context, providerKey, apiKey string) (*binding, *binding, *broker.Broker, error) {
	source, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if source == nil || source.host != h {
		return nil, nil, nil, storage.ErrForbidden
	}
	if !contract.PluginKey(providerKey) || !contract.PluginKey(apiKey) {
		return nil, nil, nil, errors.New("invalid_argument")
	}
	if err := source.current(ctx); err != nil {
		return nil, nil, nil, err
	}
	if !source.apiGrant(providerKey, apiKey, "") {
		return nil, nil, nil, storage.ErrForbidden
	}
	h.mu.Lock()
	provider := h.bindings[providerKey]
	h.mu.Unlock()
	if provider == nil || provider.current(ctx) != nil || !providedEffect(provider.declaration, apiKey, "") {
		return nil, nil, nil, runner.ErrUnavailable
	}
	scoped := h.directory.Bind(source.session, func(d broker.Descriptor) bool {
		return d.Provider == providerKey && d.APIContractKey == apiKey && source.apiGrant(providerKey, apiKey, d.DomainOperationKey) && agent.AllowsDelegatedAPI(ctx, providerKey, provider.record.ID(), d.OperationKey, d.DomainOperationKey) && provider.current(ctx) == nil
	})
	return source, provider, scoped, nil
}
func apiReceipt(source, provider *binding, value any, write bool) broker.CallEffect {
	return broker.CallEffect{Value: value, MayWrite: write, Current: func(ctx context.Context) error { return errors.Join(source.current(ctx), provider.current(ctx)) }}
}
func (h *Host) apiDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "api.discover", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args apiDiscoveryRequest
			if len(input) > 16*1024-512 {
				return nil, storage.ErrBodyTooLarge
			}
			if err := contract.Decode(input, &args); err != nil {
				return nil, errors.New("invalid_argument")
			}
			source, provider, api, err := h.apiBinding(ctx, args.Provider, args.Contract)
			if err != nil {
				return nil, err
			}
			operations := api.Discover(ctx)
			if err := source.current(ctx); err != nil {
				return nil, err
			}
			document := pluginAPIDocument(args.Provider, args.Contract, operations)
			if slices.Contains(provider.declaration.RequiredCapabilities, "api.changes.publish") {
				watchable := []string{}
				for _, op := range operations {
					if op.DomainOperationKey == "read" {
						watchable = append(watchable, op.OperationID)
					}
				}
				document["watchableOperations"] = watchable
			}
			return apiReceipt(source, provider, document, false), nil
		}},
		// The delegate enforces the actual target's effect; CallEffect protects late write receipts.
		{Descriptor: broker.Descriptor{OperationID: "api.invoke", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args apiInvocationRequest
			if len(input) > 16*1024-512 {
				return nil, storage.ErrBodyTooLarge
			}
			if err := contract.Decode(input, &args); err != nil || !contract.OperationID(args.Operation) || len(args.Input) == 0 {
				return nil, errors.New("invalid_argument")
			}
			source, provider, api, err := h.apiBinding(ctx, args.Provider, args.Contract)
			if err != nil {
				return nil, err
			}
			// Lookup remains in the same permission-filtered Directory; operation IDs grant no access.
			var target *broker.Descriptor
			for _, descriptor := range api.Discover(ctx) {
				if descriptor.OperationID == args.Operation {
					copy := descriptor
					target = &copy
					break
				}
			}
			if target == nil {
				if provider.current(ctx) != nil {
					return nil, runner.ErrUnavailable
				}
				return nil, storage.ErrForbidden
			}
			result, err := api.Invoke(ctx, args.Operation, args.Input)
			return apiReceipt(source, provider, result, target.DomainOperationKey == "write"), err
		}},
	}
}
func pluginAPIDocument(provider, api string, operations []broker.Descriptor) map[string]any {
	paths, schemas := map[string]any{}, map[string]any{}
	for _, operation := range operations {
		inputName := "Plugin_" + provider + "_" + operation.OperationKey + "_Input"
		resultName := "Plugin_" + provider + "_" + operation.OperationKey + "_Result"
		schemas[inputName] = map[string]any{"type": "object", "required": []string{"input"}, "properties": map[string]any{"input": json.RawMessage(operation.InputSchema)}, "additionalProperties": false}
		schemas[resultName] = json.RawMessage(operation.OutputSchema)
		paths["/plugins/"+provider+"/"+operation.OperationKey] = map[string]any{"post": map[string]any{
			"operationId": operation.OperationID, "x-reeflat-domain-operation": operation.DomainOperationKey, "tags": []string{provider}, "summary": operation.OperationKey,
			"requestBody": map[string]any{"required": true, "content": map[string]any{"application/json": map[string]any{"schema": map[string]any{"$ref": "#/components/schemas/" + inputName}}}},
			"responses":   map[string]any{"200": map[string]any{"description": "Successful response", "content": map[string]any{"application/json": map[string]any{"schema": map[string]any{"$ref": "#/components/schemas/" + resultName}}}}},
		}}
	}
	return map[string]any{"moduleKey": provider, "domainKey": provider, "apiContractKey": api, "watchableOperations": []string{}, "api": map[string]any{
		"openapi": "3.1.0", "info": map[string]any{"title": "Reeflat Application API", "version": "1.0.0"}, "tags": []any{map[string]any{"name": provider}}, "paths": paths, "components": map[string]any{"schemas": schemas},
	}}
}
