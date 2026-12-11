package catalog

import (
	"context"
	"encoding/json"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type nativePanelKey struct{}

var launcherNativeMethods = []string{"system.desktop.open", "system.resources.open", "system.links.open", "system.applications.open", "system.programs.open"}

type nativePanelCall struct {
	source    *binding
	identity  storage.DialogIdentity
	requestID string
	methods   []string
}

func (scope nativePanelCall) current(ctx context.Context) error {
	if err := scope.source.current(ctx); err != nil {
		return err
	}
	return scope.source.host.root.RequireWorkspacePanel(ctx, scope.source.record.Key(), scope.identity)
}

func (source *binding) nativePanel(ctx context.Context, operation string, input json.RawMessage) (context.Context, error) {
	if source.record.Source() != storage.PluginBundled {
		return ctx, nil
	}
	var methods []string
	switch source.record.Key() + "/" + operation {
	case "launcher/launch":
		methods = launcherNativeMethods
	case "notes/asset-open", "tasks/asset-open":
		methods = []string{"system.files.open"}
	default:
		return ctx, nil
	}
	var fields map[string]json.RawMessage
	var identity storage.DialogIdentity
	var requestID string
	if contract.Decode(input, &fields) != nil {
		return ctx, platform.ErrInvalid
	}
	if _, requested := fields["panel"]; !requested {
		return ctx, nil
	}
	if source.host.environment(ctx).Frontend != "desktop" || source.host.system == nil {
		return ctx, runner.ErrUnavailable
	}
	if contract.Decode(fields["panel"], &identity) != nil || contract.Decode(fields["requestId"], &requestID) != nil || !contract.IsID(requestID) {
		return ctx, platform.ErrInvalid
	}
	scope := nativePanelCall{source: source, identity: identity, requestID: requestID, methods: methods}
	if err := scope.current(ctx); err != nil {
		return ctx, err
	}
	return broker.WithCurrent(context.WithValue(ctx, nativePanelKey{}, scope), scope.current), nil
}

func nativePanelEffect(ctx context.Context, source *binding, method string) (nativePanelCall, bool) {
	scope, ok := ctx.Value(nativePanelKey{}).(nativePanelCall)
	return scope, ok && scope.source == source && slices.Contains(scope.methods, method)
}
