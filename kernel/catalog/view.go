package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type ViewLease struct {
	lastSeen        atomic.Int64
	surface         *DialogSurface
	id, session     string
	generation      int64
	declaration     contract.PluginView
	menuMu          sync.Mutex
	menu            *viewMenu
	contentRevision int64
}
type ViewDescription struct {
	SurfaceID          string          `json:"surfaceId"`
	SessionID          string          `json:"sessionId"`
	Generation         int64           `json:"generation"`
	ContentRevision    int64           `json:"contentRevision"`
	ModuleKey          string          `json:"moduleKey"`
	ViewKey            string          `json:"viewKey"`
	Mount              string          `json:"mount"`
	CardID             string          `json:"cardId,omitempty"`
	WorkspaceID        string          `json:"workspaceId,omitempty"`
	PanelID            string          `json:"panelId,omitempty"`
	ClientCapabilities []string        `json:"clientCapabilities,omitempty"`
	Resources          []string        `json:"resources,omitempty"`
	Entry              string          `json:"entry"`
	Kind               string          `json:"kind"`
	HasContextMenu     bool            `json:"hasContextMenu"`
	TrustedBuiltin     bool            `json:"trustedBuiltin"`
	ReadOnly           bool            `json:"readOnly"`
	DialogRequestID    string          `json:"dialogRequestId,omitempty"`
	Navigation         *ViewNavigation `json:"navigation,omitempty"`
}

type viewClientKey struct{}

func WithViewClient(ctx context.Context, clientID string) context.Context {
	return context.WithValue(ctx, viewClientKey{}, clientID)
}

func viewClient(ctx context.Context) string {
	id, _ := ctx.Value(viewClientKey{}).(string)
	return id
}

func mobileFrontend(ctx context.Context) bool {
	frontend := platform.Frontend(ctx)
	return frontend == "mobile" || frontend == "browser-mobile"
}

func (surface *DialogSurface) ownedBy(ctx context.Context) bool {
	if surface.clientID != viewClient(ctx) {
		return false
	}
	if surface.clientID == "" {
		return !mobileFrontend(ctx)
	}
	return surface.frontend == platform.Frontend(ctx)
}

func (h *Host) CloseViewClient(clientID string) {
	if clientID == "" {
		return
	}
	h.background.mu.Lock()
	var owned []*DialogSurface
	for surface := range h.background.surfaces {
		if surface.clientID == clientID {
			owned = append(owned, surface)
		}
	}
	h.background.mu.Unlock()
	for _, surface := range owned {
		surface.Close()
	}
}

func supportsMount(view contract.PluginView, mount string) bool {
	switch mount {
	case "desktop":
		return slices.Contains(view.Hosts, "desktopCanvas")
	case "mobilePrimary":
		return view.Role == "primary" && slices.Contains(view.Hosts, "mobilePage")
	case "mobileBento":
		return view.Role == "secondary" && slices.Contains(view.Hosts, "mobileBento")
	}
	return false
}

