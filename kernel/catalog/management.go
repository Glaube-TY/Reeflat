package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type managedView struct {
	Available       bool                         `json:"available"`
	Environments    *contract.EnvironmentSupport `json:"environments,omitempty"`
	Key             string                       `json:"key"`
	Kind            string                       `json:"kind"`
	Title           map[string]string            `json:"title"`
	MaxInstances    *int64                       `json:"maxInstances"`
	PreferredWidth  float64                      `json:"preferredWidth"`
	PreferredHeight float64                      `json:"preferredHeight"`
}
type managedPlugin struct {
	SyncError            string                       `json:"syncError,omitempty"`
	Available            bool                         `json:"available"`
	Environments         *contract.EnvironmentSupport `json:"environments,omitempty"`
	Kind                 string                       `json:"kind"`
	Key                  string                       `json:"key"`
	InstallationID       string                       `json:"installationId"`
	Revision             int64                        `json:"revision"`
	Name                 map[string]string            `json:"name"`
	Version              string                       `json:"version,omitempty"`
	Installed            bool                         `json:"installed"`
	Enabled              bool                         `json:"enabled"`
	TrustedBuiltin       bool                         `json:"trustedBuiltin"`
	Registered           bool                         `json:"registered"`
	Views                []managedView                `json:"views"`
	MaxInstances         *int64                       `json:"maxInstances"`
	Context              string                       `json:"context"`
	Configurable         bool                         `json:"configurable"`
	Appearance           *contract.PluginAppearance   `json:"appearance"`
	RequiredCapabilities []string                     `json:"requiredCapabilities"`
	Description          map[string]string            `json:"description,omitempty"`
	Bundled              bool                         `json:"bundled"`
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
	visible := []*storage.PluginInstallation{}
	registeredByKey := map[string]bool{}
	for _, record := range records {
		if record.Source() == storage.PluginBundled && !slices.Contains(builtinKeys, record.Key()) {
			continue
		}
		declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
		if err != nil {
			return nil, err
		}
		if request.Kind != "" && request.Kind != declaration.ExtensionKind() {
			continue
		}
		source, err := record.MarshalJSON()
		if err != nil {
			return nil, err
		}
		sum.Write(source)
		h.mu.Lock()
		binding := h.bindings[record.Key()]
		h.mu.Unlock()
		registeredByKey[record.Key()] = binding != nil && binding.current(ctx) == nil
		if registeredByKey[record.Key()] {
			sum.Write([]byte{1})
		} else {
			sum.Write([]byte{0})
		}
		visible = append(visible, record)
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
	items := []managedPlugin{}
	for _, record := range visible[offset:end] {
		declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
		if err != nil {
			return nil, err
		}
		registered := registeredByKey[record.Key()]
		views := []managedView{}
		for _, view := range declaration.Views {
			views = append(views, managedView{h.supports(ctx, declaration.Environments, view.Environments), view.Environments, view.Key, view.Kind, view.Title, view.MaxInstances, view.PreferredWidth, view.PreferredHeight})
		}
		h.mu.Lock()
		syncError := h.extensionIssues[record.Key()]
		h.mu.Unlock()
		bundled := record.Source() == storage.PluginBundled
		version := ""
		if !bundled {
			version = declaration.Version
		}
		items = append(items, managedPlugin{syncError, h.available(record) && h.supports(ctx, declaration.Environments), declaration.Environments, declaration.ExtensionKind(), record.Key(), record.ID(), record.Revision(), declaration.Name, version, record.Installed(), record.Enabled(), bundled && h.available(record), registered, views, declaration.MaxInstances, h.catalogContext, len(declaration.Configuration) > 0, declaration.Appearance, declaration.RequiredCapabilities, declaration.Description, bundled})
	}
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
	return kind == "" || kind == "plugin" || kind == "theme" || kind == "icons"
}
