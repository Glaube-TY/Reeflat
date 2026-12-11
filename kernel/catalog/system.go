package catalog

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"image/png"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) systemAccess(ctx context.Context, capability string, write bool) (func(context.Context) error, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if caller == nil || caller.host != h || !slices.Contains(caller.declaration.RequiredCapabilities, capability) {
		return nil, storage.ErrForbidden
	}
	current := caller.current
	if write {
		if contract.IsReadOnly(ctx) {
			return nil, storage.ErrForbidden
		}
		surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
		if scope, explicit := nativePanelEffect(ctx, caller, capability); explicit {
			current = scope.current
		} else if surface == nil || surface.source != caller || surface.view == nil {
			return nil, errUIUnavailable
		} else if surface.readOnly {
			return nil, storage.ErrForbidden
		} else {
			current = func(now context.Context) error { return errors.Join(caller.current(now), surface.current(now)) }
		}
	}
	if err := current(ctx); err != nil {
		return nil, err
	}
	if !slices.Contains(h.environment(ctx).Capabilities, capability) {
		return nil, runner.ErrUnavailable
	}
	return current, nil
}
func (h *Host) systemApplications(ctx context.Context) ([]platform.Application, error) {
	apps, err := h.system.Applications(ctx)
	if err != nil {
		return nil, err
	}
	if len(apps) > 4096 {
		return nil, storage.ErrBodyTooLarge
	}
	seen := map[string]bool{}
	for _, app := range apps {
		if !platform.ValidSystemText(app.ApplicationKey, 2048) || !platform.ValidSystemText(app.DisplayName, 512) || seen[app.ApplicationKey] {
			return nil, runner.ErrUnavailable
		}
		seen[app.ApplicationKey] = true
	}
	apps = slices.Clone(apps)
	sort.SliceStable(apps, func(i, j int) bool {
		order := slices.Compare(utf16.Encode([]rune(apps[i].DisplayName)), utf16.Encode([]rune(apps[j].DisplayName)))
		if order == 0 {
			return apps[i].ApplicationKey < apps[j].ApplicationKey
		}
		return order < 0
	})
	return apps, nil
}
func (h *Host) systemDefinitions() []broker.Definition {
	return []broker.Definition{
		h.managedFileDefinition(),
		{Descriptor: broker.Descriptor{OperationID: "system.files.open-outcome", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.explicitNativeOutcome(ctx, input, []string{"notes", "tasks"}, []string{"system.files.open"})
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.launch.outcome", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.explicitNativeOutcome(ctx, input, []string{"launcher"}, launcherNativeMethods)
		}},
		h.websiteIconDefinition(),
		h.normalizeIconDefinition(),
		{Descriptor: broker.Descriptor{OperationID: "system.applications.list", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.applications.read", false)
			if err != nil {
				return nil, err
			}
			var args struct {
				Query  string `json:"query"`
				Offset *int   `json:"offset"`
				Limit  *int   `json:"limit"`
			}
			if !systemInput(input, &args, "query", "offset", "limit") || !utf8.ValidString(args.Query) || len(utf16.Encode([]rune(args.Query))) > 512 {
				return nil, platform.ErrInvalid
			}
			offset, limit := 0, 5
			if args.Offset != nil {
				offset = *args.Offset
			}
			if args.Limit != nil {
				limit = *args.Limit
			}
			if offset < 0 || offset > 4096 || limit < 1 || limit > 20 {
				return nil, platform.ErrInvalid
			}
			apps, err := h.systemApplications(ctx)
			if err != nil {
				return nil, err
			}
			found := []platform.Application{}
			query := strings.ToLower(args.Query)
			for _, app := range apps {
				if strings.Contains(strings.ToLower(app.DisplayName), query) {
					found = append(found, app)
				}
			}
			items := []platform.Application{}
			for i := offset; i < len(found) && len(items) < limit; i++ {
				candidate := append(items, found[i])
				encoded, err := contract.MarshalJSON(candidate)
				if err != nil || len(encoded) > 6144 {
					if len(items) == 0 {
						return nil, storage.ErrBodyTooLarge
					}
					break
				}
				items = candidate
			}
			var next *int
			if offset+len(items) < len(found) {
				value := offset + len(items)
				next = &value
			}
			return broker.CallEffect{Value: map[string]any{"items": items, "nextOffset": next}, Current: current}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.applications.icon", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.applications.read", false)
			if err != nil {
				return nil, err
			}
			var args struct {
				ApplicationKey string `json:"applicationKey"`
				PixelSize      *int   `json:"pixelSize"`
			}
			if !systemInput(input, &args, "applicationKey", "pixelSize") || !platform.ValidSystemText(args.ApplicationKey, 2048) {
				return nil, platform.ErrInvalid
			}
			size := 24
			if args.PixelSize != nil {
				size = *args.PixelSize
			}
			if !platform.ValidResourceIconSize(size) {
				return nil, platform.ErrInvalid
			}
			if err := h.requireSystemApplication(ctx, args.ApplicationKey); err != nil {
				return nil, err
			}
			icon, err := h.system.ApplicationIcon(ctx, args.ApplicationKey, size)
			if err != nil {
				return nil, err
			}
			value, err := systemIconValue(icon)
			if err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: value, Current: current}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.applications.open", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.applications.open", true)
			if err != nil {
				return nil, err
			}
			var args struct {
				ApplicationKey string `json:"applicationKey"`
			}
			if !systemInput(input, &args, "applicationKey") || !platform.ValidSystemText(args.ApplicationKey, 2048) {
				return nil, platform.ErrInvalid
			}
			if err := h.requireSystemApplication(ctx, args.ApplicationKey); err != nil {
				return nil, err
			}
			return h.executeSystem(ctx, "system.applications.open", input, current, func(call context.Context) error { return h.system.OpenApplication(call, args.ApplicationKey) })
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.links.open", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.links.open", true)
			if err != nil {
				return nil, err
			}
			var args struct {
				URI string `json:"uri"`
			}
			if !systemInput(input, &args, "uri") || !platform.ValidLink(args.URI) {
				return nil, platform.ErrInvalid
			}
			if frontend := h.environment(ctx).Frontend; frontend == "browser-desktop" || frontend == "browser-mobile" || frontend == "mobile" {
				return map[string]any{"uri": args.URI, "state": "client-required"}, nil
			}
			return h.executeSystem(ctx, "system.links.open", input, current, func(call context.Context) error { return h.system.OpenLink(call, args.URI) })
		}},
	}
}
func (h *Host) requireSystemApplication(ctx context.Context, key string) error {
	apps, err := h.systemApplications(ctx)
	if err != nil {
		return err
	}
	if !slices.ContainsFunc(apps, func(app platform.Application) bool { return app.ApplicationKey == key }) {
		return storage.ErrNotFound
	}
	return nil
}

