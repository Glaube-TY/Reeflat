package contract

import (
	"encoding/json"
	"maps"
	"slices"
	"strings"
)

type HostedCollectionOperation struct {
	CollectionKey string
	Action        string
}

func (p *PluginDeclaration) CollectionSchema(typeKey string) *OperationSchema {
	return p.collections[typeKey]
}

func CollectionTypeKey(key string) bool { return len(key) <= 126 && PluginKey(key) }

func (p *PluginDeclaration) decodeCollections(value any, exported map[string]bool) error {
	collections, ok := pluginList(value, 8)
	if !ok {
		return ErrPluginDeclaration
	}
	if len(collections) == 0 {
		return nil
	}
	if p.Runtime == "static" {
		return ErrPluginDeclaration
	}
	p.collections = make(map[string]*OperationSchema, len(collections))
	for _, value := range collections {
		item, ok := value.(map[string]any)
		if !ok || !objectFields(item, []string{"key", "apiContractKey", "operations", "fields"},
			[]string{"operationPrefix", "description", "transports", "safety", "environments"}) {
			return ErrPluginDeclaration
		}
		key, _ := item["key"].(string)
		apiKey, _ := item["apiContractKey"].(string)
		if !CollectionTypeKey(key) || p.collections[key] != nil || !PluginKey(apiKey) {
			return ErrPluginDeclaration
		}
		prefix := key
		if value, exists := item["operationPrefix"]; exists {
			prefix, _ = value.(string)
		}
		if !PluginKey(prefix) {
			return ErrPluginDeclaration
		}
		description := ""
		if value, exists := item["description"]; exists {
			description, ok = value.(string)
			if !ok || len(description) > 512 {
				return ErrPluginDeclaration
			}
		}
		transports := []string{}
		if value, exists := item["transports"]; exists {
			transports, ok = pluginStrings(value, 3)
			if !ok || slices.ContainsFunc(transports, func(transport string) bool {
				return transport != "http" && transport != "cli" && transport != "mcp"
			}) {
				return ErrPluginDeclaration
			}
		}
		actions, ok := pluginStrings(item["operations"], 6)
		if !ok || len(actions) == 0 {
			return ErrPluginDeclaration
		}
		writes := false
		for _, action := range actions {
			switch action {
			case "list", "get":
				if !slices.Contains(p.RequiredCapabilities, "data.own.read") {
					return ErrPluginDeclaration
				}
			case "create", "update", "delete", "restore":
				if !slices.Contains(p.RequiredCapabilities, "data.own.write") {
					return ErrPluginDeclaration
				}
				writes = true
			default:
				return ErrPluginDeclaration
			}
		}
		if writes {
			actions = append(actions, "outcome")
		}
		safety := map[string]string{"create": AgentRoutine, "update": AgentRoutine, "delete": AgentHighImpact, "restore": AgentRoutine}
		if value, exists := item["safety"]; exists {
			overrides, ok := value.(map[string]any)
			if !ok || len(overrides) > len(safety) {
				return ErrPluginDeclaration
			}
			for action, value := range overrides {
				level, _ := value.(string)
				if safety[action] == "" || !slices.Contains(actions, action) || level != AgentRoutine && level != AgentHighImpact {
					return ErrPluginDeclaration
				}
				safety[action] = level
			}
		}
		var environments *EnvironmentSupport
		if value, exists := item["environments"]; exists {
			environments, ok = decodeEnvironment(value)
			if !ok {
				return ErrPluginDeclaration
			}
		}
		fields, err := DecodeOperationSchema(item["fields"])
		if err != nil || fields.kind != "object" || len(fields.properties) == 0 {
			return ErrPluginDeclaration
		}
		for name := range fields.properties {
			if len(name) > 128 || strings.ContainsRune(name, 0) || slices.Contains([]string{"entityId", "revision", "createdAt", "updatedAt", "deletedAt"}, name) {
				return ErrPluginDeclaration
			}
		}
		p.collections[key] = fields
		apiIndex := slices.IndexFunc(p.ProvidedAPIs, func(api PluginAPI) bool { return api.APIContractKey == apiKey })
		if apiIndex < 0 {
			if len(p.ProvidedAPIs) >= maxPluginAPIContracts {
				return ErrPluginDeclaration
			}
			apiIndex = len(p.ProvidedAPIs)
			p.ProvidedAPIs = append(p.ProvidedAPIs, PluginAPI{APIContractKey: apiKey, Transports: transports})
		} else {
			previous := p.ProvidedAPIs[apiIndex].Transports
			if len(previous) != len(transports) || slices.ContainsFunc(previous, func(transport string) bool { return !slices.Contains(transports, transport) }) {
				return ErrPluginDeclaration
			}
		}
		for _, action := range actions {
			operationKey := prefix + "-" + action
			_, exists := p.Operation(operationKey)
			if !PluginKey(operationKey) || len(p.Operations) >= MaxPluginOperations || exists {
				return ErrPluginDeclaration
			}
			input, err := DecodeOperationSchema(collectionInput(action, item["fields"].(map[string]any)))
			if err != nil {
				return err
			}
			operation := PluginOperation{
				Key: operationKey, DomainOperationKey: "read", Environments: environments, InputSchema: input,
				OutputSchema: &OperationSchema{source: []byte("{}")}, HostedCollection: &HostedCollectionOperation{CollectionKey: key, Action: action},
				Description: action + " " + key + ".",
			}
			if description != "" {
				operation.Description += " " + description
			}
			if level := safety[action]; level != "" {
				operation.DomainOperationKey = "write"
				operation.Agent = &AgentOperationPolicy{Safety: level, Outcome: prefix + "-outcome"}
				if action == "create" {
					operation.Agent.Allocate = []string{"entityId"}
				}
			}
			p.Operations = append(p.Operations, operation)
			p.ProvidedAPIs[apiIndex].Operations = append(p.ProvidedAPIs[apiIndex].Operations, operationKey)
			exported[operationKey] = true
		}
	}
	return nil
}

