//go:build windows && (amd64 || arm64)

package platform

import (
	"context"
	"unsafe"
)

func enumerateDesktop(ctx context.Context) (result []DesktopItem, err error) {
	err = withCOM(ctx, func() error {
		var folder, enumerator *comInterface
		hr, _, _ := shellDLL.NewProc("SHGetDesktopFolder").Call(uintptr(unsafe.Pointer(&folder)))
		if failedHRESULT(hr) || folder == nil {
			return ErrUnavailable
		}
		defer releaseCOM(folder)
		hr = comCall(folder, 4, 0, 0x20|0x40, uintptr(unsafe.Pointer(&enumerator)))
		if hr == 1 {
			result = []DesktopItem{}
			return nil
		}
		if failedHRESULT(hr) || enumerator == nil {
			return ErrUnavailable
		}
		defer releaseCOM(enumerator)
		result = []DesktopItem{}
		seen := map[string]bool{}
		for count := 0; count <= 4096; count++ {
			if ctx.Err() != nil {
				return ctx.Err()
			}
			var child uintptr
			var fetched uint32
			hr = comCall(enumerator, 3, 1, uintptr(unsafe.Pointer(&child)), uintptr(unsafe.Pointer(&fetched)))
			if hr == 1 {
				freeCOM(child)
				return nil
			}
			if failedHRESULT(hr) || child == 0 || fetched != 1 {
				freeCOM(child)
				return ErrUnavailable
			}
			name, nameErr := shellName(child, 0)
			key, keyErr := shellName(child, 0x80028000)
			attributes := uint32(0x20000000 | 0x40000000)
			attributeErr := comCall(folder, 9, 1, uintptr(unsafe.Pointer(&child)), uintptr(unsafe.Pointer(&attributes)))
			freeCOM(child)
			if nameErr != nil || keyErr != nil || !ValidSystemText(name, 512) || !ValidSystemText(key, 2048) {
				continue
			}
			kind := "system"
			if !failedHRESULT(attributeErr) && attributes&0x40000000 != 0 {
				kind = "file"
				if attributes&0x20000000 != 0 {
					kind = "directory"
				}
			}
			if !seen[key] {
				seen[key] = true
				result = append(result, DesktopItem{key, name, kind})
			}
		}
		return ErrTooLarge
	})
	return
}
func (s *windowsSystem) DesktopItems(ctx context.Context) ([]DesktopItem, error) {
	return enumerateDesktop(ctx)
}
func (s *windowsSystem) requireDesktop(ctx context.Context, key string) error {
	if !ValidSystemText(key, 2048) {
		return ErrInvalid
	}
	items, err := s.DesktopItems(ctx)
	if err != nil {
		return err
	}
	for _, item := range items {
		if item.EntryKey == key {
			return nil
		}
	}
	return ErrNotFound
}
func (s *windowsSystem) DesktopIcon(ctx context.Context, key string, size int) ([]byte, error) {
	if !ValidResourceIconSize(size) {
		return nil, ErrInvalid
	}
	if err := s.requireDesktop(ctx, key); err != nil {
		return nil, err
	}
	return shellItemIcon(ctx, key, size)
}
func (s *windowsSystem) OpenDesktopItem(ctx context.Context, key string) error {
	if err := s.requireDesktop(ctx, key); err != nil {
		return err
	}
	return executeShell(ctx, key, true)
}
func (s *windowsSystem) ShellMenu(ctx context.Context, kind, key string, owner ResourceMenuOwner) (ResourceMenuResult, error) {
	var err error
	switch kind {
	case "desktop":
		err = s.requireDesktop(ctx, key)
	case "application":
		err = s.requireApplication(ctx, key)
	default:
		err = ErrInvalid
	}
	if err != nil {
		return ResourceMenuResult{}, err
	}
	return s.shellContextMenu(ctx, key, owner)
}
