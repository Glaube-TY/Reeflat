package agent

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	openaimodel "github.com/cloudwego/eino-ext/components/model/openai"
	"github.com/cloudwego/eino/components/model"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const (
	ReadGrant   = "read"
	WriteGrant  = "read-write"
	NoGrant     = "none"
	modelLimit  = 16
	memoryLimit = 48
)

var invalid = errors.New("invalid_argument")
var busy = errors.New("plugin_busy")
var modelUnavailable = errors.New("agent_model_unavailable")

type Plugin struct {
	Key            string            `json:"key"`
	InstallationID string            `json:"installationId"`
	CanWrite       bool              `json:"canWrite"`
	Grant          string            `json:"grant"`
	Name           map[string]string `json:"name"`
	Description    map[string]string `json:"description,omitempty"`
	PackageDigest  string            `json:"-"`
}

type Domain interface {
	Plugins(context.Context) []Plugin
	AllowsPluginAPI(installation, operation string) bool
	Operations(context.Context, string, string) []broker.Descriptor
	Invoke(context.Context, string, string, string, any) (any, error)
}

type Service struct {
	store                storage.AgentDeviceStore
	secrets              platform.SecretProtector
	domain               Domain
	contextID            string
	mutex                sync.Mutex
	grants               sync.RWMutex
	workers              sync.WaitGroup
	closed               bool
	runs                 map[string]*run
	finished             map[string]*run
	decisions            map[string]chan struct{}
	clientApprovalSecret string
	modelContextCatalogs sync.Map
	network              atomic.Pointer[providerNetwork]
	contextMeterHistory  *contextMeterHistory
	contextHistoryEpoch  uint64
}

func New(store storage.AgentDeviceStore, secrets platform.SecretProtector, domain Domain, contextID string) *Service {
	service := &Service{store: store, secrets: secrets, domain: domain, contextID: contextID, runs: map[string]*run{}, finished: map[string]*run{}, decisions: map[string]chan struct{}{}, clientApprovalSecret: rand.Text()}
	service.ConfigureOutbound("", platform.SystemNetworkProxy())
	return service
}

func (s *Service) Close() {
	s.mutex.Lock()
	s.closed = true
	for _, run := range s.runs {
		run.cancel()
	}
	s.mutex.Unlock()
	s.workers.Wait()
	s.network.Load().router.Close()
}

type storedRecord[T any] struct {
	Format int `json:"format"`
	Value  T   `json:"value"`
}

func readRecord[T any](ctx context.Context, s *Service, key string) (T, bool, error) {
	var record storedRecord[T]
	source, err := s.store.Read(ctx, key)
	if err != nil || len(source) == 0 {
		return record.Value, false, err
	}
	if contract.Decode(source, &record) != nil || record.Format != 1 {
		return record.Value, false, storage.ErrIncompatible
	}
	return record.Value, true, nil
}

func listRecords[T any](ctx context.Context, s *Service, prefix string, limit int) ([]T, error) {
	rows, err := s.store.List(ctx, prefix, limit)
	if err != nil {
		return nil, err
	}
	result := make([]T, 0, len(rows))
	for _, row := range rows {
		var record storedRecord[T]
		if contract.Decode(row, &record) != nil || record.Format != 1 {
			return nil, storage.ErrIncompatible
		}
		result = append(result, record.Value)
	}
	return result, nil
}

func makeAgentRecord(key string, value any) (storage.AgentRecord, error) {
	var body bytes.Buffer
	encoder := json.NewEncoder(&body)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(storedRecord[any]{Format: 1, Value: value}); err != nil {
		return storage.AgentRecord{}, err
	}
	return storage.AgentRecord{Key: key, Value: body.Bytes()}, nil
}

func saveRecord[T any](ctx context.Context, s *Service, key string, value T) error {
	record, err := makeAgentRecord(key, value)
	if err != nil {
		return err
	}
	return s.store.Write(ctx, record.Key, record.Value)
}

type Settings struct {
	Enabled   bool            `json:"enabled"`
	ModelID   string          `json:"modelId"`
	Selection *ModelSelection `json:"selection,omitempty"`
	State     int64           `json:"state"`
}

type SettingsSnapshot struct {
	Enabled   bool            `json:"enabled"`
	ModelID   string          `json:"modelId"`
	Selection *ModelSelection `json:"selection,omitempty"`
	State     int64           `json:"state"`
	Context   string          `json:"context"`
	Plugins   []Plugin        `json:"plugins"`
}

