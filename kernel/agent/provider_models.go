package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"unicode"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const providerModelLimit = 512
const modelCatalogBytes = 1 << 20
const defaultContextWindow = 128000
const maxContextWindow = 1 << 24

var modelCatalogUnavailable = errors.New("capability_unavailable")

type ModelOption struct {
	ID                    string   `json:"id"`
	Name                  string   `json:"name,omitempty"`
	Efforts               []string `json:"efforts"`
	EffortsConfigured     bool     `json:"effortsConfigured,omitempty"`
	ContextWindow         int      `json:"contextWindow,omitempty"`
	ContextWindowSource   string   `json:"contextWindowSource,omitempty"`
	ContextWindowOverride *int     `json:"contextWindowOverride,omitempty"`
	RemoteContextWindow   int      `json:"remoteContextWindow,omitempty"`
}

type modelContextCatalog struct {
	revision int64
	windows  map[string]int
}

func (s *Service) withModelContextCatalog(provider Model) Model {
	if cached, found := s.modelContextCatalogs.Load(provider.ID); found {
		catalog := cached.(modelContextCatalog)
		if catalog.revision == provider.Revision {
			provider.remoteContextWindows = catalog.windows
		}
	}
	return provider
}

func catalogContextWindow(fields ...json.RawMessage) int {
	window := 0
	for _, field := range fields {
		var size int
		if json.Unmarshal(field, &size) != nil {
			var encoded string
			if json.Unmarshal(field, &encoded) != nil {
				continue
			}
			parsed, err := strconv.Atoi(encoded)
			if err != nil {
				continue
			}
			size = parsed
		}
		if size > 0 && size <= maxContextWindow && (window == 0 || size < window) {
			window = size
		}
	}
	return window
}

func publicModelOption(entry ModelOption, remoteWindows map[string]int) ModelOption {
	remoteWindow := entry.RemoteContextWindow
	if current, found := remoteWindows[entry.ID]; found {
		remoteWindow = current
	}
	entry.RemoteContextWindow = 0
	switch {
	case entry.ContextWindowOverride != nil && *entry.ContextWindowOverride > 0 && *entry.ContextWindowOverride <= maxContextWindow:
		entry.ContextWindow, entry.ContextWindowSource = *entry.ContextWindowOverride, "override"
	case remoteWindow > 0 && remoteWindow <= maxContextWindow:
		entry.ContextWindow, entry.ContextWindowSource = remoteWindow, "remote"
	default:
		if window := builtInContextWindow(entry.ID); window > 0 {
			entry.ContextWindow, entry.ContextWindowSource = window, "built-in"
		} else {
			entry.ContextWindow, entry.ContextWindowSource = defaultContextWindow, "default"
		}
	}
	return entry
}

type ModelChoice struct {
	ModelOption
	Selected bool `json:"selected"`
}

type ModelSelection struct {
	ProviderID      string `json:"providerId"`
	ModelID         string `json:"modelId"`
	ReasoningEffort string `json:"reasoningEffort,omitempty"`
}

type ModelTest struct {
	ID              string `json:"id"`
	ModelID         string `json:"modelId,omitempty"`
	ReasoningEffort string `json:"reasoningEffort,omitempty"`
}

func validRemoteModelID(value string) bool {
	return value != "" && len(value) <= 240 && !strings.ContainsFunc(value, func(character rune) bool {
		return unicode.IsSpace(character) || unicode.IsControl(character)
	})
}

func providerHost(provider Model) string {
	address, _ := url.Parse(provider.BaseURL)
	if address == nil {
		return ""
	}
	return strings.ToLower(address.Hostname())
}

func modelFamily(id, family string) bool {
	return id == family || strings.HasPrefix(id, family+"-20")
}

func supportedModelEfforts(requested []string) []string {
	if requested == nil {
		return nil
	}
	supported := make([]string, 0, 7)
	for _, effort := range []string{"none", "minimal", "low", "medium", "high", "xhigh", "max"} {
		if slices.Contains(requested, effort) {
			supported = append(supported, effort)
		}
	}
	return supported
}

