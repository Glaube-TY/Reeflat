package contract

import (
	"path"
	"slices"
)

const MaxAppearanceResources = 256

func pluginResourceLimit(manifest map[string]any) int {
	if manifest["runtime"] == "static" && manifest["appearance"] != nil {
		return MaxAppearanceResources
	}
	return 128
}

// PluginAppearance contains inert host CSS and semantic image names, never SDK grants.
type PluginAppearance struct {
	Entry     string            `json:"entry"`
	Resources []string          `json:"resources"`
	Icons     map[string]string `json:"icons"`
}

func AppearanceResourceMIME(name string) string {
	switch path.Ext(name) {
	case ".css", ".svg", ".png", ".jpg", ".jpeg", ".webp", ".woff2":
		return WebResourceMIME(name)
	}
	return ""
}
func (p *PluginDeclaration) decodeAppearance(raw, files map[string]any) error {
	value, exists := raw["appearance"]
	if p.Runtime != "static" {
		if exists {
			return ErrPluginDeclaration
		}
		return nil
	}
	if !exists || len(p.Key) > 64 || p.Key == "reeflat-default" || len(p.Operations)+len(p.ProvidedAPIs)+len(p.Dependencies)+len(p.APIDependencies)+len(p.RequiredCapabilities)+len(p.Views)+len(p.Configuration)+len(p.Intervals) != 0 || p.MaxInstances != nil || p.DefaultViewKey != "" || raw["storage"] != nil {
		return ErrPluginDeclaration
	}
	item, ok := pluginObject(value, []string{"entry", "resources", "icons"})
	if !ok {
		return ErrPluginDeclaration
	}
	a := &PluginAppearance{Icons: map[string]string{}}
	a.Resources, ok = pluginStrings(item["resources"], MaxAppearanceResources)
	if !ok || len(a.Resources) == 0 {
		return ErrPluginDeclaration
	}
	// Every resource in a static package must be inert and declared; no hidden script payloads.
	if len(a.Resources) != len(files) {
		return ErrPluginDeclaration
	}
	for _, name := range a.Resources {
		metadata, ok := files[name].(map[string]any)
		if !ok || AppearanceResourceMIME(name) == "" {
			return ErrPluginDeclaration
		}
		size, ok := pluginInteger(metadata["size"])
		if !ok || size > 1024*1024 {
			return ErrPluginDeclaration
		}
	}
	if item["entry"] != nil {
		a.Entry, ok = item["entry"].(string)
		if !ok || path.Ext(a.Entry) != ".css" || !slices.Contains(a.Resources, a.Entry) {
			return ErrPluginDeclaration
		}
	}
	icons, ok := item["icons"].(map[string]any)
	if !ok || len(icons) > MaxAppearanceResources {
		return ErrPluginDeclaration
	}
	for key, value := range icons {
		name, ok := value.(string)
		if !PluginKey(key) || len(key) > 64 || !ok || !slices.Contains(a.Resources, name) || !slices.Contains([]string{".svg", ".png", ".jpg", ".jpeg", ".webp"}, path.Ext(name)) {
			return ErrPluginDeclaration
		}
		a.Icons[key] = name
	}
	if a.Entry == "" && len(a.Icons) == 0 {
		return ErrPluginDeclaration
	}
	p.Appearance = a
	return nil
}

func (d *PluginDeclaration) ExtensionKind() string {
	if d.Appearance == nil {
		return "plugin"
	}
	if d.Appearance.Entry != "" {
		return "theme"
	}
	return "icons"
}
