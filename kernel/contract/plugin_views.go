package contract

import "slices"

type PluginBento struct {
	Sizes       []string `json:"sizes"`
	DefaultSize string   `json:"defaultSize"`
}

type PluginSearchSource struct {
	Key             string              `json:"key"`
	ReadOperation   string              `json:"readOperation"`
	EntitySourceKey string              `json:"entitySourceKey"`
	Fields          []string            `json:"fields"`
	Environments    *EnvironmentSupport `json:"environments,omitempty"`
}

func (view *PluginView) decodePlacement(item map[string]any) bool {
	view.Role, _ = item["role"].(string)
	view.IconKey, _ = item["iconKey"].(string)
	hosts, ok := pluginStrings(item["hosts"], 2)
	if !ok || len(hosts) == 0 || !PluginKey(view.IconKey) || len(view.IconKey) > 64 {
		return false
	}
	view.Hosts = hosts
	for _, host := range hosts {
		if host != "desktopCanvas" && !(host == "mobilePage" && view.Role == "primary") && !(host == "mobileBento" && view.Role == "secondary") {
			return false
		}
	}
	target, hasTarget := item["targetViewKey"]
	entity, hasEntity := item["entitySourceKey"]
	bento, hasBento := item["bento"]
	if view.Role == "primary" {
		return !hasTarget && !hasEntity && !hasBento
	}
	view.TargetViewKey, _ = target.(string)
	view.EntitySourceKey, _ = entity.(string)
	if view.Role != "secondary" || !PluginKey(view.TargetViewKey) || hasEntity && !PluginKey(view.EntitySourceKey) || hasBento != slices.Contains(hosts, "mobileBento") {
		return false
	}
	if !hasBento {
		return true
	}
	options, ok := pluginObject(bento, []string{"sizes", "defaultSize"})
	if !ok {
		return false
	}
	sizes, ok := pluginStrings(options["sizes"], 2)
	preferred, _ := options["defaultSize"].(string)
	if !ok || !slices.Contains(sizes, preferred) || slices.ContainsFunc(sizes, func(size string) bool { return size != "S" && size != "W" }) {
		return false
	}
	view.Bento = &PluginBento{Sizes: sizes, DefaultSize: preferred}
	return true
}

func (p *PluginDeclaration) validateViewLinks(raw map[string]any) error {
	search, declared := raw["searchSources"]
	if p.Format != 3 || p.Runtime == "static" {
		if declared {
			return ErrPluginDeclaration
		}
		return nil
	}
	primary := map[string]PluginView{}
	for _, view := range p.Views {
		if view.Role == "primary" {
			primary[view.Key] = view
		}
	}
	if len(p.Views) != 0 && primary[p.DefaultViewKey].Key == "" {
		return ErrPluginDeclaration
	}
	for _, source := range p.EntitySources {
		if source.Open != nil && primary[source.Open.ViewKey].Key == "" {
			return ErrPluginDeclaration
		}
	}
	for _, view := range p.Views {
		if view.Role != "secondary" {
			continue
		}
		target := primary[view.TargetViewKey]
		for _, host := range view.Hosts {
			if host == "mobileBento" {
				host = "mobilePage"
			}
			if !slices.Contains(target.Hosts, host) {
				return ErrPluginDeclaration
			}
		}
		if view.EntitySourceKey != "" {
			source, ok := p.EntitySource(view.EntitySourceKey)
			if !ok || source.Open == nil || source.Open.ViewKey != target.Key {
				return ErrPluginDeclaration
			}
		}
	}
	if !declared {
		return nil
	}
	values, ok := pluginList(search, 16)
	if !ok {
		return ErrPluginDeclaration
	}
	seen := map[string]bool{}
	for _, value := range values {
		item, ok := value.(map[string]any)
		if !ok || !objectFields(item, []string{"key", "readOperation", "entitySourceKey", "fields"}, []string{"environments"}) {
			return ErrPluginDeclaration
		}
		source := PluginSearchSource{}
		source.Key, _ = item["key"].(string)
		source.ReadOperation, _ = item["readOperation"].(string)
		source.EntitySourceKey, _ = item["entitySourceKey"].(string)
		entity, found := p.EntitySource(source.EntitySourceKey)
		operation, exists := p.Operation(source.ReadOperation)
		if !PluginKey(source.Key) || seen[source.Key] || !found || entity.Open == nil || !exists || operation.DomainOperationKey != "read" {
			return ErrPluginDeclaration
		}
		seen[source.Key] = true
		source.Fields, ok = pluginStrings(item["fields"], 2)
		if !ok || len(source.Fields) == 0 || slices.ContainsFunc(source.Fields, func(field string) bool { return field != "title" && field != "body" }) {
			return ErrPluginDeclaration
		}
		if environment, exists := item["environments"]; exists {
			source.Environments, ok = decodeEnvironment(environment)
			if !ok {
				return ErrPluginDeclaration
			}
		}
		p.SearchSources = append(p.SearchSources, source)
	}
	return nil
}