type SettingsChange struct {
	Context   string          `json:"context"`
	State     *int64          `json:"state"`
	Enabled   *bool           `json:"enabled,omitempty"`
	ModelID   *string         `json:"modelId,omitempty"`
	Selection *ModelSelection `json:"selection,omitempty"`
}

func (s *Service) settings(ctx context.Context) (Settings, error) {
	settings, _, err := readRecord[Settings](ctx, s, "settings")
	return settings, err
}

func (s *Service) snapshot(ctx context.Context, settings Settings) SettingsSnapshot {
	plugins := s.domain.Plugins(ctx)
	return SettingsSnapshot{Enabled: settings.Enabled, ModelID: settings.ModelID, Selection: settings.Selection, State: settings.State, Context: s.contextID, Plugins: plugins}
}

func (s *Service) ReadSettings(ctx context.Context) (SettingsSnapshot, error) {
	settings, err := s.settings(ctx)
	if err != nil {
		return SettingsSnapshot{}, err
	}
	return s.snapshot(ctx, settings), nil
}

func (s *Service) WriteSettings(ctx context.Context, change SettingsChange) (SettingsSnapshot, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	s.grants.Lock()
	defer s.grants.Unlock()
	settings, err := s.settings(ctx)
	if err != nil {
		return SettingsSnapshot{}, err
	}
	if change.Context != s.contextID || change.State == nil || *change.State != settings.State {
		return SettingsSnapshot{}, storage.ErrConflict
	}
	if change.Enabled != nil {
		settings.Enabled = *change.Enabled
	}
	if change.Selection != nil {
		if change.ModelID != nil || change.Selection.ModelID == "" {
			return SettingsSnapshot{}, invalid
		}
		record, err := s.modelRecord(ctx, change.Selection.ProviderID)
		if err != nil {
			return SettingsSnapshot{}, err
		}
		selection, _, err := chooseModel(record.Model, *change.Selection)
		if err != nil {
			return SettingsSnapshot{}, err
		}
		settings.ModelID, settings.Selection = selection.ProviderID, &selection
	} else if change.ModelID != nil {
		if *change.ModelID != "" {
			if _, err = s.modelRecord(ctx, *change.ModelID); err != nil {
				return SettingsSnapshot{}, err
			}
		}
		settings.ModelID, settings.Selection = *change.ModelID, nil
	}
	settings.State++
	if err = saveRecord(ctx, s, "settings", settings); err != nil {
		return SettingsSnapshot{}, err
	}
	if !settings.Enabled {
		s.cancelActiveRuns()
	}
	return s.snapshot(ctx, settings), nil
}

func (s *Service) ActiveRuns() int {
	if !s.mutex.TryLock() {
		return 1
	}
	defer s.mutex.Unlock()
	return len(s.runs)
}

func (s *Service) CancelActiveRuns() {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	s.cancelActiveRuns()
}

func (s *Service) cancelActiveRuns() {
	for _, execution := range s.runs {
		execution.cancel()
	}
}

type Model struct {
	ID                   string        `json:"id"`
	Revision             int64         `json:"revision"`
	Name                 string        `json:"name"`
	BaseURL              string        `json:"baseUrl"`
	ModelID              string        `json:"modelId"`
	ProxyURL             string        `json:"proxyUrl,omitempty"`
	ProxyMode            string        `json:"proxyMode,omitempty"`
	TimeoutSeconds       int           `json:"timeoutSeconds"`
	Temperature          *float32      `json:"temperature,omitempty"`
	KeyMask              string        `json:"keyMask"`
	Models               []ModelOption `json:"models,omitempty"`
	remoteContextWindows map[string]int
}

type ModelChange struct {
	ID             string       `json:"id,omitempty"`
	Revision       int64        `json:"revision,omitempty"`
	Name           string       `json:"name"`
	BaseURL        string       `json:"baseUrl"`
	ModelID        string       `json:"modelId"`
	ProxyURL       *string      `json:"proxyUrl,omitempty"`
	ProxyMode      *string      `json:"proxyMode,omitempty"`
	TimeoutSeconds int          `json:"timeoutSeconds,omitempty"`
	Temperature    *float32     `json:"temperature,omitempty"`
	APIKey         *string      `json:"apiKey,omitempty"`
	Choice         *ModelChoice `json:"choice,omitempty"`
}

type ModelRevision struct {
	ID       string `json:"id"`
	Revision int64  `json:"revision"`
}

