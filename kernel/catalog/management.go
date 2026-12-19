package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"maps"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type managedView struct {
	Available       bool                         `json:"available"`
	Environments    *contract.EnvironmentSupport `json:"environments,omitempty"`
	Key             string                       `json:"key"`
	Kind            string                       `json:"kind"`
	Role            string                       `json:"role"`
	Hosts           []string                     `json:"hosts"`
	IconKey         string                       `json:"iconKey"`
	Bento           *contract.PluginBento        `json:"bento,omitempty"`
	TargetViewKey   string                       `json:"targetViewKey,omitempty"`
	EntitySourceKey string                       `json:"entitySourceKey,omitempty"`
	Title           map[string]string            `json:"title"`
	MaxInstances    *int64                       `json:"maxInstances"`
	PreferredWidth  float64                      `json:"preferredWidth"`
	PreferredHeight float64                      `json:"preferredHeight"`
}
type managedPlugin struct {
	RescueVersion           string                       `json:"rescueVersion,omitempty"`
	PendingTrust            bool                         `json:"pendingTrust,omitempty"`
	Format                  int                          `json:"format"`
	DefaultViewKey          string                       `json:"defaultViewKey,omitempty"`
	AppIcon                 string                       `json:"appIcon,omitempty"`
	MinAppVersion           string                       `json:"minAppVersion"`
	DataSchemaVersion       int64                        `json:"dataSchemaVersion,omitempty"`
	StoredDataSchemaVersion int64                        `json:"storedDataSchemaVersion"`
	Issue                   *extensionFailure            `json:"issue,omitempty"`
	SyncError               string                       `json:"syncError,omitempty"`
	Available               bool                         `json:"available"`
	Environments            *contract.EnvironmentSupport `json:"environments,omitempty"`
	Kind                    string                       `json:"kind"`
	Key                     string                       `json:"key"`
	InstallationID          string                       `json:"installationId"`
	Revision                int64                        `json:"revision"`
	Name                    map[string]string            `json:"name"`
	Version                 string                       `json:"version,omitempty"`
	Installed               bool                         `json:"installed"`
	Enabled                 bool                         `json:"enabled"`
	TrustedBuiltin          bool                         `json:"trustedBuiltin"`
	Registered              bool                         `json:"registered"`
	Views                   []managedView                `json:"views"`
	MaxInstances            *int64                       `json:"maxInstances"`
	Context                 string                       `json:"context"`
	Configurable            bool                         `json:"configurable"`
	Appearance              *contract.PluginAppearance   `json:"appearance"`
	Description             map[string]string            `json:"description,omitempty"`
	Bundled                 bool                         `json:"bundled"`

	SearchSources []managedSearchSource `json:"searchSources,omitempty"`
}
type managementCursor struct {
	Kind     string `json:"kind"`
	Context  string `json:"context"`
	Registry string `json:"registry"`
	Offset   int    `json:"offset"`
}

