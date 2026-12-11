package contract

import (
	"slices"
	"sort"
)

type PluginEntityBinding struct {
	Kind       string   `json:"kind"`
	TypeKey    string   `json:"typeKey,omitempty"`
	Extensions []string `json:"extensions,omitempty"`
}
type PluginEntityOpen struct {
	ViewKey      string `json:"viewKey"`
	OperationKey string `json:"operationKey"`
	Focus        bool   `json:"focus,omitempty"`
}
type PluginEntitySource struct {
	Key               string              `json:"key"`
	Name              map[string]string   `json:"name"`
	Intents           []string            `json:"intents"`
	Binding           PluginEntityBinding `json:"binding"`
	DescribeOperation string              `json:"describeOperation,omitempty"`
	Open              *PluginEntityOpen   `json:"open,omitempty"`
}

func (p *PluginDeclaration) decodeEntities(raw map[string]any) error {
	values := []any{}
	if source, exists := raw["entitySources"]; exists {
		var ok bool
		values, ok = pluginList(source, 8)
		if !ok {
			return ErrPluginDeclaration
		}
	}
	has := func(key string) bool { return slices.Contains(p.RequiredCapabilities, key) }
	if (len(values) != 0) != has("entities.publish") {
		return ErrPluginDeclaration
	}
	seen := map[string]bool{}
	var storage map[string]any
	if p.storage != nil && Decode(p.storage, &storage) != nil {
		return ErrPluginDeclaration
	}
	for _, value := range values {
		item, ok := value.(map[string]any)
		if !ok || !objectFields(item, []string{"key", "name", "intents", "binding"}, []string{"describeOperation", "open"}) {
			return ErrPluginDeclaration
		}
		source := PluginEntitySource{}
		source.Key, ok = item["key"].(string)
		if !ok || !PluginKey(source.Key) || seen[source.Key] {
			return ErrPluginDeclaration
		}
		seen[source.Key] = true
		source.Name, ok = pluginNames(item["name"])
		if !ok {
			return ErrPluginDeclaration
		}
		source.Intents, ok = pluginStrings(item["intents"], 8)
		if !ok || len(source.Intents) == 0 {
			return ErrPluginDeclaration
		}
		for _, intent := range source.Intents {
			if !PluginKey(intent) {
				return ErrPluginDeclaration
			}
		}
		sort.Strings(source.Intents)
		binding, ok := item["binding"].(map[string]any)
		if !ok {
			return ErrPluginDeclaration
		}
		switch binding["kind"] {
		case "files":
			if !objectFields(binding, []string{"kind", "extensions"}, nil) || !has("files.own.read") {
				return ErrPluginDeclaration
			}
			source.Binding.Kind = "files"
			source.Binding.Extensions, ok = pluginStrings(binding["extensions"], 8)
			if !ok || len(source.Binding.Extensions) == 0 {
				return ErrPluginDeclaration
			}
			for _, extension := range source.Binding.Extensions {
				if len(extension) > 16 || !fileExtensionKey(extension) {
					return ErrPluginDeclaration
				}
			}
			sort.Strings(source.Binding.Extensions)
		case "records":
			if !objectFields(binding, []string{"kind", "typeKey"}, nil) || !has("data.own.read") {
				return ErrPluginDeclaration
			}
			source.Binding.Kind = "records"
			source.Binding.TypeKey, ok = binding["typeKey"].(string)
			if !ok || !PluginKey(source.Binding.TypeKey) || len(source.Binding.TypeKey) > 126 {
				return ErrPluginDeclaration
			}
		default:
			return ErrPluginDeclaration
		}
		if describe, exists := item["describeOperation"]; exists {
			source.DescribeOperation, ok = describe.(string)
			op, found := p.Operation(source.DescribeOperation)
			if !ok || !PluginKey(source.DescribeOperation) || !found || op.DomainOperationKey != "read" {
				return ErrPluginDeclaration
			}
		}
		if open, exists := item["open"]; exists {
			entry, ok := open.(map[string]any)
			if !ok || !objectFields(entry, []string{"viewKey", "operationKey"}, []string{"focus"}) {
				return ErrPluginDeclaration
			}
			target := &PluginEntityOpen{}
			target.ViewKey, ok = entry["viewKey"].(string)
			if !ok || !PluginKey(target.ViewKey) {
				return ErrPluginDeclaration
			}
			if focus, present := entry["focus"]; present {
				target.Focus, ok = focus.(bool)
				if !ok {
					return ErrPluginDeclaration
				}
			}
			kind := "write"
			if target.Focus {
				kind = "read"
			}
			target.OperationKey, ok = entry["operationKey"].(string)
			op, found := p.Operation(target.OperationKey)
			if !ok || !found || op.DomainOperationKey != kind || !slices.ContainsFunc(p.Views, func(v PluginView) bool { return v.Key == target.ViewKey && (!target.Focus || v.Kind == "component") }) {
				return ErrPluginDeclaration
			}
			source.Open = target
		}
		p.EntitySources = append(p.EntitySources, source)
	}
	if rawIntents, exists := raw["entitySourceIntents"]; exists {
		var ok bool
		p.EntitySourceIntents, ok = pluginStrings(rawIntents, 16)
		if !ok {
			return ErrPluginDeclaration
		}
		for _, intent := range p.EntitySourceIntents {
			if !PluginKey(intent) {
				return ErrPluginDeclaration
			}
		}
		sort.Strings(p.EntitySourceIntents)
	}
	if (len(p.EntitySourceIntents) != 0) != has("entities.read") {
		return ErrPluginDeclaration
	}
	if storage != nil {
		types, _ := storage["types"].([]any)
		for _, entry := range types {
			typed, _ := entry.(map[string]any)
			if reference, exists := typed["reference"]; exists {
				fields, ok := reference.(map[string]any)
				if !ok {
					return ErrPluginDeclaration
				}
				intent, _ := fields["sourceIntent"].(string)
				if !slices.Contains(p.EntitySourceIntents, intent) || !has("data.own.read") || !has("data.own.write") {
					return ErrPluginDeclaration
				}
			}
		}
	}
	return nil
}

func fileExtensionKey(value string) bool {
	if len(value) < 1 || len(value) > 16 || value[0] < 'a' || value[0] > 'z' {
		return false
	}
	for _, c := range value {
		if c < 'a' || c > 'z' {
			if c < '0' || c > '9' {
				return false
			}
		}
	}
	return true
}

func (p *PluginDeclaration) EntitySource(key string) (PluginEntitySource, bool) {
	for _, source := range p.EntitySources {
		if source.Key == key {
			return source, true
		}
	}
	return PluginEntitySource{}, false
}
