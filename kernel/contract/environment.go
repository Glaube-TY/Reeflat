package contract

import "slices"

// EnvironmentSupport restricts availability; it never grants a capability.
type EnvironmentSupport struct {
	Backends     []string `json:"backends,omitempty"`
	Frontends    []string `json:"frontends,omitempty"`
	Capabilities []string `json:"capabilities,omitempty"`
}

var Backends = []string{"windows", "linux", "darwin", "android", "ios", "harmony", "docker"}
var Frontends = []string{"desktop", "mobile", "browser-desktop", "browser-mobile", "service"}

func decodeEnvironment(value any) (*EnvironmentSupport, bool) {
	if value == nil {
		return nil, false
	}
	raw, ok := value.(map[string]any)
	if !ok || len(raw) == 0 || !objectFields(raw, nil, []string{"backends", "frontends", "capabilities"}) {
		return nil, false
	}
	result := &EnvironmentSupport{}
	for _, field := range []struct {
		key     string
		allowed []string
		to      *[]string
	}{{"backends", Backends, &result.Backends}, {"frontends", Frontends, &result.Frontends}, {"capabilities", nil, &result.Capabilities}} {
		if value, exists := raw[field.key]; exists {
			items, valid := pluginStrings(value, 64)
			if !valid || len(items) == 0 {
				return nil, false
			}
			for _, item := range items {
				if !PluginKey(item) || field.allowed != nil && !slices.Contains(field.allowed, item) {
					return nil, false
				}
			}
			*field.to = items
		}
	}
	return result, true
}

// preservesEnvironment checks the child and its parent together, using only capabilities the old declaration required.
func preservesEnvironment(before, beforeChild, after, afterChild *EnvironmentSupport) bool {
	var required []string
	if before != nil {
		required = before.Capabilities
	}
	if beforeChild != nil {
		required = append(slices.Clone(required), beforeChild.Capabilities...)
	}
	for _, backend := range Backends {
		for _, frontend := range Frontends {
			if before.Supports(backend, frontend, required) && beforeChild.Supports(backend, frontend, required) &&
				(!after.Supports(backend, frontend, required) || !afterChild.Supports(backend, frontend, required)) {
				return false
			}
		}
	}
	return true
}

func (s *EnvironmentSupport) Supports(backend, frontend string, capabilities []string) bool {
	if s == nil {
		return true
	}
	if len(s.Backends) > 0 && !slices.Contains(s.Backends, backend) || len(s.Frontends) > 0 && !slices.Contains(s.Frontends, frontend) {
		return false
	}
	for _, capability := range s.Capabilities {
		if !slices.Contains(capabilities, capability) {
			return false
		}
	}
	return true
}
