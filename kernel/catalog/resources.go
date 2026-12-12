package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"path"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) resourceBinding(ctx context.Context, slot, capability string, write bool, panel *storage.DialogIdentity) (*platform.DirectoryGrant, func(context.Context) error, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
	if caller == nil || caller.host != h || !contract.PluginKey(slot) {
		return nil, nil, storage.ErrForbidden
	}
	identity := storage.DialogIdentity{}
	if panel != nil {
		if mobileFrontend(ctx) {
			return nil, nil, storage.ErrForbidden
		}
		identity = *panel
	} else {
		if surface == nil || surface.source != caller || surface.view == nil {
			return nil, nil, errUIUnavailable
		}
		identity = surface.identity
	}
	allowed := false
	for _, required := range caller.declaration.RequiredCapabilities {
		allowed = allowed || capability == required
	}
	if !allowed || write && (contract.IsReadOnly(ctx) || surface != nil && surface.readOnly) {
		return nil, nil, storage.ErrForbidden
	}
	if err := caller.current(ctx); err != nil {
		return nil, nil, err
	}
	if panel == nil {
		if err := surface.current(ctx); err != nil {
			return nil, nil, err
		}
	}
	grant, err := caller.session.ResourceBinding(ctx, identity, slot)
	if err != nil {
		return nil, nil, err
	}
	return grant, resourcePanelCurrent(caller, surface, identity, slot, grant, panel != nil), nil
}
func resourcePanelCurrent(caller *binding, surface *DialogSurface, identity storage.DialogIdentity, slot string, grant *platform.DirectoryGrant, scoped bool) func(context.Context) error {
	return func(now context.Context) error {
		if err := caller.current(now); err != nil {
			return err
		}
		if !scoped {
			if err := surface.current(now); err != nil {
				return err
			}
		}
		return caller.session.ResourceBindingCurrent(now, identity, slot, grant)
	}
}
func resourceBindingValue(grant *platform.DirectoryGrant) any {
	if grant == nil {
		return map[string]any{"bound": false, "displayName": nil, "state": nil, "hideWindowsShortcutFiles": false, "launchableOnly": false}
	}
	return map[string]any{"bound": true, "displayName": grant.DisplayName, "state": grant.AuthorizationID, "hideWindowsShortcutFiles": grant.Options.HideWindowsShortcutFiles, "launchableOnly": grant.Options.LaunchableOnly}
}
func resourceCurrent(caller *binding, surface *DialogSurface, slot string, grant *platform.DirectoryGrant) func(context.Context) error {
	return func(now context.Context) error {
		if err := errors.Join(caller.current(now), surface.current(now)); err != nil {
			return err
		}
		return caller.session.ResourceBindingCurrent(now, surface.identity, slot, grant)
	}
}

func (h *Host) explicitNativeCaller(ctx context.Context, providers ...string) (*binding, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if caller == nil || caller.host != h || !slices.Contains(providers, caller.record.Key()) || caller.record.Source() != storage.PluginBundled ||
		contract.IsReadOnly(ctx) {
		return nil, storage.ErrForbidden
	}
	return caller, caller.current(ctx)
}

func (h *Host) explicitNativeOutcome(ctx context.Context, input json.RawMessage, providers, methods []string) (any, error) {
	caller, err := h.explicitNativeCaller(ctx, providers...)
	if err != nil {
		return nil, err
	}
	var args struct {
		RequestID string `json:"requestId"`
	}
	if !systemInput(input, &args, "requestId") || !contract.IsID(args.RequestID) {
		return nil, platform.ErrInvalid
	}
	actions, err := h.root.SystemActions(ctx, caller.record)
	if err != nil {
		return nil, err
	}
	for _, action := range actions {
		if action.InvocationID != args.RequestID || !slices.Contains(methods, action.Method) {
			continue
		}
		outcome := "unknown"
		if action.State == "accepted" {
			outcome = "confirmed"
		} else if action.State == "rejected" {
			outcome = "rejected"
		}
		if outcome != "unknown" && !action.Observed {
			if err := h.root.ObserveSystemActions(ctx, caller.record, []string{action.RequestID}, false); err != nil {
				return nil, err
			}
		}
		return broker.CallEffect{Value: map[string]any{"requestId": args.RequestID, "outcome": outcome, "error": action.Error}, Current: caller.current}, nil
	}
	return map[string]any{"requestId": args.RequestID, "outcome": "unknown"}, nil
}

