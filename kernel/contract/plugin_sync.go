package contract

import (
	"regexp"
	"slices"
)

type SyncDependency struct {
	Name      string   `json:"name"`
	Type      string   `json:"type"`
	Operation string   `json:"operation"`
	Fields    []string `json:"fields"`
	Write     bool     `json:"write"`
}

var dependencyField = regexp.MustCompile("^[a-z][a-zA-Z0-9]{0,63}$")

func (p *PluginDeclaration) decodeSyncDependencies(value, storage any) error {
	entries, ok := pluginList(value, 64)
	if !ok || p.Runtime == "static" || p.Format != 2 {
		return ErrPluginDeclaration
	}
	if len(entries) == 0 {
		return nil
	}
	plan, _ := storage.(map[string]any)
	types, ok := pluginList(plan["types"], 16)
	if !ok || !slices.Contains(p.RequiredCapabilities, "data.own.write") {
		return ErrPluginDeclaration
	}
	entities := map[string]map[string]any{}
	for _, item := range types {
		entity, _ := item.(map[string]any)
		key, _ := entity["key"].(string)
		if _, exists := entities[key]; exists || !PluginKey(key) {
			return ErrPluginDeclaration
		}
		entities[key] = entity
	}
	seen := map[[3]string]bool{}
	signatures := map[string][]string{}
	for _, entry := range entries {
		item, valid := pluginObject(entry, []string{"name", "type", "operation", "fields", "write"})
		name, _ := item["name"].(string)
		kind, _ := item["type"].(string)
		operation, _ := item["operation"].(string)
		fields, fieldsOK := pluginStrings(item["fields"], 8)
		write, writeOK := item["write"].(bool)
		identity := [3]string{name, kind, operation}
		entity, declared := entities[kind]
		if !valid || !PluginKey(name) || len(name) > 64 || !declared || p.CollectionSchema(kind) != nil ||
			!fieldsOK || !writeOK || seen[identity] || operation != "upsert" && operation != "delete" && operation != "restore" {
			return ErrPluginDeclaration
		}
		attributes, _ := entity["fields"].(map[string]any)
		signature := make([]string, 0, len(fields))
		for _, field := range fields {
			attribute, _ := attributes[field].(map[string]any)
			scalar, _ := attribute["type"].(string)
			if !dependencyField.MatchString(field) {
				return ErrPluginDeclaration
			}
			if field == entity["idKey"] {
				signature = append(signature, "reference:"+kind)
				continue
			}
			switch scalar {
			case "text", "integer", "boolean", "timestamp":
				signature = append(signature, scalar)
			case "reference":
				target, _ := attribute["targetType"].(string)
				if entities[target] == nil {
					return ErrPluginDeclaration
				}
				signature = append(signature, "reference:"+target)
			default:
				return ErrPluginDeclaration
			}
		}
		if previous, exists := signatures[name]; exists && !slices.Equal(previous, signature) {
			return ErrPluginDeclaration
		}
		seen[identity] = true
		signatures[name] = signature
		p.SyncDependencies = append(p.SyncDependencies, SyncDependency{Name: name, Type: kind, Operation: operation, Fields: fields, Write: write})
	}
	return nil
}