type storedModel struct {
	Model  Model  `json:"model"`
	Kind   string `json:"protector,omitempty"`
	Secret []byte `json:"secret,omitempty"`
}

func (s *Service) modelRecord(ctx context.Context, id string) (storedModel, error) {
	if !contract.IsID(id) {
		return storedModel{}, invalid
	}
	model, found, err := readRecord[storedModel](ctx, s, "model:"+id)
	if err != nil {
		return storedModel{}, err
	}
	if !found {
		return storedModel{}, storage.ErrNotFound
	}
	model.Model = s.withModelContextCatalog(model.Model)
	return model, nil
}

func (s *Service) Models(ctx context.Context) ([]Model, error) {
	models, err := listRecords[storedModel](ctx, s, "model:", modelLimit)
	if err != nil {
		return nil, err
	}
	public := make([]Model, 0, len(models))
	for _, record := range models {
		public = append(public, publicProvider(s.withModelContextCatalog(record.Model)))
	}
	return public, nil
}

func modelBaseURL(raw string) (string, error) {
	endpoint, err := url.Parse(strings.TrimSpace(raw))
	if err != nil || endpoint.Hostname() == "" || endpoint.User != nil || endpoint.RawQuery != "" || endpoint.Fragment != "" || endpoint.Opaque != "" || len(raw) > 2048 {
		return "", invalid
	}
	ip := net.ParseIP(endpoint.Hostname())
	if endpoint.Scheme != "https" && (endpoint.Scheme != "http" || ip == nil || !ip.IsLoopback()) {
		return "", invalid
	}
	return strings.TrimRight(endpoint.String(), "/"), nil
}

func modelProxyURL(raw string) (*url.URL, error) {
	address := strings.TrimSpace(raw)
	if address == "" {
		return nil, nil
	}
	endpoint, err := url.Parse(address)
	if err != nil || len(address) > 2048 || endpoint.Hostname() == "" || endpoint.User != nil ||
		endpoint.Fragment != "" || endpoint.RawQuery != "" || endpoint.ForceQuery || endpoint.Opaque != "" ||
		(endpoint.Path != "" && endpoint.Path != "/") {
		return nil, invalid
	}
	switch endpoint.Scheme {
	case "http", "https", "socks5", "socks5h":
		endpoint.Path, endpoint.RawPath = "", ""
		return endpoint, nil
	default:
		return nil, invalid
	}
}

