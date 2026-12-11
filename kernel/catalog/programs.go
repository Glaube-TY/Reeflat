package catalog

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
)

func (h *Host) programDefinitions() []broker.Definition {
	defs := []broker.Definition{{Descriptor: broker.Descriptor{OperationID: "system.programs.select", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		current, err := h.systemAccess(ctx, "system.programs.select", true)
		if err != nil {
			return nil, err
		}
		var empty struct{}
		if !systemInput(input, &empty) {
			return nil, platform.ErrInvalid
		}
		native, ok := h.system.(platform.ProgramSelector)
		if !ok {
			return nil, runner.ErrUnavailable
		}
		caller := ctx.Value(pluginBindingKey{}).(*binding)
		surface := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
		wait, cancel := context.WithCancel(broker.WithCurrent(ctx, current))
		stop := context.AfterFunc(surface.life, cancel)
		defer cancel()
		defer stop()
		var programs []platform.LocalProgram
		err = runner.WaitForInteraction(wait, func(call context.Context) error {
			var err error
			programs, err = native.SelectPrograms(call, platform.ProgramSelection{PluginKey: caller.record.Key(), NameEN: caller.declaration.Name["en"], NameZH: caller.declaration.Name["zh"]})
			return err
		})
		if err != nil {
			return nil, err
		}
		if err = current(ctx); err != nil {
			return nil, err
		}
		if programs == nil {
			return broker.CallEffect{Value: map[string]any{"items": []platform.ProgramTarget{}, "cancelled": true}, Current: current}, nil
		}
		for i := range programs {
			programs[i].Grant.AuthorizationID, err = contract.NewID()
			if err != nil {
				return nil, err
			}
		}
		items, err := caller.session.RegisterPrograms(ctx, programs)
		if err != nil {
			return nil, err
		}
		return broker.CallEffect{Value: map[string]any{"items": items, "cancelled": false}, MayWrite: true, Current: current}, nil
	}}}
	for _, action := range []string{"icon", "open", "menu"} {
		action := action
		method := "system.programs." + action
		mode := "write"
		if action == "icon" {
			mode = "read"
		}
		capability := method
		if action == "icon" {
			capability = "system.programs.read"
		}
		if action == "menu" {
			capability = "system.programs.context-menu"
		}
		defs = append(defs, broker.Definition{Descriptor: broker.Descriptor{OperationID: method, DomainOperationKey: mode}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, capability, action != "icon")
			if err != nil {
				return nil, err
			}
			var args struct {
				TargetID  string `json:"targetId"`
				PixelSize int    `json:"pixelSize,omitempty"`
			}
			allowed := []string{"targetId"}
			if action == "icon" {
				allowed = append(allowed, "pixelSize")
			}
			if !systemInput(input, &args, allowed...) || !contract.IsID(args.TargetID) {
				return nil, platform.ErrInvalid
			}
			caller := ctx.Value(pluginBindingKey{}).(*binding)
			program, err := caller.session.NativeProgram(ctx, args.TargetID)
			if err != nil {
				return nil, err
			}
			if action == "icon" {
				if !platform.ValidResourceIconSize(args.PixelSize) {
					return nil, platform.ErrInvalid
				}
				native, ok := h.system.(platform.ResourceReader)
				if !ok {
					return nil, runner.ErrUnavailable
				}
				icon, err := native.ResourceEntryIcon(ctx, program.Grant, program.EntryKey, args.PixelSize)
				if err != nil {
					return nil, err
				}
				value, err := systemIconValue(icon)
				return broker.CallEffect{Value: value, Current: current}, err
			}
			evidence, _ := contract.MarshalJSON(map[string]any{"targetId": args.TargetID})
			return h.executeSystem(ctx, method, evidence, current, func(call context.Context) error {
				if action == "open" {
					native, ok := h.system.(platform.ResourceOpener)
					if !ok {
						return runner.ErrUnavailable
					}
					return native.OpenResourceEntry(call, program.Grant, program.EntryKey)
				}
				native, ok := h.system.(platform.ResourceContextMenu)
				if !ok {
					return runner.ErrUnavailable
				}
				surface := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
				wait, cancel := context.WithCancel(call)
				stop := context.AfterFunc(surface.life, cancel)
				defer cancel()
				defer stop()
				return runner.WaitForInteraction(wait, func(now context.Context) error {
					_, err := native.ShowResourceContextMenu(now, program.Grant, program.EntryKey)
					return err
				})
			})
		}})
	}
	return defs
}