func (h *Host) OpenView(ctx context.Context, key string, identity storage.DialogIdentity, readOnly bool, present func(*DialogContent)) (*ViewLease, error) {
	return h.openView(ctx, key, identity, readOnly, present, false)
}
func (h *Host) openView(ctx context.Context, key string, identity storage.DialogIdentity, readOnly bool, present func(*DialogContent), transport bool) (*ViewLease, error) {
	if !identity.Mobile() {
		if mobileFrontend(ctx) {
			return nil, storage.ErrForbidden
		}
		if err := h.root.RequireWorkspacePanel(ctx, key, identity); err != nil {
			return nil, err
		}
	}
	surface, err := h.AttachDialogSurface(ctx, key, identity, readOnly || contract.IsReadOnly(ctx), present)
	if err != nil {
		return nil, err
	}
	surface.transport = transport
	ready := false
	defer func() {
		if !ready {
			surface.Close()
		}
	}()
	var declaration *contract.PluginView
	for _, view := range surface.source.declaration.Views {
		if view.Key == identity.ViewKey {
			copy := view
			declaration = &copy
			break
		}
	}
	if declaration == nil || !supportsMount(*declaration, identity.Mount()) || !h.supports(ctx, surface.source.declaration.Environments, declaration.Environments) {
		return nil, errUIUnavailable
	}
	surface.source.busy.Add(1)
	defer surface.source.finishCall()
	if surface.source.declaration.Runtime == "ecmascript" && surface.source.record.Source() != storage.PluginBundled {
		if _, err := surface.source.runtime(ctx); err != nil {
			if errors.Is(err, runner.ErrExecution) {
				surface.source.failRuntime()
			}
			return nil, err
		}
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	session, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	hub := h.background
	hub.mu.Lock()
	if hub.closed || surface.closed.Load() || surface.source.closed.Load() || hub.viewGeneration >= 9007199254740991 {
		hub.mu.Unlock()
		return nil, errUIUnavailable
	}
	hub.viewGeneration++
	lease := &ViewLease{surface: surface, id: id, session: session, generation: hub.viewGeneration, declaration: *declaration}
	lease.lastSeen.Store(time.Now().UnixNano())
	surface.view = lease
	hub.views[id] = lease
	hub.mu.Unlock()
	if err := surface.current(ctx); err != nil {
		return nil, err
	}
	ready = true
	return lease, nil
}
func (lease *ViewLease) Describe(ctx context.Context) (ViewDescription, error) {
	if err := lease.surface.current(ctx); err != nil {
		return ViewDescription{}, err
	}
	lease.lastSeen.Store(time.Now().UnixNano())
	hub := lease.surface.source.host.background
	hub.mu.Lock()
	revision := lease.contentRevision
	hub.mu.Unlock()
	if revision >= 9007199254740991 {
		return ViewDescription{}, errUIUnavailable
	}
	identity := lease.surface.identity
	lease.surface.mu.Lock()
	defer lease.surface.mu.Unlock()
	dialog := ""
	if len(lease.surface.presented) > 0 {
		dialog = lease.surface.presented[0].id
	}
	var navigation *ViewNavigation
	if n := lease.surface.navigation; n != nil && !n.completed {
		copy := n.description
		navigation = &copy
	}
	capabilities := []string{}
	for _, capability := range lease.surface.source.declaration.RequiredCapabilities {
		if slices.Contains(lease.surface.source.host.environment(lease.context(ctx)).Capabilities, capability) {
			capabilities = append(capabilities, capability)
		}
	}
	return ViewDescription{ClientCapabilities: capabilities, Resources: slices.Clone(lease.declaration.Resources), Navigation: navigation, ContentRevision: revision, SurfaceID: lease.id, SessionID: lease.session, Generation: lease.generation, ModuleKey: lease.surface.source.record.Key(), ViewKey: identity.ViewKey, Mount: identity.Mount(), CardID: identity.CardID(), WorkspaceID: identity.WorkspaceID, PanelID: identity.PanelID, Entry: lease.declaration.Entry, ReadOnly: lease.surface.readOnly, DialogRequestID: dialog, Kind: lease.declaration.Kind, HasContextMenu: len(lease.declaration.Menus) > 0, TrustedBuiltin: lease.surface.source.record.Source() == storage.PluginBundled && lease.surface.source.host.available(lease.surface.source.record)}, nil
}
func (lease *ViewLease) Resource(ctx context.Context, name string) (string, []byte, error) {
	if err := lease.surface.current(ctx); err != nil {
		return "", nil, err
	}
	if !contract.ResourcePath(name) || !slices.Contains(lease.declaration.Resources, name) {
		return "", nil, storage.ErrForbidden
	}
	source := lease.surface.source
	pkg, err := source.host.packageFor(ctx, source.record)
	if err != nil {
		return "", nil, err
	}
	content, ok := pkg.Resource(name)
	if !ok {
		return "", nil, storage.ErrIncompatible
	}
	if err := lease.surface.current(ctx); err != nil {
		return "", nil, err
	}
	return contract.WebResourceMIME(name), content, nil
}
func (lease *ViewLease) context(ctx context.Context) context.Context {
	return lease.interactionContext(lease.surface.queryContext(ctx))
}
func (lease *ViewLease) interactionContext(ctx context.Context) context.Context {
	ctx = broker.WithTransport(ctx, "")
	if lease.surface.readOnly {
		ctx = contract.WithReadOnly(ctx)
	}
	ctx = context.WithValue(ctx, pluginBindingKey{}, lease.surface.source)
	return broker.WithCurrent(context.WithValue(ctx, dialogSurfaceKey{}, lease.surface), lease.surface.current)
}
func (lease *ViewLease) api() *broker.Broker {
	source := lease.surface.source
	return source.host.directory.Bind(source.session, func(d broker.Descriptor) bool {
		return d.Provider == source.record.Key() && (d.APIContractKey != "" || slices.Contains(lease.declaration.Operations, d.OperationKey)) || d.Provider == "" && (d.OperationID == "identity.allocate" || d.OperationID == "system.status" || d.OperationID == "system.environment" || d.OperationID == "system.links.open" || strings.HasPrefix(d.OperationID, "files.") || strings.HasPrefix(d.OperationID, "data.") || strings.HasPrefix(d.OperationID, "config."))
	})
}
func (lease *ViewLease) Discover(ctx context.Context) []broker.Descriptor {
	return lease.api().Discover(lease.context(ctx))
}
func (lease *ViewLease) Invoke(ctx context.Context, id string, input json.RawMessage) (any, error) {
	return lease.api().Invoke(lease.context(ctx), id, input)
}
func (lease *ViewLease) Close() { lease.surface.Close() }

func (h *Host) expireBrowserViews() {
	h.background.mu.Lock()
	expired := []*ViewLease{}
	for _, lease := range h.background.views {
		if strings.HasPrefix(lease.surface.frontend, "browser-") && time.Since(time.Unix(0, lease.lastSeen.Load())) > 5*time.Minute {
			expired = append(expired, lease)
		}
	}
	h.background.mu.Unlock()
	for _, lease := range expired {
		lease.Close()
	}
}

func (h *Host) view(id string) (*ViewLease, error) {
	h.background.mu.Lock()
	lease := h.background.views[id]
	h.background.mu.Unlock()
	if lease == nil {
		return nil, errUIUnavailable
	}
	return lease, nil
}

func (h *Host) clientView(ctx context.Context, id string) (*ViewLease, error) {
	lease, err := h.view(id)
	if err != nil {
		return nil, err
	}
	if !lease.surface.ownedBy(ctx) {
		return nil, storage.ErrForbidden
	}
	lease.lastSeen.Store(time.Now().UnixNano())
	return lease, nil
}

type viewInvocation struct {
	SurfaceID   string          `json:"surfaceId"`
	OperationID string          `json:"operationId"`
	Input       json.RawMessage `json:"input"`
}

func (h *Host) invokeView(ctx context.Context, request viewInvocation, generation int64) (any, error) {
	if request.Input == nil || !contract.IsID(request.SurfaceID) {
		return nil, errors.New("invalid_argument")
	}
	lease, err := h.clientView(ctx, request.SurfaceID)
	if err != nil {
		return nil, err
	}
	source := lease.surface.source
	key := source.record.Key()
	operation, declared := source.declaration.Operation(strings.TrimPrefix(request.OperationID, key+"/"))
	owned := declared && request.OperationID == operationID(key, operation.Key)
	var value any
	if generation != 0 {
		if lease.generation != generation || lease.surface.identity.Mount() != "mobileBento" || lease.surface.readOnly ||
			lease.declaration.Kind != "component" || source.record.Source() != storage.PluginBundled || !h.available(source.record) ||
			!owned || !slices.Contains(lease.declaration.Operations, operation.Key) {
			return nil, storage.ErrForbidden
		}
		value, err = lease.api().Invoke(lease.interactionContext(ctx), request.OperationID, request.Input)
	} else {
		value, err = lease.Invoke(ctx, request.OperationID, request.Input)
	}
	return broker.CallEffect{Value: value, MayWrite: owned && operation.DomainOperationKey == "write", Current: lease.surface.current}, err
}

func (h *Host) viewDefinitions() []broker.Definition {
	return append(h.viewMenuDefinitions(), []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.views.open", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Key         string `json:"key"`
				PluginKey   string `json:"pluginKey"`
				ViewKey     string `json:"viewKey"`
				Mount       string `json:"mount"`
				CardID      string `json:"cardId"`
				WorkspaceID string `json:"workspaceId"`
				PanelID     string `json:"panelId"`
				Dialogs     bool   `json:"dialogs,omitempty"`
			}
			var fields map[string]json.RawMessage
			if contract.Decode(input, &request) != nil || contract.Decode(input, &fields) != nil || !contract.PluginKey(request.ViewKey) || string(fields["dialogs"]) == "null" {
				return nil, errors.New("invalid_argument")
			}
			for key := range fields {
				switch key {
				case "key", "pluginKey", "viewKey", "mount", "cardId", "workspaceId", "panelId", "dialogs":
				default:
					return nil, errors.New("invalid_argument")
				}
			}
			if fields["mount"] == nil {
				request.Mount = "desktop"
			}
			var identity storage.DialogIdentity
			pluginKey := request.PluginKey
			switch request.Mount {
			case "desktop":
				if fields["pluginKey"] != nil || !contract.PluginKey(request.Key) || fields["cardId"] != nil || !contract.IsID(request.WorkspaceID) || !contract.IsID(request.PanelID) {
					return nil, errors.New("invalid_argument")
				}
				pluginKey = request.Key
				identity = storage.DialogIdentity{WorkspaceID: request.WorkspaceID, PanelID: request.PanelID, ViewKey: request.ViewKey}
			case "mobilePrimary", "mobileBento":
				if fields["key"] != nil || !contract.PluginKey(pluginKey) || fields["workspaceId"] != nil || fields["panelId"] != nil ||
					request.Mount == "mobilePrimary" && fields["cardId"] != nil || request.Mount == "mobileBento" && !contract.IsID(request.CardID) {
					return nil, errors.New("invalid_argument")
				}
				identity = storage.MobileViewIdentity(request.ViewKey, strings.ToLower(request.CardID))
			default:
				return nil, errors.New("invalid_argument")
			}
			var present func(*DialogContent)
			if request.Dialogs {
				present = func(*DialogContent) {}
			}
			lease, err := h.openView(ctx, pluginKey, identity, contract.IsReadOnly(ctx), present, request.Dialogs)
			if err != nil {
				return nil, err
			}
			description, err := lease.Describe(ctx)
			if err != nil {
				lease.Close()
			}
			return description, err
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.describe", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			lease, err := h.viewInput(ctx, input)
			if err != nil {
				return nil, err
			}
			return lease.Describe(ctx)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.discover", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			lease, err := h.viewInput(ctx, input)
			if err != nil {
				return nil, err
			}
			if err := lease.surface.current(ctx); err != nil {
				return nil, err
			}
			return lease.Discover(ctx), nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.close", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			lease, err := h.viewInput(ctx, input)
			if errors.Is(err, errUIUnavailable) {
				return nil, nil
			}
			if err != nil {
				return nil, err
			}
			lease.Close()
			return nil, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.resource", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				SurfaceID string `json:"surfaceId"`
				Path      string `json:"path"`
				Offset    int64  `json:"offset,omitempty"`
			}
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			lease, err := h.clientView(ctx, request.SurfaceID)
			if err != nil {
				return nil, err
			}
			mime, body, err := lease.Resource(ctx, request.Path)
			if err != nil {
				return nil, err
			}
			if request.Offset < 0 || request.Offset > int64(len(body)) {
				return nil, errors.New("invalid_argument")
			}
			end := min(request.Offset+65536, int64(len(body)))
			var next *int64
			if end < int64(len(body)) {
				next = &end
			}
			return map[string]any{"mime": mime, "offset": request.Offset, "totalBytes": len(body), "nextOffset": next, "contentBase64": base64.StdEncoding.EncodeToString(body[request.Offset:end])}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.invoke", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request viewInvocation
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			return h.invokeView(ctx, request, 0)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.views.interact", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				viewInvocation
				Generation int64 `json:"generation"`
			}
			if contract.Decode(input, &request) != nil || request.Generation < 1 {
				return nil, errors.New("invalid_argument")
			}
			return h.invokeView(ctx, request.viewInvocation, request.Generation)
		}},
	}...)
}
func (h *Host) viewInput(ctx context.Context, input json.RawMessage) (*ViewLease, error) {
	var request struct {
		SurfaceID string `json:"surfaceId"`
	}
	if contract.Decode(input, &request) != nil || !contract.IsID(request.SurfaceID) {
		return nil, errors.New("invalid_argument")
	}
	return h.clientView(ctx, request.SurfaceID)
}