func (s *Service) SaveModel(ctx context.Context, change ModelChange) (Model, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	var previous storedModel
	var err error
	baseURL, err := modelBaseURL(change.BaseURL)
	name, modelID := strings.TrimSpace(change.Name), strings.TrimSpace(change.ModelID)
	timeout := change.TimeoutSeconds
	if timeout == 0 {
		timeout = 45
	}
	if err != nil || name == "" || len(name) > 120 || modelID != "" && !validRemoteModelID(modelID) || timeout < 5 || timeout > 600 || change.Temperature != nil && (*change.Temperature < 0 || *change.Temperature > 2) {
		return Model{}, invalid
	}
	if change.ID == "" {
		models, err := s.Models(ctx)
		if err != nil {
			return Model{}, err
		}
		if len(models) >= modelLimit {
			return Model{}, invalid
		}
		change.ID, err = contract.NewID()
		if err != nil {
			return Model{}, err
		}
	} else {
		previous, err = s.modelRecord(ctx, change.ID)
		if err != nil {
			return Model{}, err
		}
		if previous.Model.Revision != change.Revision {
			return Model{}, storage.ErrConflict
		}
	}
	proxyURL := previous.Model.ProxyURL
	if change.ProxyURL != nil {
		endpoint, err := modelProxyURL(*change.ProxyURL)
		if err != nil {
			return Model{}, err
		}
		proxyURL = ""
		if endpoint != nil {
			proxyURL = endpoint.String()
		}
	}
	proxyMode := effectiveProxyMode(previous.Model)
	if change.ProxyMode != nil {
		proxyMode = *change.ProxyMode
	} else if change.ProxyURL != nil {
		proxyMode = effectiveProxyMode(Model{ProxyURL: proxyURL})
	}
	switch proxyMode {
	case "inherit", "auto", "direct":
	case "manual":
		if proxyURL == "" {
			return Model{}, invalid
		}
	default:
		return Model{}, invalid
	}
	modelOptions := previous.Model.Models
	sameCatalogue := previous.Model.BaseURL == baseURL && previous.Model.ProxyURL == proxyURL && change.APIKey == nil
	var remoteWindows map[string]int
	if sameCatalogue {
		remoteWindows = previous.Model.remoteContextWindows
	}
	if previous.Model.BaseURL == baseURL {
		if modelID == "" {
			modelID = previous.Model.ModelID
		}
	} else {
		if change.APIKey == nil && len(previous.Secret) != 0 {
			return Model{}, invalid
		}
		if modelID == previous.Model.ModelID {
			modelID = ""
		}
		modelOptions = nil
	}
	var key string
	if change.APIKey != nil {
		key = *change.APIKey
		if len(key) > 4096 || strings.ContainsAny(key, "\r\n\x00") {
			return Model{}, invalid
		}
	} else if (change.Choice != nil && change.Choice.Selected) || (modelID != previous.Model.ModelID && modelID != "") {
		key, err = s.providerKey(ctx, previous)
		if err != nil {
			return Model{}, err
		}
	}
	if choice := change.Choice; choice != nil {
		if !validRemoteModelID(choice.ID) || choice.ContextWindowOverride != nil && (*choice.ContextWindowOverride < 0 || *choice.ContextWindowOverride > maxContextWindow) {
			return Model{}, invalid
		}
		previousChoice := ModelOption{}
		if index := slices.IndexFunc(modelOptions, func(entry ModelOption) bool { return entry.ID == choice.ID }); index >= 0 {
			previousChoice = modelOptions[index]
		}
		modelOptions = slices.DeleteFunc(modelOptions, func(entry ModelOption) bool { return entry.ID == choice.ID })
		if choice.Selected {
			if len(modelOptions) >= providerModelLimit || key != "" && strings.Contains(choice.Name, key) {
				return Model{}, invalid
			}
			option := ModelOption{ID: choice.ID, Name: clip(strings.Join(strings.Fields(choice.Name), " "), 160), Efforts: supportedModelEfforts(choice.Efforts), EffortsConfigured: choice.EffortsConfigured}
			option.ContextWindowOverride = previousChoice.ContextWindowOverride
			if choice.ContextWindowOverride != nil {
				option.ContextWindowOverride = nil
				if *choice.ContextWindowOverride > 0 {
					override := *choice.ContextWindowOverride
					option.ContextWindowOverride = &override
				}
			}
			option.RemoteContextWindow = previousChoice.RemoteContextWindow
			modelOptions = append(modelOptions, option)
		} else if modelID == choice.ID {
			modelID = ""
		}
	}
	if remoteWindows[modelID] > 0 && !slices.ContainsFunc(modelOptions, func(entry ModelOption) bool { return entry.ID == modelID }) {
		modelOptions = append(modelOptions, ModelOption{ID: modelID})
	}
	for index, entry := range modelOptions {
		if window, found := remoteWindows[entry.ID]; found || !sameCatalogue {
			modelOptions[index].RemoteContextWindow = window
		}
	}
	if key != "" && (strings.Contains(name, key) || strings.Contains(baseURL, key) || strings.Contains(proxyURL, key) || strings.Contains(modelID, key) ||
		slices.ContainsFunc(modelOptions, func(entry ModelOption) bool {
			return strings.Contains(entry.ID, key) || strings.Contains(entry.Name, key)
		})) {
		return Model{}, invalid
	}
	saved := previous
	saved.Model = Model{ID: change.ID, Revision: previous.Model.Revision + 1, Name: name, BaseURL: baseURL, ProxyURL: proxyURL, ProxyMode: proxyMode, ModelID: modelID, TimeoutSeconds: timeout, Temperature: change.Temperature, KeyMask: previous.Model.KeyMask, Models: modelOptions}
	if change.APIKey != nil {
		saved.Secret, saved.Kind, saved.Model.KeyMask = nil, "", ""
		if key != "" {
			if s.secrets == nil {
				return Model{}, storage.ErrForbidden
			}
			saved.Secret, err = s.secrets.Protect(ctx, []byte(key), s.store.Scope()+":model:"+change.ID)
			if err != nil {
				return Model{}, modelUnavailable
			}
			saved.Kind = s.secrets.Kind()
			saved.Model.KeyMask = "••••"
			suffix := []rune(key)
			if len(suffix) > 4 {
				saved.Model.KeyMask += string(suffix[len(suffix)-4:])
			}
		}
	}
	if err = saveRecord(ctx, s, "model:"+change.ID, saved); err != nil {
		return Model{}, err
	}
	if remoteWindows != nil {
		s.modelContextCatalogs.Store(change.ID, modelContextCatalog{revision: saved.Model.Revision, windows: remoteWindows})
	} else {
		s.modelContextCatalogs.Delete(change.ID)
	}
	return publicProvider(saved.Model), nil
}

