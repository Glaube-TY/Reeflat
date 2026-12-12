package catalog

import (
	"bytes"
	"context"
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
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

var errUIUnavailable = errors.New("plugin_ui_unavailable")

type dialogSurfaceKey struct{}
type dialogDeliveryKey struct{}
type confirmedDialogKey struct{}
type dialogInputScope struct {
	source *binding
	input  *storage.ConfirmedDialogInput
}
type DialogSurface struct {
	life       context.Context
	cancel     context.CancelFunc
	source     *binding
	identity   storage.DialogIdentity
	readOnly   bool
	present    func(*DialogContent)
	closed     atomic.Bool
	mu         sync.Mutex
	active     *DialogContent
	view       *ViewLease
	transport  bool
	frontend   string
	clientID   string
	presented  []*DialogContent
	navigation *viewNavigation
}
type DialogResult struct {
	Value json.RawMessage
	Code  string
}
type DialogContent struct {
	surface                                  *DialogSurface
	id                                       string
	result                                   *DialogResult
	retention                                *storage.DialogRetention
	prompt                                   *contract.DialogPrompt
	mu                                       sync.Mutex
	queued, processing, cancelled, confirmed bool
	done                                     chan DialogResult
	completed                                atomic.Bool
}

func (h *Host) AttachDialogSurface(ctx context.Context, key string, identity storage.DialogIdentity, readOnly bool, present func(*DialogContent)) (*DialogSurface, error) {
	if !identity.Valid() {
		return nil, errors.New("invalid_argument")
	}
	frontend := h.environment(ctx).Frontend
	client := viewClient(ctx)
	if identity.Mobile() && (client == "" || frontend != "browser-mobile" && (frontend != "mobile" || h.backend != "android")) {
		return nil, storage.ErrForbidden
	}
	h.mu.Lock()
	source := h.bindings[key]
	h.mu.Unlock()
	if source == nil || source.current(ctx) != nil {
		return nil, errUIUnavailable
	}
	declared := !identity.Mobile() && identity.ViewKey == "settings" && len(source.declaration.Configuration) > 0
	for _, view := range source.declaration.Views {
		if view.Key == identity.ViewKey {
			declared = true
			if identity.Mobile() && !supportsMount(view, identity.Mount()) {
				return nil, storage.ErrForbidden
			}
		}
	}
	if !declared {
		return nil, errUIUnavailable
	}
	h.expireBrowserViews()
	if err := h.background.start(); err != nil {
		return nil, err
	}
	life, cancel := context.WithCancel(source.life)
	surface := &DialogSurface{clientID: client, frontend: frontend, source: source, identity: identity, readOnly: readOnly, present: present, life: life, cancel: cancel}
	attached := false
	defer func() {
		if !attached {
			cancel()
		}
	}()
	hub := h.background
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.closed || len(hub.surfaces) >= 16 || identity.Mount() == "mobileBento" && len(hub.surfaces) >= 15 {
		return nil, errUIUnavailable
	}
	for existing := range hub.surfaces {
		if identity.Mobile() {
			if existing.identity == identity && existing.source == source && existing.clientID == client {
				return nil, storage.ErrConflict
			}
			continue
		}
		if existing.identity == identity && !(strings.HasPrefix(existing.frontend, "browser-") && strings.HasPrefix(surface.frontend, "browser-")) {
			return nil, storage.ErrConflict
		}
	}
	hub.surfaces[surface] = true
	attached = true
	return surface, nil
}
func (surface *DialogSurface) current(ctx context.Context) error {
	if surface.closed.Load() {
		return errUIUnavailable
	}
	if !surface.ownedBy(ctx) {
		return storage.ErrForbidden
	}
	if err := surface.source.current(ctx); err != nil {
		return err
	}
	if surface.view != nil {
		if surface.identity.Mobile() {
			if !surface.source.host.supports(ctx, surface.source.declaration.Environments, surface.view.declaration.Environments) {
				return errUIUnavailable
			}
			return nil
		}
		return surface.source.host.root.RequireWorkspacePanel(ctx, surface.source.record.Key(), surface.identity)
	}
	return nil
}
func (surface *DialogSurface) queryContext(ctx context.Context) context.Context {
	if surface.identity.Mount() == "mobileBento" {
		return broker.WithViewQuery(ctx)
	}
	return ctx
}
func (surface *DialogSurface) Invoke(ctx context.Context, key string, input json.RawMessage) (any, error) {
	if err := surface.current(ctx); err != nil {
		return nil, err
	}
	if surface.readOnly {
		ctx = contract.WithReadOnly(ctx)
	}
	ctx = broker.WithCurrent(context.WithValue(surface.queryContext(ctx), dialogSurfaceKey{}, surface), surface.current)
	api := surface.source.host.directory.Bind(surface.source.session, func(d broker.Descriptor) bool { return d.Provider == surface.source.record.Key() })
	return api.Invoke(ctx, operationID(surface.source.record.Key(), key), input)
}
func (surface *DialogSurface) Close() {
	if surface.closed.Swap(true) {
		return
	}
	surface.cancel()
	hub := surface.source.host.background
	hub.mu.Lock()
	delete(hub.surfaces, surface)
	if surface.view != nil {
		delete(hub.views, surface.view.id)
	}
	hub.mu.Unlock()
	surface.mu.Lock()
	active := surface.active
	surface.mu.Unlock()
	if active != nil {
		active.cancel()
	}
}
func (content *DialogContent) Snapshot(ctx context.Context) (storage.DialogSnapshot, error) {
	return content.retention.Snapshot(ctx)
}
func (content *DialogContent) Done() <-chan DialogResult { return content.done }
func (content *DialogContent) SaveText(ctx context.Context, text json.RawMessage, title *json.RawMessage) error {
	if err := content.surface.current(ctx); err != nil {
		return err
	}
	content.mu.Lock()
	defer content.mu.Unlock()
	if content.queued || content.cancelled {
		return storage.ErrConflict
	}
	return content.retention.SaveText(ctx, text, title)
}
func (content *DialogContent) SaveValues(ctx context.Context, values json.RawMessage) error {
	if err := content.surface.current(ctx); err != nil {
		return err
	}
	content.mu.Lock()
	defer content.mu.Unlock()
	if content.queued || content.cancelled {
		return storage.ErrConflict
	}
	return content.retention.SaveValues(ctx, values)
}
func (content *DialogContent) input(confirmed bool, snapshot storage.DialogSnapshot) (json.RawMessage, error) {
	var values json.RawMessage
	if confirmed {
		if content.prompt.Kind == "form" {
			var raw map[string]json.RawMessage
			if json.Unmarshal(snapshot.Values, &raw) != nil {
				return nil, errors.New("invalid_argument")
			}
			typed, err := content.prompt.Inputs(raw, true)
			if err != nil {
				return nil, err
			}
			values, err = contract.MarshalJSON(typed)
			if err != nil {
				return nil, err
			}
		} else if content.prompt.Kind == "editor" {
			values = snapshot.Values
			var raw map[string]json.RawMessage
			if json.Unmarshal(values, &raw) != nil {
				return nil, errors.New("invalid_argument")
			}
			if title := raw["title"]; title != nil {
				text, err := contract.DecodeProtectedText(title, 512)
				if err != nil {
					return nil, err
				}
				if _, err := text.UTF8(); err != nil {
					return nil, err
				}
			}
		}
	}
	result, err := contract.MarshalJSON(struct {
		RequestID string          `json:"requestId"`
		Confirmed bool            `json:"confirmed"`
		Context   json.RawMessage `json:"context"`
		Values    json.RawMessage `json:"values,omitempty"`
	}{snapshot.RequestID, confirmed, snapshot.Context, values})
	if err != nil || len(result) > 16384 {
		return nil, storage.ErrBodyTooLarge
	}
	return result, nil
}
func (content *DialogContent) Submit(ctx context.Context, confirmed bool) error {
	return content.submit(ctx, confirmed, 0)
}
func (content *DialogContent) submit(ctx context.Context, confirmed bool, revision int64) error {
	if err := content.surface.current(ctx); err != nil {
		return err
	}
	content.mu.Lock()
	defer content.mu.Unlock()
	if content.queued || content.cancelled {
		return storage.ErrConflict
	}
	snapshot, err := content.retention.Snapshot(ctx)
	if err != nil {
		return err
	}
	if revision != 0 && revision != snapshot.Revision {
		return storage.ErrConflict
	}
	input, err := content.input(confirmed, snapshot)
	if err != nil {
		return err
	}
	var object struct {
		Value any `json:"value"`
	}
	if contract.Decode(append(append([]byte(`{"value":`), input...), '}'), &object) != nil {
		return errors.New("invalid_argument")
	}
	operation, ok := content.surface.source.declaration.Operation(snapshot.ResultOperation)
	if !ok || !operation.InputSchema.Accepts(object.Value) {
		return errors.New("invalid_argument")
	}
	if err := content.retention.Submit(ctx, confirmed); err != nil {
		return err
	}
	content.queued, content.confirmed = true, confirmed
	hub := content.surface.source.host.background
	hub.mu.Lock()
	if hub.closed || content.surface.closed.Load() {
		hub.mu.Unlock()
		content.cancelled = true
		return errUIUnavailable
	}
	hub.deliveries[content] = true
	hub.mu.Unlock()
	hub.wake()
	return nil
}
func (content *DialogContent) finish(result DialogResult) {
	if content.completed.Swap(true) {
		return
	}
	content.mu.Lock()
	content.result = &result
	content.mu.Unlock()
	content.done <- result
	close(content.done)
	surface := content.surface
	surface.mu.Lock()
	if surface.active == content {
		surface.active = nil
	}
	surface.mu.Unlock()
}
func (content *DialogContent) cancel() {
	content.mu.Lock()
	content.cancelled = true
	processing, queued := content.processing, content.queued
	choice := content.confirmed
	content.mu.Unlock()
	hub := content.surface.source.host.background
	hub.mu.Lock()
	delete(hub.deliveries, content)
	hub.mu.Unlock()
	if !processing {
		if queued {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			_ = content.retention.Unknown(ctx, &choice)
			cancel()
		}
		content.finish(DialogResult{Code: "capability_unavailable"})
	}
}
func (content *DialogContent) process() {
	hub := content.surface.source.host.background
	hub.mu.Lock()
	pending := hub.deliveries[content]
	if pending && content.surface.source.busy.Load() == 0 {
		delete(hub.deliveries, content)
	} else {
		hub.mu.Unlock()
		return
	}
	hub.mu.Unlock()
	content.mu.Lock()
	if content.cancelled {
		content.mu.Unlock()
		content.finish(DialogResult{Code: "capability_unavailable"})
		return
	}
	content.processing = true
	choice := content.confirmed
	content.mu.Unlock()
	source := content.surface.source
	source.busy.Add(1)
	defer source.finishCall()
	result := DialogResult{}
	succeeded := false
	defer func() {
		if recover() != nil {
			result.Code = "plugin_outcome_unknown"
		}
		if result.Code != "" {
			if succeeded {
				result.Code = "plugin_outcome_unknown"
			}
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			if err := content.retention.Unknown(ctx, &choice); err != nil {
				result.Code = "plugin_outcome_unknown"
			}
			cancel()
		}
		content.mu.Lock()
		content.processing = false
		content.mu.Unlock()
		content.finish(result)
	}()
	ctx := WithViewClient(platform.WithFrontend(source.life, content.surface.frontend), content.surface.clientID)
	ctx = broker.WithCurrent(context.WithValue(ctx, dialogSurfaceKey{}, content.surface), content.surface.current)
	ctx = context.WithValue(ctx, dialogDeliveryKey{}, content)
	snapshot, err := content.retention.Snapshot(ctx)
	if err != nil {
		result.Code = broker.ErrorCode(err)
		return
	}
	if content.surface.readOnly || snapshot.ReadOnly {
		ctx = contract.WithReadOnly(ctx)
	}
	if err := content.surface.current(ctx); err != nil {
		result.Code = broker.ErrorCode(err)
		return
	}
	input, err := content.input(choice, snapshot)
	if err != nil {
		result.Code = broker.ErrorCode(err)
		return
	}
	var text *storage.ConfirmedDialogInput
	if choice && content.prompt.Kind == "editor" {
		text, err = content.retention.ConfirmedInput(ctx)
		if err != nil {
			result.Code = broker.ErrorCode(err)
			return
		}
		defer text.Close()
		ctx = context.WithValue(ctx, confirmedDialogKey{}, &dialogInputScope{source, text})
	}
	api := source.host.directory.Bind(source.session, func(d broker.Descriptor) bool { return d.Provider == source.record.Key() })
	value, err := api.Invoke(ctx, operationID(source.record.Key(), snapshot.ResultOperation), input)
	if text != nil {
		text.Close()
	}
	if err != nil {
		result.Code = broker.ErrorCode(err)
		return
	}
	result.Value, err = contract.MarshalJSON(value)
	if err != nil {
		result.Code = "capability_unavailable"
		return
	}
	if err := content.surface.current(ctx); err != nil {
		result.Code = broker.ErrorCode(err)
		return
	}
	if choice && snapshot.CompletionOperation != "" {
		succeeded = true
		if _, err := api.Invoke(ctx, operationID(source.record.Key(), snapshot.CompletionOperation), result.Value); err != nil {
			result.Code = broker.ErrorCode(err)
			return
		}
		if err := content.surface.current(ctx); err != nil {
			result.Code = broker.ErrorCode(err)
			return
		}
	}
	if err := content.retention.Delivered(ctx, choice && snapshot.CompletionOperation != ""); err != nil {
		result.Code = broker.ErrorCode(err)
	}
}
func (surface *DialogSurface) open(ctx context.Context, request json.RawMessage) (any, error) {
	if surface.present == nil || surface.identity.Mount() == "mobileBento" && surface.readOnly {
		return nil, errUIUnavailable
	}
	source := surface.source
	if err := surface.current(ctx); err != nil {
		return nil, err
	}
	if !slices.Contains(source.declaration.RequiredCapabilities, "ui.dialog") {
		return nil, storage.ErrForbidden
	}
	var raw struct {
		Prompt              json.RawMessage `json:"prompt"`
		ResultOperation     string          `json:"resultOperation"`
		Context             json.RawMessage `json:"context"`
		CompletionOperation string          `json:"completionOperation,omitempty"`
	}
	var fields map[string]json.RawMessage
	if contract.Decode(request, &raw) != nil || contract.Decode(request, &fields) != nil || fields["prompt"] == nil || fields["resultOperation"] == nil || fields["context"] == nil || len(fields) != 3 && len(fields) != 4 {
		return nil, errors.New("invalid_argument")
	}
	if len(fields) == 4 && fields["completionOperation"] == nil {
		return nil, errors.New("invalid_argument")
	}
	prompt, err := contract.DecodeDialogPrompt(raw.Prompt)
	if err != nil {
		return nil, err
	}
	operation, ok := source.declaration.Operation(raw.ResultOperation)
	if !ok || contract.IsReadOnly(ctx) && operation.DomainOperationKey != "read" {
		return nil, storage.ErrForbidden
	}
	if raw.CompletionOperation != "" {
		completion, ok := source.declaration.Operation(raw.CompletionOperation)
		if !ok || raw.CompletionOperation == raw.ResultOperation || contract.IsReadOnly(ctx) && completion.DomainOperationKey != "read" {
			return nil, storage.ErrForbidden
		}
	}
	surface.mu.Lock()
	locked := true
	defer func() {
		if locked {
			surface.mu.Unlock()
		}
	}()
	if surface.active != nil {
		delivery, _ := ctx.Value(dialogDeliveryKey{}).(*DialogContent)
		if delivery != surface.active {
			return nil, storage.ErrConflict
		}
	}
	if surface.transport && len(surface.presented) >= 2 {
		return nil, errUIUnavailable
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	initial, err := prompt.InitialInputs()
	if err != nil {
		return nil, err
	}
	if prompt.Kind == "editor" {
		reference, _ := contract.MarshalJSON(storage.DialogTextReference{InputID: id, Revision: 1, ContentHash: strings.Repeat("0", 64)})
		initial["text"] = reference
	}
	values, _ := contract.MarshalJSON(initial)
	candidate := storage.DialogSnapshot{RequestID: id, Context: raw.Context, Values: values}
	probe := &DialogContent{surface: surface, prompt: prompt}
	// Check the original result schema before presenting an owned interaction.
	for _, choice := range []bool{true, false} {
		input, err := probe.input(choice, candidate)
		if err != nil {
			return nil, err
		}
		var object struct {
			Value any `json:"value"`
		}
		if contract.Decode(append(append([]byte(`{"value":`), input...), '}'), &object) != nil || !operation.InputSchema.Accepts(object.Value) {
			return nil, errors.New("invalid_argument")
		}
	}
	retention, err := source.session.BeginDialog(ctx, surface.identity, storage.DialogOpenRequest{RequestID: id, Prompt: prompt, ResultOperation: raw.ResultOperation, CompletionOperation: raw.CompletionOperation, Context: raw.Context, ReadOnly: surface.readOnly || contract.IsReadOnly(ctx)})
	if err != nil {
		return nil, err
	}
	content := &DialogContent{surface: surface, id: id, retention: retention, prompt: prompt, done: make(chan DialogResult, 1)}

	if surface.closed.Load() {
		return nil, errUIUnavailable
	}
	surface.active = content
	if surface.transport {
		surface.presented = append(surface.presented, content)
	}
	surface.mu.Unlock()
	locked = false
	surface.present(content)
	return map[string]any{"requestId": id}, nil
}
func (h *Host) dialogDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "ui.dialog.open", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			source, _ := ctx.Value(pluginBindingKey{}).(*binding)
			surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
			if source == nil || surface == nil || surface.source != source || source.host != h {
				return nil, errUIUnavailable
			}
			return surface.open(ctx, input)
		}},
		{Descriptor: broker.Descriptor{OperationID: "ui.view.context", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			source, _ := ctx.Value(pluginBindingKey{}).(*binding)
			surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
			if source == nil || surface == nil || surface.source != source || source.host != h {
				return nil, errUIUnavailable
			}
			if !bytes.Equal(input, []byte("null")) {
				return nil, errors.New("invalid_argument")
			}
			if err := surface.current(ctx); err != nil {
				return nil, err
			}
			identity := surface.identity
			result := map[string]any{"mount": identity.Mount(), "viewKey": identity.ViewKey}
			if !identity.Mobile() {
				result["workspaceId"], result["panelId"] = identity.WorkspaceID, identity.PanelID
			} else if identity.CardID() != "" {
				result["cardId"] = identity.CardID()
			}
			return result, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "files.upload.dialog", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			source, _ := ctx.Value(pluginBindingKey{}).(*binding)
			scope, _ := ctx.Value(confirmedDialogKey{}).(*dialogInputScope)
			if source == nil || scope == nil || scope.source != source || source.host != h {
				return nil, storage.ErrForbidden
			}
			var request storage.DialogFileWriteRequest
			var fields map[string]json.RawMessage
			if contract.Decode(input, &request) != nil || contract.Decode(input, &fields) != nil {
				return nil, errors.New("invalid_argument")
			}
			for _, key := range []string{"fileId", "requestId", "expectedRevision", "input"} {
				if fields[key] == nil {
					return nil, errors.New("invalid_argument")
				}
			}
			return scope.input.PrepareFileWrite(ctx, source.session, request)
		}},
	}
}
