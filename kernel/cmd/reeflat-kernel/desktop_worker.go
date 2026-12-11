package main

import (
	"context"
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"path/filepath"
)

func workerDesktopCall(ctx context.Context, system platform.System, method string, source json.RawMessage) (any, error) {
	native, ok := system.(platform.DesktopSystem)
	if !ok {
		return nil, platform.ErrUnavailable
	}
	var input struct {
		EntryKey  string   `json:"entryKey,omitempty"`
		PixelSize int      `json:"pixelSize,omitempty"`
		Protected []string `json:"protectedRoots,omitempty"`
	}
	var fields map[string]json.RawMessage
	if contract.Decode(source, &input) != nil || contract.Decode(source, &fields) != nil {
		return nil, platform.ErrInvalid
	}
	switch method {
	case "system.desktop.list":
		if len(fields) != 0 {
			return nil, platform.ErrInvalid
		}
		return native.DesktopItems(ctx)
	case "system.desktop.icon":
		if len(fields) != 2 || !platform.ValidSystemText(input.EntryKey, 2048) {
			return nil, platform.ErrInvalid
		}
		return native.DesktopIcon(ctx, input.EntryKey, input.PixelSize)
	case "system.desktop.open":
		if len(fields) != 2 || fields["protectedRoots"] == nil || len(input.Protected) > 16 || !platform.ValidSystemText(input.EntryKey, 2048) {
			return nil, platform.ErrInvalid
		}
		if filepath.IsAbs(input.EntryKey) {
			grant, err := storage.InspectResourceDirectory(ctx, filepath.Dir(input.EntryKey), input.Protected)
			if err != nil {
				return nil, err
			}
			return nil, storage.WithResourceEntry(ctx, grant, filepath.Base(input.EntryKey), input.Protected, func(_ string, _ bool) error { return native.OpenDesktopItem(ctx, input.EntryKey) })
		}
		return nil, native.OpenDesktopItem(ctx, input.EntryKey)
	}
	return nil, platform.ErrInvalid
}
func workerShellMenu(ctx context.Context, system platform.System, kind, key string, owner platform.ResourceMenuOwner, protected []string) (platform.ResourceMenuResult, error) {
	native, ok := system.(interface {
		ShellMenu(context.Context, string, string, platform.ResourceMenuOwner) (platform.ResourceMenuResult, error)
	})
	if !ok {
		return platform.ResourceMenuResult{}, platform.ErrUnavailable
	}
	if kind != "desktop" && kind != "application" || !platform.ValidSystemText(key, 2048) {
		return platform.ResourceMenuResult{}, platform.ErrInvalid
	}
	if filepath.IsAbs(key) {
		grant, err := storage.InspectResourceDirectory(ctx, filepath.Dir(key), protected)
		if err != nil {
			return platform.ResourceMenuResult{}, err
		}
		var result platform.ResourceMenuResult
		err = storage.WithResourceMenuEntry(ctx, grant, filepath.Base(key), protected, func(_ string, _ bool, verify func(context.Context) error) error {
			var err error
			result, err = native.ShellMenu(platform.WithDispatchCheck(ctx, verify), kind, key, owner)
			return err
		})
		return result, err
	}
	return native.ShellMenu(ctx, kind, key, owner)
}