func (s *Service) DeleteModel(ctx context.Context, change ModelRevision) (bool, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current, err := s.modelRecord(ctx, change.ID)
	if err != nil {
		return false, err
	}
	if current.Model.Revision != change.Revision {
		return false, storage.ErrConflict
	}
	settings, err := s.settings(ctx)
	if err != nil {
		return false, err
	}
	if settings.ModelID == change.ID {
		settings.ModelID, settings.Selection = "", nil
		settings.State++
		if err = saveRecord(ctx, s, "settings", settings); err != nil {
			return false, err
		}
	}
	if err = s.store.Write(ctx, "model:"+change.ID, nil); err != nil {
		return false, err
	}
	s.modelContextCatalogs.Delete(change.ID)
	return true, nil
}

func (s *Service) providerKey(ctx context.Context, record storedModel) (string, error) {
	if len(record.Secret) == 0 {
		return "", nil
	}
	if s.secrets == nil || s.secrets.Kind() != record.Kind {
		return "", modelUnavailable
	}
	secret, err := s.secrets.Unprotect(ctx, record.Secret, s.store.Scope()+":model:"+record.Model.ID)
	if err != nil {
		return "", modelUnavailable
	}
	defer clear(secret)
	return string(secret), nil
}

func (s *Service) providerConnection(ctx context.Context, record storedModel) (*http.Client, string, error) {
	key, err := s.providerKey(ctx, record)
	if err != nil {
		return nil, "", err
	}
	timeout := time.Duration(record.Model.TimeoutSeconds) * time.Second
	if timeout <= 0 {
		timeout = 45 * time.Second
	}
	mode := effectiveProxyMode(record.Model)
	var manual *url.URL
	if mode == "manual" {
		var err error
		manual, err = modelProxyURL(record.Model.ProxyURL)
		if err != nil || manual == nil {
			return nil, "", modelUnavailable
		}
	}
	network := s.network.Load()
	if network == nil {
		network = &providerNetwork{router: platform.NewNetworkRouter(platform.SystemNetworkProxy())}
		if !s.network.CompareAndSwap(nil, network) {
			network.router.Close()
			network = s.network.Load()
		}
	}
	transport := providerTransport{network: network, mode: mode, manual: manual, revision: record.Model.Revision}
	client := &http.Client{
		Transport:     modelTransport{transport: transport, first: max(timeout, time.Minute), idle: timeout, total: min(10*time.Minute, max(2*time.Minute, 4*timeout))},
		CheckRedirect: func(_ *http.Request, _ []*http.Request) error { return http.ErrUseLastResponse },
	}
	return client, key, nil
}

func (s *Service) chatModel(ctx context.Context, record storedModel, selection ModelSelection) (model.ToolCallingChatModel, string, error) {
	client, key, err := s.providerConnection(ctx, record)
	if err != nil {
		return nil, "", err
	}
	if client.Transport != nil {
		context.AfterFunc(ctx, client.CloseIdleConnections)
	}
	provider := record.Model
	effort := selection.ReasoningEffort
	if providerHost(provider) == "api.openai.com" && (strings.HasPrefix(selection.ModelID, "gpt-6") || strings.Contains(selection.ModelID, "-pro") || strings.Contains(selection.ModelID, "-codex")) {
		return &responsesModel{client: client, endpoint: provider.BaseURL + "/responses", key: key, modelID: selection.ModelID, effort: effort}, key, nil
	}
	temperature := provider.Temperature
	if effort != "" && effort != "none" || providerHost(provider) == "api.deepseek.com" && (strings.HasPrefix(selection.ModelID, "deepseek-v4") || selection.ModelID == "deepseek-flash") {
		temperature = nil
	}
	result, err := openaimodel.NewChatModel(ctx, &openaimodel.ChatModelConfig{BaseURL: provider.BaseURL, Model: selection.ModelID, APIKey: key, Temperature: temperature, HTTPClient: client, ReasoningEffort: openaimodel.ReasoningEffortLevel(effort)})
	if err != nil {
		return nil, "", modelUnavailable
	}
	return result, key, nil
}
