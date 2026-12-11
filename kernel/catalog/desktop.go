package catalog

import (
	"context"
	"encoding/json"
	"sort"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
)

func (h *Host) desktopDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "system.desktop.list", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.desktop.read", false)
			if err != nil {
				return nil, err
			}
			native, ok := h.system.(platform.DesktopSystem)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			var args struct {
				Query  string `json:"query,omitempty"`
				Offset int    `json:"offset,omitempty"`
				Limit  int    `json:"limit,omitempty"`
			}
			if !systemInput(input, &args, "query", "offset", "limit") || len(args.Query) > 512 || args.Offset < 0 || args.Offset > 4096 || args.Limit < 0 || args.Limit > 20 {
				return nil, platform.ErrInvalid
			}
			if args.Limit == 0 {
				args.Limit = 20
			}
			items, err := native.DesktopItems(ctx)
			if err != nil {
				return nil, err
			}
			if len(items) > 4096 {
				return nil, platform.ErrTooLarge
			}
			filtered := []platform.DesktopItem{}
			seen := map[string]bool{}
			for _, item := range items {
				if !platform.ValidSystemText(item.EntryKey, 2048) || !platform.ValidSystemText(item.DisplayName, 512) || seen[item.EntryKey] || item.Kind != "directory" && item.Kind != "file" && item.Kind != "system" {
					return nil, runner.ErrUnavailable
				}
				seen[item.EntryKey] = true
				if strings.Contains(strings.ToLower(item.DisplayName), strings.ToLower(args.Query)) {
					filtered = append(filtered, item)
				}
			}
			rank := func(kind string) int {
				if kind == "system" {
					return 0
				}
				if kind == "directory" {
					return 1
				}
				return 2
			}
			sort.SliceStable(filtered, func(i, j int) bool {
				if rank(filtered[i].Kind) != rank(filtered[j].Kind) {
					return rank(filtered[i].Kind) < rank(filtered[j].Kind)
				}
				if filtered[i].DisplayName == filtered[j].DisplayName {
					return filtered[i].EntryKey < filtered[j].EntryKey
				}
				return filtered[i].DisplayName < filtered[j].DisplayName
			})
			result := []platform.DesktopItem{}
			at := args.Offset
			for at < len(filtered) && len(result) < args.Limit {
				result = append(result, filtered[at])
				data, _ := contract.MarshalJSON(result)
				if len(data) > 6144 {
					result = result[:len(result)-1]
					break
				}
				at++
			}
			var next *int
			if at < len(filtered) {
				next = &at
			}
			if len(result) == 0 && next != nil {
				return nil, platform.ErrTooLarge
			}
			return broker.CallEffect{Value: map[string]any{"items": result, "nextOffset": next}, Current: current}, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "system.desktop.icon", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, "system.desktop.read", false)
			if err != nil {
				return nil, err
			}
			native, ok := h.system.(platform.DesktopSystem)
			if !ok {
				return nil, runner.ErrUnavailable
			}
			var args struct {
				EntryKey  string `json:"entryKey"`
				PixelSize int    `json:"pixelSize"`
			}
			if !systemInput(input, &args, "entryKey", "pixelSize") || !platform.ValidSystemText(args.EntryKey, 2048) {
				return nil, platform.ErrInvalid
			}
			icon, err := native.DesktopIcon(ctx, args.EntryKey, args.PixelSize)
			if err != nil {
				return nil, err
			}
			value, err := systemIconValue(icon)
			return broker.CallEffect{Value: value, Current: current}, err
		}},
		h.desktopAction("system.desktop.open", "system.desktop.open", false),
		h.desktopAction("system.desktop.menu", "system.desktop.context-menu", true),
	}
}
func (h *Host) desktopAction(method, capability string, menu bool) broker.Definition {
	return broker.Definition{
		Descriptor: broker.Descriptor{OperationID: method, DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			current, err := h.systemAccess(ctx, capability, true)
			if err != nil {
				return nil, err
			}
			var args struct {
				EntryKey string `json:"entryKey"`
			}
			if !systemInput(input, &args, "entryKey") || !platform.ValidSystemText(args.EntryKey, 2048) {
				return nil, platform.ErrInvalid
			}
			evidence, _ := contract.MarshalJSON(args)
			return h.executeSystem(ctx, method, evidence, current, func(call context.Context) error {
				if menu {
					native, ok := h.system.(platform.ShellContextMenu)
					if !ok {
						return runner.ErrUnavailable
					}
					surface := ctx.Value(dialogSurfaceKey{}).(*DialogSurface)
					waitContext, cancel := context.WithCancel(call)
					stop := context.AfterFunc(surface.life, cancel)
					defer cancel()
					defer stop()
					return runner.WaitForInteraction(waitContext, func(wait context.Context) error {
						_, err := native.ShowShellContextMenu(wait, "desktop", args.EntryKey)
						return err
					})
				}
				native, ok := h.system.(platform.DesktopSystem)
				if !ok {
					return runner.ErrUnavailable
				}
				return native.OpenDesktopItem(call, args.EntryKey)
			})
		}}
}
