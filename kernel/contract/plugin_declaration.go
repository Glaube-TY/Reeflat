package contract

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"path"
	"regexp"
	"slices"
	"strings"
	"unicode/utf16"
)

const SparseRecordsFeature = "sparse-records@1"

const MaxPluginOperations = 128
const maxPluginAPIContracts = 8

var ErrPluginDeclaration = errors.New("invalid_plugin_declaration")
var ErrUnsupportedDeclaration = errors.New("unsupported_plugin_declaration")
var pluginKeyPattern = regexp.MustCompile("^[a-z][a-z0-9]*([._-][a-z0-9]+)*$")
var pluginVersionPattern = regexp.MustCompile("^(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$")

func PluginKey(value string) bool { return len(value) <= 128 && pluginKeyPattern.MatchString(value) }

// OperationID is a selector, separate from plugin keys and Canonical entity UUIDs.
func OperationID(value string) bool {
	if PluginKey(value) {
		return true
	}
	provider, key, ok := strings.Cut(value, "/")
	return ok && PluginKey(provider) && PluginKey(key)
}

const AgentRoutine = "routine"
const AgentHighImpact = "high-impact"

type AgentOperationPolicy struct {
	Safety            string   `json:"safety"`
	Outcome           string   `json:"outcome,omitempty"`
	Allocate          []string `json:"allocate,omitempty"`
	UseResult         bool     `json:"useResult,omitempty"`
	Staging           bool     `json:"staging,omitempty"`
	PreserveRequestID bool     `json:"preserveRequestId,omitempty"`
}

type PluginOperation struct {
	Key, DomainOperationKey   string
	Description               string
	Environments              *EnvironmentSupport
	InputSchema, OutputSchema *OperationSchema
	Agent                     *AgentOperationPolicy
	HostedCollection          *HostedCollectionOperation
}
type PluginDependency struct {
	Key      string
	Required bool
}
type PluginAPIDependency struct {
	Provider, APIContractKey, OperationKey string
	Required                               bool
}
type PluginAPI struct {
	APIContractKey         string
	Operations, Transports []string
}
type PluginMenu struct {
	Key          string            `json:"key"`
	Title        map[string]string `json:"title"`
	OperationKey string            `json:"operationKey"`
	Group        string            `json:"group"`
}
type PluginView struct {
	Key, Kind, Entry                string
	Role, IconKey                   string
	Hosts                           []string
	Bento                           *PluginBento
	TargetViewKey, EntitySourceKey  string
	Title                           map[string]string
	Resources                       []string
	Menus                           []PluginMenu
	Operations                      []string
	PreferredWidth, PreferredHeight float64
	MaxInstances                    *int64
	Environments                    *EnvironmentSupport
}
type PluginConfigurationField struct {
	Key, Kind string
	Label     map[string]string
	Initial   any
}
type PluginInterval struct {
	Key      string
	PeriodMS int64
}

// PluginDeclaration is metadata, never a principal. Hosts decode their own copy from protected package bytes.
type PluginDeclaration struct {
	RetiredFields                map[string]map[string]bool
	Format                       int
	SearchSources                []PluginSearchSource
	MinAppVersion                string
	DataSchemaVersion            int64
	SyncDependencies             []SyncDependency
	invalidMinimum               bool
	invalidDataSchema            bool
	Key, Version, Entry, Runtime string
	Name                         map[string]string
	Description                  map[string]string
	Environments                 *EnvironmentSupport
	MaxInstances                 *int64
	Operations                   []PluginOperation
	ProvidedAPIs                 []PluginAPI
	Dependencies                 []PluginDependency
	APIDependencies              []PluginAPIDependency
	RequiredCapabilities         []string
	DefaultViewKey               string
	AppIcon                      string
	Views                        []PluginView
	Configuration                []PluginConfigurationField
	Appearance                   *PluginAppearance
	Intervals                    []PluginInterval
	EntitySources                []PluginEntitySource
	EntitySourceIntents          []string
	CalendarSource               string
	NotificationSources          []PluginNotificationSource
	collections                  map[string]*OperationSchema
	storage                      []byte
	source                       []byte
}