func modelEfforts(entry ModelOption, declaredReasoning bool) []string {
	if entry.EffortsConfigured || entry.Efforts != nil {
		return entry.Efforts
	}
	id := strings.ToLower(entry.ID)
	id = id[strings.LastIndexByte(id, '/')+1:]
	switch {
	case modelFamily(id, "gpt-6-luna"), modelFamily(id, "gpt-6-sol"), modelFamily(id, "gpt-6.1-terra"):
		return []string{"none", "low", "medium", "high", "xhigh", "max"}
	case strings.HasPrefix(id, "gpt-6"):
		return []string{"low", "medium", "high", "xhigh", "max"}
	case strings.HasPrefix(id, "gpt-5.4"), strings.HasPrefix(id, "gpt-5.5"):
		return []string{"none", "low", "medium", "high", "xhigh"}
	case strings.HasPrefix(id, "deepseek-v4"), id == "deepseek-flash":
		return []string{"none", "low", "high", "max"}
	case strings.HasPrefix(id, "gemini-2.5"), strings.HasPrefix(id, "gemini-3"):
		return []string{"none", "low", "medium", "high"}
	case strings.HasPrefix(id, "claude-") && (declaredReasoning || strings.HasPrefix(id, "claude-3.7") || strings.HasPrefix(id, "claude-3-7") || strings.Contains(id, "-4")):
		return []string{"low", "medium", "high", "max"}
	case strings.HasPrefix(id, "o1"), strings.HasPrefix(id, "o3"), strings.HasPrefix(id, "o4"), id == "deepseek-reasoner", declaredReasoning:
		return []string{"low", "medium", "high"}
	}
	return nil
}

func conversationModel(provider Model, id string, modalities []string) bool {
	if len(modalities) != 0 && !slices.Contains(modalities, "text") {
		return false
	}
	if providerHost(provider) != "api.openai.com" {
		return true
	}
	for _, specialized := range []string{"-audio", "-realtime", "-transcribe", "-tts", "-instruct", "-search-preview", "-deep-research", "-cyber"} {
		if strings.Contains(id, specialized) {
			return false
		}
	}
	return strings.HasPrefix(id, "gpt-") && !strings.HasPrefix(id, "gpt-image") ||
		strings.HasPrefix(id, "chatgpt-") || strings.HasPrefix(id, "ft:") ||
		(len(id) > 1 && id[0] == 'o' && id[1] >= '1' && id[1] <= '9')
}

func publicProvider(provider Model) Model {
	provider.ProxyMode = effectiveProxyMode(provider)
	provider.Models = slices.Clone(provider.Models)
	if provider.ModelID != "" && !slices.ContainsFunc(provider.Models, func(entry ModelOption) bool { return entry.ID == provider.ModelID }) {
		provider.Models = append(provider.Models, ModelOption{ID: provider.ModelID})
	}
	for index, entry := range provider.Models {
		entry.Efforts = modelEfforts(entry, false)
		provider.Models[index] = publicModelOption(entry, provider.remoteContextWindows)
	}
	provider.remoteContextWindows = nil
	return provider
}

func chooseModel(provider Model, selection ModelSelection) (ModelSelection, ModelOption, error) {
	provider = publicProvider(provider)
	if selection.ProviderID != "" && selection.ProviderID != provider.ID {
		return ModelSelection{}, ModelOption{}, invalid
	}
	selection.ProviderID = provider.ID
	if selection.ModelID == "" {
		selection.ModelID = provider.ModelID
		if selection.ModelID == "" && len(provider.Models) != 0 {
			selection.ModelID = provider.Models[0].ID
		}
	}
	for _, entry := range provider.Models {
		if entry.ID == selection.ModelID && (selection.ReasoningEffort == "" || slices.Contains(entry.Efforts, selection.ReasoningEffort)) {
			return selection, entry, nil
		}
	}
	return ModelSelection{}, ModelOption{}, invalid
}