func systemIconValue(icon []byte) (any, error) {
	if len(icon) == 0 || len(icon) > platform.MaxResourceIconBytes {
		return nil, nil
	}
	config, err := png.DecodeConfig(bytes.NewReader(icon))
	if err != nil || config.Width < 1 || config.Height < 1 || config.Width > 256 || config.Height > 256 {
		return nil, runner.ErrUnavailable
	}
	return map[string]any{"pngBase64": base64.StdEncoding.EncodeToString(icon)}, nil
}

func systemInput(input json.RawMessage, target any, allowed ...string) bool {
	var fields map[string]json.RawMessage
	if len(input) > 16384 || contract.Decode(input, &fields) != nil || fields == nil {
		return false
	}
	for key := range fields {
		if !slices.Contains(allowed, key) {
			return false
		}
	}
	return contract.Decode(input, target) == nil
}

func (h *Host) executeSystem(ctx context.Context, method string, input json.RawMessage, current func(context.Context) error, dispatch func(context.Context) error) (any, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if scope, explicit := nativePanelEffect(ctx, caller, method); explicit {
		result, err := h.executeSystemForPanel(ctx, method, input, scope.identity, scope.requestID, current, dispatch)
		if effect, ok := result.(broker.CallEffect); ok {
			effect.Value = nil
			return effect, err
		}
		return result, err
	}
	surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
	if surface == nil {
		return nil, storage.ErrForbidden
	}
	return h.executeSystemForPanel(ctx, method, input, surface.identity, "", current, dispatch)
}

func (h *Host) executeSystemForPanel(ctx context.Context, method string, input json.RawMessage, identity storage.DialogIdentity, requestID string, current func(context.Context) error, dispatch func(context.Context) error) (any, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if caller == nil {
		return nil, storage.ErrForbidden
	}
	ctx = broker.WithCurrent(ctx, current)
	if err := broker.CheckCurrent(ctx); err != nil {
		return nil, err
	}
	invocation := requestID
	if invocation == "" {
		var err error
		invocation, err = broker.SystemInvocation(ctx)
		if err != nil {
			return nil, err
		}
	}
	var mu sync.Mutex
	var action *storage.SystemAction
	replayed := false
	prepared := false
	prepare := func(call context.Context) error {
		mu.Lock()
		defer mu.Unlock()
		if prepared {
			return storage.ErrForbidden
		}
		prepared = true
		var retained *storage.SystemAction
		var err error
		if requestID == "" {
			retained, err = caller.session.BeginSystemAction(call, invocation, method, input, identity)
		} else {
			retained, replayed, err = caller.session.BeginExplicitSystemAction(call, invocation, method, input, identity)
		}
		if err != nil {
			return err
		}
		action = retained
		broker.AddSystemReceipt(call, broker.SystemReceipt{InstallationID: caller.record.ID(), RequestID: action.RequestID})
		// Once retained, an uncertain dispatch is never silently resent.
		if err := broker.CheckCurrent(call); err != nil {
			return errors.Join(storage.ErrUnknown, err)
		}
		return nil
	}
	if method == "system.resources.menu" || method == "system.desktop.menu" || method == "system.programs.menu" {
		ctx = broker.WithSystemDispatch(ctx, prepare)
	} else if err := prepare(ctx); err != nil {
		return nil, err
	}
	if replayed {
		switch action.State {
		case "accepted":
			return broker.CallEffect{Value: map[string]any{"requestId": requestID, "outcome": "confirmed"}, MayWrite: true, Current: current}, nil
		case "rejected":
			return nil, errors.New(action.Error)
		default:
			return nil, storage.ErrUnknown
		}
	}
	err := dispatch(ctx)
	mu.Lock()
	retained := action
	mu.Unlock()
	if retained == nil {
		if errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded) || errors.Is(err, runner.ErrLimit) {
			err = platform.ErrUnavailable
		}
		return broker.CallEffect{Value: nil, Current: current}, err
	}
	state, code := "accepted", ""
	if err != nil {
		code = broker.ErrorCode(err)
		switch code {
		case "invalid_argument", "forbidden", "not_found", "capability_unavailable", "body_too_large":
			state = "rejected"
		default:
			return nil, errors.Join(storage.ErrUnknown, err)
		}
	}
	observation, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	if saved := h.root.CompleteSystemAction(observation, caller.record, retained.RequestID, state, code); saved != nil {
		return nil, errors.Join(storage.ErrUnknown, saved)
	}
	var result any
	if requestID != "" && err == nil {
		result = map[string]any{"requestId": requestID, "outcome": "confirmed"}
	}
	return broker.CallEffect{Value: result, MayWrite: true, Current: current}, err
}