func (p *PluginDeclaration) Bytes() []byte       { return bytes.Clone(p.source) }
func (p *PluginDeclaration) StorageJSON() []byte { return bytes.Clone(p.storage) }
func (p *PluginDeclaration) Operation(key string) (PluginOperation, bool) {
	for _, op := range p.Operations {
		if op.Key == key {
			return op, true
		}
	}
	return PluginOperation{}, false
}

func DecodePluginDeclaration(source []byte) (*PluginDeclaration, error) {
	var raw map[string]any
	if len(source) > 128*1024 || Decode(source, &raw) != nil {
		return nil, ErrPluginDeclaration
	}
	if _, legacy := raw["sdk"]; legacy || !pluginIntegerEqual(raw["format"], 1) {
		return nil, ErrUnsupportedDeclaration
	}
	required := []string{"format", "key", "version", "name", "runtime", "entry", "maxInstances", "operations", "providedApis", "apiDependencies", "requiredCapabilities", "defaultViewKey", "views", "configuration", "intervals", "storage", "dependencies", "files"}
	if !objectFields(raw, required, []string{"entitySources", "entitySourceIntents", "calendarSource", "notificationSources", "appearance", "appIcon", "environments", "description", "collections", "minAppVersion", "dataSchemaVersion", "syncDependencies", "searchSources", "requiredFeatures", "retiredFields"}) || raw["runtime"] != "ecmascript" && raw["runtime"] != "static" && raw["runtime"] != "none" {
		return nil, ErrPluginDeclaration
	}
	p := &PluginDeclaration{Format: 1, Runtime: raw["runtime"].(string)}
	p.decodeExtensionVersions(raw)
	if features, present := raw["requiredFeatures"]; present {
		items, ok := features.([]any)
		if !ok || len(items) != 1 || items[0] != SparseRecordsFeature {
			return nil, ErrUnsupportedDeclaration
		}
	}
	if entries, present := raw["retiredFields"]; present {
		groups, valid := entries.(map[string]any)
		if !valid || len(groups) > 128 {
			return nil, ErrPluginDeclaration
		}
		p.RetiredFields = map[string]map[string]bool{}
		for key, group := range groups {
			fields, ok := pluginList(group, 256)
			if !ok || len(fields) == 0 || !CollectionTypeKey(key) || key == "reeflat-attachments" {
				return nil, ErrPluginDeclaration
			}
			seen := map[string]bool{}
			for _, item := range fields {
				field, ok := item.(string)
				if !ok || field == "" || len(field) > 128 || strings.ContainsRune(field, 0) || seen[field] || slices.Contains([]string{"entityId", "revision", "createdAt", "updatedAt", "deletedAt"}, field) {
					return nil, ErrPluginDeclaration
				}
				seen[field] = true
			}
			p.RetiredFields[key] = seen
		}
	}
	var ok bool
	if value, exists := raw["environments"]; exists {
		p.Environments, ok = decodeEnvironment(value)
		if !ok {
			return nil, ErrPluginDeclaration
		}
	}
	p.Key, ok = raw["key"].(string)
	if !ok || !PluginKey(p.Key) {
		return nil, ErrPluginDeclaration
	}
	p.Version, ok = raw["version"].(string)
	if !ok || len(p.Version) > 64 || !pluginVersionPattern.MatchString(p.Version) {
		return nil, ErrPluginDeclaration
	}
	p.Name, ok = pluginNames(raw["name"])
	if !ok {
		return nil, ErrPluginDeclaration
	}
	if value, exists := raw["description"]; exists {
		text, valid := pluginObject(value, []string{"en", "zh"})
		if !valid {
			return nil, ErrPluginDeclaration
		}
		p.Description = map[string]string{}
		for language, value := range text {
			description, valid := value.(string)
			if !valid || strings.TrimSpace(description) == "" || len(description) > 4096 {
				return nil, ErrPluginDeclaration
			}
			p.Description[language] = description
		}
	}
	p.MaxInstances, ok = pluginInstanceLimit(raw["maxInstances"])
	if !ok {
		return nil, ErrPluginDeclaration
	}
	files, ok := raw["files"].(map[string]any)
	if !ok || len(files) == 0 || len(files) > pluginResourceLimit(raw) {
		return nil, ErrPluginDeclaration
	}
	seenFiles := make(map[string]bool)
	for name, value := range files {
		item, ok := pluginObject(value, []string{"size", "sha256"})
		size, sizeOK := pluginInteger(item["size"])
		hash, hashOK := item["sha256"].(string)
		if !ok || !ResourcePath(name) || seenFiles[strings.ToLower(name)] || !sizeOK || size < 0 || size > MaxPluginPackageBytes || !hashOK || !packageHashPattern.MatchString(hash) {
			return nil, ErrPluginDeclaration
		}
		seenFiles[strings.ToLower(name)] = true
	}
	if value, exists := raw["appIcon"]; exists {
		name, valid := value.(string)
		if !valid || p.Runtime == "static" || !ResourcePath(name) || !slices.Contains([]string{".webp", ".png", ".svg"}, path.Ext(name)) {
			return nil, ErrPluginDeclaration
		}
		if metadata, present := files[name].(map[string]any); present {
			size, _ := pluginInteger(metadata["size"])
			if size < 1 || size > 256*1024 {
				return nil, ErrPluginDeclaration
			}
			p.AppIcon = name
		}
	}
	if p.Runtime == "ecmascript" {
		p.Entry, ok = raw["entry"].(string)
		if !ok || !ResourcePath(p.Entry) || path.Ext(p.Entry) != ".js" || files[p.Entry] == nil {
			return nil, ErrPluginDeclaration
		}
	} else if raw["entry"] != nil {
		return nil, ErrPluginDeclaration
	}
	supported := []string{"entities.publish", "entities.read", "entities.open", "data.own.read", "data.own.write", "files.own.read", "files.own.write", "files.own.search", "api.changes.publish", "calendar.sources.read", "ui.dialog", "system.resources.read", "system.resources.select", "system.resources.open", "system.resources.context-menu", "system.applications.read", "system.applications.open", "system.desktop.read", "system.desktop.open", "system.desktop.context-menu", "system.programs.select", "system.programs.read", "system.programs.open", "system.programs.context-menu", "system.links.icon", "system.links.open", "system.files.open", "notifications.publish", "jobs.own"}
	p.RequiredCapabilities, ok = pluginStrings(raw["requiredCapabilities"], len(supported))
	if !ok {
		return nil, ErrPluginDeclaration
	}
	for _, capability := range p.RequiredCapabilities {
		if !slices.Contains(supported, capability) {
			return nil, ErrPluginDeclaration
		}
	}
	has := func(c string) bool { return slices.Contains(p.RequiredCapabilities, c) }
	if has("files.own.search") && !has("files.own.read") || has("entities.open") && !has("entities.read") {
		return nil, ErrPluginDeclaration
	}
	if raw["storage"] != nil {
		storage, ok := pluginObject(raw["storage"], []string{"format", "types"})
		types, typesOK := pluginList(storage["types"], 16)
		if !ok || !pluginIntegerEqual(storage["format"], 1) || !typesOK || len(types) == 0 {
			return nil, ErrPluginDeclaration
		}
		var err error
		for _, item := range types {
			if row, ok := item.(map[string]any); ok {
				if key, ok := row["key"].(string); ok && (p.RetiredFields[key] != nil || key == "reeflat-attachments") {
					return nil, ErrPluginDeclaration
				}
			}
		}
		p.storage, err = CanonicalJSON(storage)
		if err != nil || len(p.storage) > 65536 {
			return nil, ErrPluginDeclaration
		}
	}
	operations, ok := pluginList(raw["operations"], MaxPluginOperations)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	for _, value := range operations {
		item, ok := value.(map[string]any)
		if !ok || !objectFields(item, []string{"key", "domainOperationKey", "inputSchema", "outputSchema"}, []string{"description", "environments", "agent"}) {
			return nil, ErrPluginDeclaration
		}
		description := ""
		if raw, exists := item["description"]; exists {
			var valid bool
			description, valid = raw.(string)
			if !valid || len(description) > 4096 {
				return nil, ErrPluginDeclaration
			}
		}
		key, keyOK := item["key"].(string)
		mode, _ := item["domainOperationKey"].(string)
		if !ok || !keyOK || !PluginKey(key) || mode != "read" && mode != "write" {
			return nil, ErrPluginDeclaration
		}
		if _, exists := p.Operation(key); exists {
			return nil, ErrPluginDeclaration
		}
		input, err := DecodeOperationSchema(item["inputSchema"])
		if err != nil {
			return nil, errors.Join(ErrPluginDeclaration, err)
		}
		output, err := DecodeOperationSchema(item["outputSchema"])
		if err != nil {
			return nil, errors.Join(ErrPluginDeclaration, err)
		}
		var environments *EnvironmentSupport
		if value, exists := item["environments"]; exists {
			environments, ok = decodeEnvironment(value)
			if !ok {
				return nil, ErrPluginDeclaration
			}
		}
		var policy *AgentOperationPolicy
		if value, exists := item["agent"]; exists {
			policy, ok = decodeAgentOperationPolicy(value, input)
			if !ok || mode != "write" && !policy.Staging || policy.Outcome == key {
				return nil, ErrPluginDeclaration
			}
			if policy.Staging {
				mode = "write"
			}
		}
		p.Operations = append(p.Operations, PluginOperation{Key: key, DomainOperationKey: mode, Description: description, InputSchema: input, OutputSchema: output, Environments: environments, Agent: policy})
	}
	apis, ok := pluginList(raw["providedApis"], maxPluginAPIContracts)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenAPIKeys, exportedOperations := map[string]bool{}, map[string]bool{}
	for _, value := range apis {
		item, ok := value.(map[string]any)
		if !ok || !objectFields(item, []string{"apiContractKey", "operations"}, []string{"transports"}) {
			return nil, ErrPluginDeclaration
		}
		key, keyOK := item["apiContractKey"].(string)
		operations, opsOK := pluginStrings(item["operations"], MaxPluginOperations)
		if !keyOK || !PluginKey(key) || seenAPIKeys[key] || !opsOK || len(operations) == 0 {
			return nil, ErrPluginDeclaration
		}
		seenAPIKeys[key] = true
		for _, operation := range operations {
			if _, ok := p.Operation(operation); !ok || exportedOperations[operation] {
				return nil, ErrPluginDeclaration
			}
			exportedOperations[operation] = true
		}
		transports := []string{}
		if value, exists := item["transports"]; exists {
			transports, ok = pluginStrings(value, 3)
			if !ok {
				return nil, ErrPluginDeclaration
			}
			for _, t := range transports {
				if !slices.Contains([]string{"http", "cli", "mcp"}, t) {
					return nil, ErrPluginDeclaration
				}
			}
		}
		p.ProvidedAPIs = append(p.ProvidedAPIs, PluginAPI{key, operations, transports})
	}
	if p.Runtime == "none" && len(p.Operations) != 0 {
		return nil, ErrPluginDeclaration
	}
	if value, exists := raw["collections"]; exists {
		if err := p.decodeCollections(value, exportedOperations); err != nil {
			return nil, errors.Join(ErrPluginDeclaration, err)
		}
	}
	if value, exists := raw["syncDependencies"]; exists {
		if err := p.decodeSyncDependencies(value, raw["storage"]); err != nil {
			return nil, err
		}
	}
	for _, operation := range p.Operations {
		if operation.Agent == nil {
			continue
		}
		if operation.Agent.UseResult {
			if !exportedOperations[operation.Key] {
				return nil, ErrPluginDeclaration
			}
			continue
		}
		receipt, exists := p.Operation(operation.Agent.Outcome)
		if !exists || !exportedOperations[operation.Key] || !exportedOperations[receipt.Key] || !matchesAgentReceipt(operation.InputSchema, receipt.InputSchema) {
			return nil, ErrPluginDeclaration
		}
	}
	if rawSource, exists := raw["calendarSource"]; exists {
		key, isString := rawSource.(string)
		op, found := p.Operation(key)
		if !isString || !found || op.DomainOperationKey != "read" ||
			!slices.ContainsFunc(p.ProvidedAPIs, func(api PluginAPI) bool { return slices.Contains(api.Operations, key) }) {
			return nil, ErrPluginDeclaration
		}
		p.CalendarSource = key
	}
	if has("api.changes.publish") {
		readSource := false
		for _, api := range p.ProvidedAPIs {
			for _, key := range api.Operations {
				op, _ := p.Operation(key)
				readSource = readSource || op.DomainOperationKey == "read"
			}
		}
		if !readSource {
			return nil, ErrPluginDeclaration
		}
	}
	dependencies, ok := pluginList(raw["dependencies"], 64)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenDependencies := map[string]bool{}
	for _, value := range dependencies {
		item, ok := pluginObject(value, []string{"key", "required"})
		key, keyOK := item["key"].(string)
		required, requiredOK := item["required"].(bool)
		if !ok || !keyOK || !requiredOK || !PluginKey(key) || key == p.Key || seenDependencies[key] {
			return nil, ErrPluginDeclaration
		}
		seenDependencies[key] = true
		p.Dependencies = append(p.Dependencies, PluginDependency{key, required})
	}
	apiDependencies, ok := pluginList(raw["apiDependencies"], 64)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenAPI := map[string]bool{}
	for _, value := range apiDependencies {
		item, ok := pluginObject(value, []string{"provider", "apiContractKey", "operationKey", "required"})
		provider, providerOK := item["provider"].(string)
		api, apiOK := item["apiContractKey"].(string)
		operation, opOK := item["operationKey"].(string)
		required, requiredOK := item["required"].(bool)
		identity := provider + ":" + api + ":" + operation
		if !ok || !providerOK || !apiOK || !opOK || !requiredOK || !PluginKey(provider) || !PluginKey(api) || operation != "read" && operation != "write" || seenAPI[identity] {
			return nil, ErrPluginDeclaration
		}
		seenAPI[identity] = true
		p.APIDependencies = append(p.APIDependencies, PluginAPIDependency{provider, api, operation, required})
	}
	views, ok := pluginList(raw["views"], 16)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenViews := map[string]bool{}
	for _, value := range views {
		item, ok := value.(map[string]any)
		if !ok {
			return nil, ErrPluginDeclaration
		}
		if item["kind"] != "web" && item["kind"] != "component" {
			return nil, ErrUnsupportedDeclaration
		}
		required := []string{"key", "kind", "title", "preferredWidth", "preferredHeight", "maxInstances"}
		if item["kind"] == "web" {
			required = append(required, "entry", "resources")
		}
		required = append(required, "role", "hosts", "iconKey")
		optional := []string{"menus", "operations", "environments", "bento", "targetViewKey", "entitySourceKey"}
		if !objectFields(item, required, optional) {
			return nil, ErrPluginDeclaration
		}
		view := PluginView{Kind: item["kind"].(string)}
		if !view.decodePlacement(item) {
			return nil, ErrPluginDeclaration
		}
		if value, exists := item["environments"]; exists {
			view.Environments, ok = decodeEnvironment(value)
			if !ok {
				return nil, ErrPluginDeclaration
			}
		}
		if value, exists := item["operations"]; exists {
			var valid bool
			view.Operations, valid = pluginStrings(value, MaxPluginOperations)
			if !valid {
				return nil, ErrPluginDeclaration
			}
			for _, key := range view.Operations {
				if _, declared := p.Operation(key); !declared {
					return nil, ErrPluginDeclaration
				}
			}
		}
		if rawMenus, exists := item["menus"]; exists {
			menus, valid := pluginList(rawMenus, 32)
			if !valid {
				return nil, ErrPluginDeclaration
			}
			seen := map[string]bool{}
			for _, value := range menus {
				menu, valid := value.(map[string]any)
				if !valid || !objectFields(menu, []string{"key", "title", "operationKey"}, []string{"group"}) {
					return nil, ErrPluginDeclaration
				}
				key, keyOK := menu["key"].(string)
				operation, opOK := menu["operationKey"].(string)
				title, titleOK := pluginNames(menu["title"])
				group := ""
				if value, exists := menu["group"]; exists {
					var groupOK bool
					group, groupOK = value.(string)
					if !groupOK || !PluginKey(group) {
						return nil, ErrPluginDeclaration
					}
				}
				if _, declared := p.Operation(operation); !keyOK || !opOK || !titleOK || !PluginKey(key) || seen[key] || !declared {
					return nil, ErrPluginDeclaration
				}
				seen[key] = true
				view.Menus = append(view.Menus, PluginMenu{Key: key, Title: title, OperationKey: operation, Group: group})
			}
		}
		view.Key, ok = item["key"].(string)
		if !ok || !PluginKey(view.Key) || seenViews[view.Key] {
			return nil, ErrPluginDeclaration
		}
		seenViews[view.Key] = true
		if view.Kind == "web" {
			view.Entry, ok = item["entry"].(string)
			if !ok || !ResourcePath(view.Entry) || path.Ext(view.Entry) != ".html" {
				return nil, ErrPluginDeclaration
			}
		}
		view.Title, ok = pluginNames(item["title"])
		if !ok {
			return nil, ErrPluginDeclaration
		}
		if view.Kind == "web" {
			view.Resources, ok = pluginStrings(item["resources"], 128)
			if !ok || len(view.Resources) == 0 || !slices.Contains(view.Resources, view.Entry) {
				return nil, ErrPluginDeclaration
			}
			for _, name := range view.Resources {
				if files[name] == nil || WebResourceMIME(name) == "" {
					return nil, ErrPluginDeclaration
				}
			}
		}
		view.MaxInstances, ok = pluginInstanceLimit(item["maxInstances"])
		if !ok {
			return nil, ErrPluginDeclaration
		}
		view.PreferredWidth, ok = pluginNumber(item["preferredWidth"])
		if !ok || view.PreferredWidth < 0.12 || view.PreferredWidth > 1 {
			return nil, ErrPluginDeclaration
		}
		view.PreferredHeight, ok = pluginNumber(item["preferredHeight"])
		if !ok || view.PreferredHeight < 0.12 || view.PreferredHeight > 1 {
			return nil, ErrPluginDeclaration
		}
		p.Views = append(p.Views, view)
	}
	if raw["defaultViewKey"] != nil {
		p.DefaultViewKey, ok = raw["defaultViewKey"].(string)
		if !ok || !seenViews[p.DefaultViewKey] {
			return nil, ErrPluginDeclaration
		}
	} else if len(views) != 0 {
		return nil, ErrPluginDeclaration
	}
	configuration, ok := pluginList(raw["configuration"], 12)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenConfiguration := map[string]bool{}
	defaults := map[string]any{}
	for _, value := range configuration {
		item, ok := pluginObject(value, []string{"key", "kind", "label", "initial"})
		field := PluginConfigurationField{}
		field.Key, _ = item["key"].(string)
		field.Kind, _ = item["kind"].(string)
		field.Initial = item["initial"]
		if !ok || !PluginKey(field.Key) || seenConfiguration[field.Key] {
			return nil, ErrPluginDeclaration
		}
		seenConfiguration[field.Key] = true
		field.Label, ok = pluginNames(item["label"])
		if !ok || !field.Accepts(field.Initial) {
			return nil, ErrPluginDeclaration
		}
		defaults[field.Key] = field.Initial
		p.Configuration = append(p.Configuration, field)
	}
	defaultBytes, err := CanonicalJSON(defaults)
	if err != nil || len(defaultBytes) > 16384-512 {
		return nil, ErrPluginDeclaration
	}
	intervals, ok := pluginList(raw["intervals"], 8)
	if !ok {
		return nil, ErrPluginDeclaration
	}
	seenIntervals := map[string]bool{}
	for _, value := range intervals {
		item, ok := pluginObject(value, []string{"key", "periodMs"})
		key, _ := item["key"].(string)
		period, periodOK := pluginInteger(item["periodMs"])
		if !ok || !PluginKey(key) || len(key) > 64 || !periodOK || period < 1000 || period > 86400000 || seenIntervals[key] {
			return nil, ErrPluginDeclaration
		}
		seenIntervals[key] = true
		p.Intervals = append(p.Intervals, PluginInterval{key, period})
	}
	if err := p.decodeNotifications(raw); err != nil {
		return nil, err
	}
	if p.Runtime == "none" && len(p.Intervals)+len(p.NotificationSources) != 0 {
		return nil, ErrPluginDeclaration
	}
	if err := p.decodeEntities(raw); err != nil {
		return nil, err
	}
	if err := p.validateViewLinks(raw); err != nil {
		return nil, err
	}
	if err := p.decodeAppearance(raw, files); err != nil {
		return nil, err
	}
	p.source, err = CanonicalJSON(raw)
	return p, err
}