func (h *Host) managementList(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		Kind   string `json:"kind,omitempty"`
		Limit  int    `json:"limit,omitempty"`
		Cursor string `json:"cursor,omitempty"`
	}
	if contract.Decode(input, &request) != nil || len(request.Cursor) > 512 || !validExtensionKind(request.Kind) {
		return nil, errors.New("invalid_argument")
	}
	if request.Limit == 0 {
		request.Limit = 16
	}
	if request.Limit < 1 || request.Limit > 16 {
		return nil, errors.New("invalid_argument")
	}
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return nil, err
	}
	// The retained registry is the query epoch; no second writable catalog is introduced.
	sum := sha256.New()
	visible := []managedPlugin{}
	h.mu.Lock()
	unavailable := maps.Clone(h.unavailable)
	problems := maps.Clone(h.extensionIssues)
	h.mu.Unlock()
	selected := map[string]*storage.PluginInstallation{}
	for _, record := range records {
		if record.Source() == storage.PluginBundled && !slices.Contains(builtinKeys, record.Key()) {
			continue
		}
		selected[record.Key()] = record
	}
	var intents map[string]storage.ExtensionIntent
	if h.SafeMode() || len(problems) != 0 {
		intents, err = h.root.ExtensionIntents(ctx)
		if err != nil {
			return nil, err
		}
		for key, intent := range intents {
			if !h.SafeMode() && problems[key] != storage.ErrPackageReinstall.Error() {
				delete(intents, key)
				continue
			}
			if intent.Installed && selected[key] == nil && !slices.Contains(builtinKeys, key) {
				selected[key] = nil
			}
		}
	}
	for key := range unavailable {
		if selected[key] == nil {
			selected[key] = nil
		}
	}
	for _, key := range slices.Sorted(maps.Keys(selected)) {
		record := selected[key]
		declaration := unavailable[key]
		row := managedPlugin{Key: key, Context: h.catalogContext, Views: []managedView{}, Kind: "plugin", Name: map[string]string{"en": key, "zh": key}}
		h.mu.Lock()
		b := h.bindings[key]
		row.SyncError = h.extensionIssues[key]
		issue, failed := h.faults[key]
		h.mu.Unlock()
		if record != nil {
			row.InstallationID = record.ID()
			row.Revision = record.Revision()
			row.Installed = record.Installed()
			row.Enabled = record.Enabled()
			row.Bundled = record.Source() == storage.PluginBundled
			if declaration == nil {
				declaration, _ = contract.DecodePluginDeclaration(record.Descriptor())
			}
			row.Issue = h.activationIssue(record)
			if row.Issue == nil && h.AutoActivationSuppressed(key, record.Digest()) {
				row.Issue = &extensionFailure{Stage: "load", Code: "runtime_failed"}
			}
		} else {
			row.Bundled = slices.Contains(builtinKeys, key)
			row.Installed = true
			if failed {
				row.Issue = &issue
			}
		}
		if declaration != nil {
			row.Kind = declaration.ExtensionKind()
			row.Format = declaration.Format
			row.MinAppVersion = declaration.MinAppVersion
			row.DataSchemaVersion = declaration.DataSchemaVersion
			row.Environments = declaration.Environments
			if len(declaration.Name) > 0 {
				row.Name = declaration.Name
			}
			if !row.Bundled {
				row.Version = declaration.Version
			}
			row.Description = declaration.Description
			row.MaxInstances = declaration.MaxInstances
			stored, err := h.root.CheckPluginVersion(ctx, declaration)
			row.StoredDataSchemaVersion = stored
			if row.Issue == nil {
				row.Issue = versionFailure(declaration, err)
			}
			if row.Issue == nil && record != nil {
				if h.permitsExtension(record) {
					row.AppIcon = declaration.AppIcon
				}
				row.Available = h.available(record) && h.supports(ctx, declaration.Environments)
				row.TrustedBuiltin = row.Bundled && row.Available
				row.Registered = row.Available && b != nil && b.current(ctx) == nil
				row.Configurable = row.Registered && len(declaration.Configuration) > 0
				if row.Available {
					row.Appearance = declaration.Appearance
				}
				row.DefaultViewKey = declaration.DefaultViewKey
				if !mobileFrontend(ctx) {
					for _, source := range declaration.SearchSources {
						row.SearchSources = append(row.SearchSources, managedSearchSource{PluginSearchSource: source})
					}
				} else if row.Registered && row.Enabled && row.Installed && b.record.ID() == row.InstallationID && b.record.Revision() == row.Revision {
					for _, source := range declaration.SearchSources {
						if projection, _, err := b.searchSource(ctx, source.Key, "", nil); err == nil {
							row.SearchSources = append(row.SearchSources, projection)
						}
					}
				}
				for _, view := range declaration.Views {
					row.Views = append(row.Views, managedView{
						Available:    row.Available && h.supports(ctx, declaration.Environments, view.Environments),
						Environments: view.Environments, Key: view.Key, Kind: view.Kind, Title: view.Title,
						Role: view.Role, Hosts: view.Hosts, IconKey: view.IconKey, Bento: view.Bento,
						TargetViewKey: view.TargetViewKey, EntitySourceKey: view.EntitySourceKey,
						MaxInstances: view.MaxInstances, PreferredWidth: view.PreferredWidth, PreferredHeight: view.PreferredHeight,
					})
				}
			}
		} else {
			row.Issue = &extensionFailure{Stage: "parse", Code: "invalid_manifest"}
			row.Installed = true
		}
		if row.SyncError == storage.ErrPackageReinstall.Error() {
			row.Issue = &extensionFailure{Stage: "load", Code: row.SyncError}
		}
		if intent, ok := intents[key]; ok && !row.Bundled {
			row.RescueVersion = intent.Version
			row.Installed = intent.Installed
			row.Enabled = intent.Enabled
		}
		row.PendingTrust = row.Installed && !row.Bundled && !h.trusted.Load()
		if request.Kind != "" && request.Kind != row.Kind {
			continue
		}
		encoded, err := json.Marshal(row)
		if err != nil {
			return nil, err
		}
		sum.Write(encoded)
		visible = append(visible, row)
	}
	registry := hex.EncodeToString(sum.Sum(nil))
	offset := 0
	if request.Cursor != "" {
		raw, err := base64.RawURLEncoding.Strict().DecodeString(request.Cursor)
		var cursor managementCursor
		if err != nil || contract.Decode(raw, &cursor) != nil || cursor.Offset < 0 || cursor.Offset >= len(visible) {
			return nil, errors.New("invalid_argument")
		}
		if cursor.Kind != request.Kind || cursor.Context != h.catalogContext || cursor.Registry != registry {
			return nil, storage.ErrConflict
		}
		offset = cursor.Offset
	}
	end := min(offset+request.Limit, len(visible))
	items := visible[offset:end]
	next := ""
	if end < len(visible) {
		raw, err := contract.MarshalJSON(managementCursor{request.Kind, h.catalogContext, registry, end})
		if err != nil {
			return nil, err
		}
		next = base64.RawURLEncoding.EncodeToString(raw)
	}
	return map[string]any{"items": items, "nextCursor": next}, nil
}

func validExtensionKind(kind string) bool {
	return kind == "" || kind == "plugin" || kind == "theme"
}