func collectionObject(properties map[string]any, required ...any) map[string]any {
	if required == nil {
		required = []any{}
	}
	return map[string]any{"type": "object", "properties": properties, "required": required, "additionalProperties": false}
}

func collectionInput(action string, fields map[string]any) map[string]any {
	text := map[string]any{"type": "string"}
	boolean := map[string]any{"type": "boolean"}
	switch action {
	case "list":
		filter := map[string]any{"type": "array", "items": collectionObject(map[string]any{
			"field": text, "op": map[string]any{"type": "string", "enum": []any{"eq", "ne", "contains", "gt", "gte", "lt", "lte"}}, "value": map[string]any{},
		}, "field", "op", "value")}
		return collectionObject(map[string]any{
			"filters": filter, "anyFilters": map[string]any{"type": "array", "items": filter}, "deleted": boolean,
			"limit":  map[string]any{"type": "integer", "minimum": json.Number("1"), "maximum": json.Number("100")},
			"cursor": text, "descending": boolean, "orderBy": text,
		})
	case "get":
		return collectionObject(map[string]any{"entityId": text, "includeDeleted": boolean}, "entityId")
	case "outcome":
		return collectionObject(map[string]any{"requestId": text}, "requestId")
	}
	properties := map[string]any{"requestId": text, "entityId": text}
	if action == "create" {
		properties["values"] = fields
		return collectionObject(properties, "requestId", "entityId", "values")
	}
	properties["expectedRevision"] = map[string]any{"type": "integer", "minimum": json.Number("1")}
	if action != "update" {
		return collectionObject(properties, "requestId", "entityId", "expectedRevision")
	}
	patch := maps.Clone(fields)
	patch["required"] = []any{}
	delete(patch, "oneOf")
	properties["values"], properties["replace"] = patch, boolean
	input := collectionObject(properties, "requestId", "entityId", "expectedRevision", "values")
	input["oneOf"] = []any{
		map[string]any{"properties": map[string]any{"replace": map[string]any{"type": "boolean", "enum": []any{false}}}},
		map[string]any{"properties": map[string]any{"replace": map[string]any{"type": "boolean", "enum": []any{true}}, "values": fields}, "required": []any{"replace"}},
	}
	return input
}

func (p *PluginDeclaration) preservesCollection(previous *PluginDeclaration, next, before PluginOperation) bool {
	earlier, current := before.HostedCollection, next.HostedCollection
	if earlier == nil || current == nil {
		return earlier == current
	}
	if before.Agent != nil && before.Agent.Safety == AgentHighImpact && (next.Agent == nil || next.Agent.Safety != AgentHighImpact) {
		return false
	}
	return current.CollectionKey == earlier.CollectionKey && current.Action == earlier.Action &&
		p.CollectionSchema(current.CollectionKey).includes(previous.CollectionSchema(earlier.CollectionKey))
}