func (s *Service) RefreshModels(ctx context.Context, change ModelRevision) (Model, error) {
	provider, err := s.modelRecord(ctx, change.ID)
	if err != nil {
		return Model{}, err
	}
	if provider.Model.Revision != change.Revision {
		return Model{}, storage.ErrConflict
	}
	client, key, err := s.providerConnection(ctx, provider)
	if err != nil {
		return Model{}, err
	}
	if client.Transport != nil {
		defer client.CloseIdleConnections()
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, provider.Model.BaseURL+"/models", nil)
	if err != nil {
		return Model{}, modelCatalogUnavailable
	}
	if key != "" {
		request.Header.Set("Authorization", "Bearer "+key)
	}
	request.Header.Set("Accept", "application/json")
	response, err := client.Do(request)
	if err != nil {
		return Model{}, modelCatalogUnavailable
	}
	defer response.Body.Close()
	if response.StatusCode == http.StatusUnauthorized || response.StatusCode == http.StatusForbidden {
		return Model{}, storage.ErrForbidden
	}
	if response.StatusCode != http.StatusOK {
		return Model{}, modelCatalogUnavailable
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, modelCatalogBytes+1))
	if err != nil || len(body) > modelCatalogBytes {
		return Model{}, modelCatalogUnavailable
	}
	var catalog struct {
		Models []struct {
			ID                    string          `json:"id"`
			Name                  string          `json:"name"`
			OutputModalities      []string        `json:"output_modalities"`
			ReasoningEffortLevels []string        `json:"reasoning_effort_levels"`
			SupportedParameters   []string        `json:"supported_parameters"`
			ContextLength         json.RawMessage `json:"context_length"`
			ContextWindow         json.RawMessage `json:"context_window"`
			MaxContextLength      json.RawMessage `json:"max_context_length"`
			MaxInputTokens        json.RawMessage `json:"max_input_tokens"`
			TopProvider           json.RawMessage `json:"top_provider"`
			Effort                struct {
				Supported []string `json:"supported_levels"`
			} `json:"effort"`
			Capabilities struct {
				Reasoning             json.RawMessage `json:"reasoning"`
				ReasoningEffortLevels []string        `json:"reasoning_effort_levels"`
			} `json:"capabilities"`
		} `json:"data"`
	}
	if json.NewDecoder(bytes.NewReader(body)).Decode(&catalog) != nil || catalog.Models == nil {
		return Model{}, modelCatalogUnavailable
	}
	models := make([]ModelOption, 0, min(len(catalog.Models), providerModelLimit))
	seen := make(map[string]bool)
	windows := make(map[string]int)
	for _, entry := range catalog.Models {
		if !validRemoteModelID(entry.ID) || seen[entry.ID] || key != "" && strings.Contains(entry.ID, key) ||
			!conversationModel(provider.Model, entry.ID, entry.OutputModalities) {
			continue
		}
		name := strings.Join(strings.Fields(entry.Name), " ")
		if key != "" && (strings.Contains(entry.Name, key) || strings.Contains(name, key)) {
			name = ""
		}
		name = clip(name, 160)
		var efforts []string
		for _, levels := range [][]string{entry.Effort.Supported, entry.ReasoningEffortLevels, entry.Capabilities.ReasoningEffortLevels} {
			if levels != nil {
				efforts = supportedModelEfforts(levels)
				break
			}
		}
		reasoning := bytes.Equal(entry.Capabilities.Reasoning, []byte("true")) || bytes.HasPrefix(entry.Capabilities.Reasoning, []byte("{")) || slices.Contains(entry.SupportedParameters, "reasoning")
		option := ModelOption{ID: entry.ID, Name: name, Efforts: efforts}
		option.Efforts = modelEfforts(option, reasoning)
		var topProvider struct {
			ContextLength  json.RawMessage `json:"context_length"`
			MaxInputTokens json.RawMessage `json:"max_input_tokens"`
		}
		_ = json.Unmarshal(entry.TopProvider, &topProvider)
		windows[entry.ID] = catalogContextWindow(entry.ContextLength, entry.ContextWindow, entry.MaxContextLength, entry.MaxInputTokens, topProvider.ContextLength, topProvider.MaxInputTokens)
		models = append(models, option)
		seen[entry.ID] = true
		if len(models) == providerModelLimit {
			break
		}
	}
	slices.SortFunc(models, func(left, right ModelOption) int { return strings.Compare(left.ID, right.ID) })
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current, err := s.modelRecord(ctx, change.ID)
	if err != nil {
		return Model{}, err
	}
	if current.Model.Revision != change.Revision {
		return Model{}, storage.ErrConflict
	}
	for index, option := range models {
		models[index] = publicModelOption(option, windows)
	}
	s.modelContextCatalogs.Store(change.ID, modelContextCatalog{revision: change.Revision, windows: windows})
	current.Model.Models = models
	current.Model.remoteContextWindows = nil
	return current.Model, nil
}