func (f PluginConfigurationField) Accepts(value any) bool {
	switch f.Kind {
	case "text":
		text, ok := value.(string)
		return ok && len(utf16.Encode([]rune(text))) <= 512
	case "toggle":
		_, ok := value.(bool)
		return ok
	case "number":
		number, ok := pluginNumber(value)
		return ok && math.Abs(number) <= 1e12
	}
	return false
}
func pluginObject(value any, keys []string) (map[string]any, bool) {
	raw, ok := value.(map[string]any)
	return raw, ok && objectFields(raw, keys, nil)
}
func pluginList(value any, maximum int) ([]any, bool) {
	list, ok := value.([]any)
	return list, ok && len(list) <= maximum
}
func pluginStrings(value any, maximum int) ([]string, bool) {
	list, ok := pluginList(value, maximum)
	if !ok {
		return nil, false
	}
	result := make([]string, 0, len(list))
	for _, value := range list {
		item, ok := value.(string)
		if !ok || slices.Contains(result, item) {
			return nil, false
		}
		result = append(result, item)
	}
	return result, true
}
func pluginInteger(value any) (int64, bool) {
	number, ok := value.(json.Number)
	if !ok {
		return 0, false
	}
	n, err := number.Int64()
	return n, err == nil
}
func pluginIntegerEqual(value any, expected int64) bool {
	actual, ok := pluginInteger(value)
	return ok && actual == expected
}
func pluginInstanceLimit(value any) (*int64, bool) {
	if value == nil {
		return nil, true
	}
	number, ok := pluginInteger(value)
	return &number, ok && number > 0
}
func pluginNumber(value any) (float64, bool) {
	number, ok := value.(json.Number)
	if !ok {
		return 0, false
	}
	n, err := number.Float64()
	return n, err == nil && !math.IsNaN(n) && !math.IsInf(n, 0)
}
func pluginNames(value any) (map[string]string, bool) {
	raw, ok := pluginObject(value, []string{"en", "zh"})
	if !ok {
		return nil, false
	}
	result := map[string]string{}
	for key, value := range raw {
		text, ok := value.(string)
		if !ok || text == "" || len(utf16.Encode([]rune(text))) > 128 {
			return nil, false
		}
		result[key] = text
	}
	return result, true
}
func WebResourceMIME(name string) string {
	if !ResourcePath(name) {
		return ""
	}
	switch strings.ToLower(path.Ext(name)) {
	case ".html":
		return "text/html; charset=utf-8"
	case ".js", ".mjs":
		return "text/javascript; charset=utf-8"
	case ".css":
		return "text/css; charset=utf-8"
	case ".json":
		return "application/json; charset=utf-8"
	case ".svg":
		return "image/svg+xml"
	case ".png":
		return "image/png"
	case ".jpg", ".jpeg":
		return "image/jpeg"
	case ".webp":
		return "image/webp"
	case ".woff2":
		return "font/woff2"
	}
	return ""
}