func validResourcePage(page platform.ResourcePage, parent string, offset, limit int) bool {
	if page.Items == nil || len(page.Items) > limit || len(page.Items) > 4096-offset {
		return false
	}
	if page.NextOffset != nil && (len(page.Items) == 0 || *page.NextOffset != offset+len(page.Items) || *page.NextOffset >= 4096) {
		return false
	}
	seen := map[string]bool{}
	for _, entry := range page.Items {
		relativeParent := path.Dir(entry.EntryKey)
		if relativeParent == "." {
			relativeParent = ""
		}
		if !platform.ResourceEntryKey(entry.EntryKey) || relativeParent != parent || entry.DisplayName != path.Base(entry.EntryKey) || seen[entry.EntryKey] || entry.Kind != "file" && entry.Kind != "directory" || entry.Size != nil && (*entry.Size < 0 || *entry.Size > 9007199254740991 || entry.Kind != "file") {
			return false
		}
		seen[entry.EntryKey] = true
	}
	encoded, err := contract.MarshalJSON(page.Items)
	return err == nil && len(encoded) <= 6144
}

func (h *Host) resourceDefinitions() []broker.Definition {
	return append(append(append(h.panelPreferencesDefinitions(), h.desktopDefinitions()...), h.programDefinitions()...), []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "system.resources.menu", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot     string `json:"slot"`
				EntryKey string `json:"entryKey"`
			}
			if !systemInput(input, &args, "slot", "entryKey") || !platform.ResourceEntryKey(args.EntryKey) {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.context-menu", true, nil)
			if err != nil {
				return nil, err
			}
			if grant == nil {
				return nil, storage.ErrNotFound
			}
			native, ok := h.system.(platform.ResourceContextMenu)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			evidence, err := contract.MarshalJSON(storage.ResourceActionInput{Slot: args.Slot, EntryKey: args.EntryKey, AuthorizationID: grant.AuthorizationID})
			if err != nil {
				return nil, err
			}
			return h.executeSystem(ctx, "system.resources.menu", evidence, current, func(call context.Context) error {
				surface := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
				waitContext, cancel := context.WithCancel(call)
				stop := context.AfterFunc(surface.life, cancel)
				defer cancel()
				defer stop()
				return runner.WaitForInteraction(waitContext, func(wait context.Context) error {
					_, err := native.ShowResourceContextMenu(wait, *grant, args.EntryKey)
					return err
				})
			})
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.open", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot      string                  `json:"slot"`
				EntryKey  string                  `json:"entryKey"`
				Panel     *storage.DialogIdentity `json:"panel,omitempty"`
				State     string                  `json:"state,omitempty"`
				RequestID string                  `json:"requestId,omitempty"`
			}
			if !systemInput(input, &args, "slot", "entryKey", "panel", "state", "requestId") || !platform.ResourceEntryKey(args.EntryKey) {
				return nil, platform.ErrInvalid
			}
			if args.Panel != nil {
				caller, err := h.explicitNativeCaller(ctx, "files", "launcher")
				if err != nil {
					return nil, err
				}
				if caller.record.Key() == "launcher" {
					scope, explicit := nativePanelEffect(ctx, caller, "system.resources.open")
					if !explicit || scope.identity != *args.Panel || scope.requestID != args.RequestID {
						return nil, storage.ErrForbidden
					}
				}
				if !contract.IsID(args.State) || !contract.IsID(args.RequestID) {
					return nil, platform.ErrInvalid
				}
			} else if args.State != "" || args.RequestID != "" {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.open", true, args.Panel)
			if err != nil {
				return nil, err
			}
			if grant == nil {
				return nil, storage.ErrNotFound
			}
			if args.Panel != nil && args.State != grant.AuthorizationID {
				return nil, storage.ErrConflict
			}
			native, ok := h.system.(platform.ResourceOpener)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			evidence, err := contract.MarshalJSON(storage.ResourceActionInput{Slot: args.Slot, EntryKey: args.EntryKey, AuthorizationID: grant.AuthorizationID})
			if err != nil {
				return nil, err
			}
			open := func(call context.Context) error { return native.OpenResourceEntry(call, *grant, args.EntryKey) }
			if args.Panel != nil {
				return h.executeSystemForPanel(ctx, "system.resources.open", evidence, *args.Panel, args.RequestID, current, open)
			}
			return h.executeSystem(ctx, "system.resources.open", evidence, current, open)
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.open-outcome", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.explicitNativeOutcome(ctx, input, []string{"files"}, []string{"system.resources.open"})
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.select", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot string `json:"slot"`
			}
			if !systemInput(input, &args, "slot") {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.select", true, nil)
			if err != nil {
				return nil, err
			}
			selector, ok := h.system.(platform.ResourceSelector)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			caller := ctx.Value(pluginBindingKey{}).(*binding)
			surface := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
			request := platform.ResourceSelection{PluginKey: caller.record.Key(), NameEN: caller.declaration.Name["en"], NameZH: caller.declaration.Name["zh"]}
			for _, cap := range caller.declaration.RequiredCapabilities {
				request.Open = request.Open || cap == "system.resources.open"
				request.ContextMenu = request.ContextMenu || cap == "system.resources.context-menu"
			}
			waitContext, cancel := context.WithCancel(broker.WithCurrent(ctx, current))
			stop := context.AfterFunc(surface.life, cancel)
			defer cancel()
			defer stop()
			var next *platform.DirectoryGrant
			err = runner.WaitForInteraction(waitContext, func(wait context.Context) error {
				var err error
				next, err = selector.SelectResourceDirectory(wait, request)
				return err
			})
			if err != nil {
				return nil, err
			}
			if err := current(ctx); err != nil {
				return nil, err
			}
			if next == nil {
				return broker.CallEffect{Value: map[string]any{"cancelled": true}, Current: current}, nil
			}
			if !platform.ValidDirectoryGrant(*next) {
				return nil, runner.ErrUnavailable
			}
			// A fresh authorization prevents clear/reselect of the same directory from reviving old calls.
			selected := *next
			selected.AuthorizationID, err = contract.NewID()
			if err != nil {
				return nil, err
			}
			next = &selected
			if err := caller.session.SetResourceBinding(ctx, surface.identity, args.Slot, grant, next); err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: map[string]any{"cancelled": false}, MayWrite: true, Current: resourceCurrent(caller, surface, args.Slot, next)}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.options", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot       string                  `json:"slot"`
				State      string                  `json:"state"`
				Hide       bool                    `json:"hideWindowsShortcutFiles"`
				Launchable bool                    `json:"launchableOnly"`
				Panel      *storage.DialogIdentity `json:"panel,omitempty"`
			}
			if !systemInput(input, &args, "slot", "state", "hideWindowsShortcutFiles", "launchableOnly", "panel") || !contract.IsID(args.State) {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.select", true, args.Panel)
			if err != nil {
				return nil, err
			}
			if grant == nil {
				return nil, storage.ErrNotFound
			}
			if grant.AuthorizationID != args.State {
				return nil, storage.ErrConflict
			}
			if grant.Options.HideWindowsShortcutFiles == args.Hide && grant.Options.LaunchableOnly == args.Launchable {
				return broker.CallEffect{Value: resourceBindingValue(grant), Current: current}, nil
			}
			next := *grant
			next.Options.HideWindowsShortcutFiles = args.Hide
			next.Options.LaunchableOnly = args.Launchable
			next.AuthorizationID, err = contract.NewID()
			if err != nil {
				return nil, err
			}
			caller := ctx.Value(pluginBindingKey{}).(*binding)
			surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
			var identity storage.DialogIdentity
			if args.Panel != nil {
				identity = *args.Panel
			} else {
				identity = surface.identity
			}
			if err := caller.session.SetResourceBinding(ctx, identity, args.Slot, grant, &next); err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: resourceBindingValue(&next), MayWrite: true, Current: resourcePanelCurrent(caller, surface, identity, args.Slot, &next, args.Panel != nil)}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.clear", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot  string                  `json:"slot"`
				Panel *storage.DialogIdentity `json:"panel,omitempty"`
				State string                  `json:"state,omitempty"`
			}
			if !systemInput(input, &args, "slot", "panel", "state") {
				return nil, platform.ErrInvalid
			}
			if args.Panel != nil {
				if _, err := h.explicitNativeCaller(ctx, "files"); err != nil {
					return nil, err
				}
				if !contract.IsID(args.State) {
					return nil, platform.ErrInvalid
				}
			} else if args.State != "" {
				return nil, platform.ErrInvalid
			}
			grant, _, err := h.resourceBinding(ctx, args.Slot, "system.resources.select", true, args.Panel)
			if err != nil {
				return nil, err
			}
			caller := ctx.Value(pluginBindingKey{}).(*binding)
			surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
			var identity storage.DialogIdentity
			if args.Panel != nil {
				if grant == nil || grant.AuthorizationID != args.State {
					return nil, storage.ErrConflict
				}
				identity = *args.Panel
			} else {
				identity = surface.identity
			}
			if err := caller.session.SetResourceBinding(ctx, identity, args.Slot, grant, nil); err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: nil, MayWrite: grant != nil, Current: resourcePanelCurrent(caller, surface, identity, args.Slot, nil, args.Panel != nil)}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.binding", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot  string                  `json:"slot"`
				Panel *storage.DialogIdentity `json:"panel,omitempty"`
			}
			if !systemInput(input, &args, "slot", "panel") {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.read", false, args.Panel)
			if err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: resourceBindingValue(grant), Current: current}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.list", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot   string                  `json:"slot"`
				Parent string                  `json:"parentEntryKey,omitempty"`
				Offset *int                    `json:"offset,omitempty"`
				Limit  *int                    `json:"limit,omitempty"`
				Panel  *storage.DialogIdentity `json:"panel,omitempty"`
			}
			if !systemInput(input, &args, "slot", "parentEntryKey", "offset", "limit", "panel") || args.Parent != "" && !platform.ResourceEntryKey(args.Parent) {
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
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.read", false, args.Panel)
			if err != nil {
				return nil, err
			}
			if grant == nil {
				return nil, storage.ErrNotFound
			}
			native, ok := h.system.(platform.ResourceReader)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			page, err := native.ListResourceDirectory(ctx, *grant, args.Parent, offset, limit)
			if err != nil {
				return nil, err
			}
			if !validResourcePage(page, args.Parent, offset, limit) {
				return nil, runner.ErrUnavailable
			}
			return broker.CallEffect{Value: page, Current: current}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.resources.icon", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Slot      string                  `json:"slot"`
				EntryKey  string                  `json:"entryKey"`
				PixelSize *int                    `json:"pixelSize,omitempty"`
				Panel     *storage.DialogIdentity `json:"panel,omitempty"`
			}
			if !systemInput(input, &args, "slot", "entryKey", "pixelSize", "panel") || !platform.ResourceEntryKey(args.EntryKey) {
				return nil, platform.ErrInvalid
			}
			size := 24
			if args.PixelSize != nil {
				size = *args.PixelSize
			}
			if !platform.ValidResourceIconSize(size) {
				return nil, platform.ErrInvalid
			}
			grant, current, err := h.resourceBinding(ctx, args.Slot, "system.resources.read", false, args.Panel)
			if err != nil {
				return nil, err
			}
			if grant == nil {
				return nil, storage.ErrNotFound
			}
			native, ok := h.system.(platform.ResourceReader)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			icon, err := native.ResourceEntryIcon(ctx, *grant, args.EntryKey, size)
			if err != nil {
				return nil, err
			}
			value, err := systemIconValue(icon)
			if err != nil {
				return nil, err
			}
			return broker.CallEffect{Value: value, Current: current}, nil
		}},
	}...)
}
