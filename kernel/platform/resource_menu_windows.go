//go:build windows && (amd64 || arm64)

package platform

import (
	"context"
	"golang.org/x/sys/windows"
	"path/filepath"
	"strconv"
	"sync"
	"syscall"
	"unsafe"
)

var resourceContextMenu = mustGUID("{000214E4-0000-0000-C000-000000000046}")
var resourceContextMenu2 = mustGUID("{000214F4-0000-0000-C000-000000000046}")
var resourceContextMenu3 = mustGUID("{BCFCE0A0-EC17-11D0-8D10-00A0C90F2719}")
var resourceMenuSlot = make(chan struct{}, 1)

type resourceMenuWindowClass struct {
	Size, Style                        uint32
	Procedure                          uintptr
	ClassExtra, WindowExtra            int32
	Instance, Icon, Cursor, Background uintptr
	MenuName, ClassName                *uint16
	SmallIcon                          uintptr
}
type resourceMenuInvocation struct {
	Size, Mask                                          uint32
	Window, Verb, Parameters, Directory                 uintptr
	Show                                                int32
	HotKey                                              uint32
	Icon, Title, VerbW, ParametersW, DirectoryW, TitleW uintptr
	X, Y                                                int32
}
type resourceMenuState struct {
	ctx        context.Context
	two, three *comInterface
}

var resourceMenuWindows = struct {
	sync.Mutex
	entries map[uintptr]*resourceMenuState
}{entries: map[uintptr]*resourceMenuState{}}
var resourceMenuProcedure = syscall.NewCallback(func(hwnd, message, wparam, lparam uintptr) uintptr {
	resourceMenuWindows.Lock()
	state := resourceMenuWindows.entries[hwnd]
	resourceMenuWindows.Unlock()
	if state != nil {
		if message == 0x84a0 && wparam == uintptr(unsafe.Pointer(state)) && state.ctx.Err() != nil {
			resourceUser.NewProc("EndMenu").Call()
			return 0
		}
		if message == 0x10 {
			resourceUser.NewProc("EndMenu").Call()
			return 0
		}
		if message == 0x117 || message == 0x2b || message == 0x2c || message == 0x120 {
			if state.three != nil {
				var result uintptr
				if !failedHRESULT(comCall(state.three, 7, message, wparam, lparam, uintptr(unsafe.Pointer(&result)))) {
					return result
				}
			}
			if state.two != nil && !failedHRESULT(comCall(state.two, 6, message, wparam, lparam)) {
				return 0
			}
		}
	}
	result, _, _ := resourceUser.NewProc("DefWindowProcW").Call(hwnd, message, wparam, lparam)
	return result
})
var resourceMenuClassName, _ = windows.UTF16PtrFromString("Reeflat.Resource.ContextMenu")
var resourceMenuClassInstance = sync.OnceValue(func() uintptr {
	instance, _, _ := windows.NewLazySystemDLL("kernel32.dll").NewProc("GetModuleHandleW").Call(0)
	value := resourceMenuWindowClass{Procedure: resourceMenuProcedure, Instance: instance, ClassName: resourceMenuClassName}
	value.Size = uint32(unsafe.Sizeof(value))
	atom, _, _ := resourceUser.NewProc("RegisterClassExW").Call(uintptr(unsafe.Pointer(&value)))
	if atom == 0 {
		return 0
	}
	return instance
})

// ResourceMenu is a private worker port; its caller holds and rechecks the granted namespace.
func (s *windowsSystem) ResourceMenu(ctx context.Context, path string, request ResourceMenuOwner) (result ResourceMenuResult, err error) {
	if !filepath.IsAbs(path) || filepath.Clean(path) != path {
		return result, ErrInvalid
	}
	return s.shellContextMenu(ctx, path, request)
}
func (s *windowsSystem) shellContextMenu(ctx context.Context, path string, request ResourceMenuOwner) (result ResourceMenuResult, err error) {
	owner, parseErr := strconv.ParseUint(request.OwnerWindow, 16, 64)
	var pid uint32
	thread, _, _ := resourceUser.NewProc("GetWindowThreadProcessId").Call(uintptr(owner), uintptr(unsafe.Pointer(&pid)))
	if parseErr != nil || owner == 0 || thread == 0 || pid != request.OwnerProcessID || request.OwnerProcessID == 0 || !ValidSystemText(path, 8192) || request.Language != "" && request.Language != "zh" && request.Language != "en" {
		return result, ErrInvalid
	}
	select {
	case resourceMenuSlot <- struct{}{}:
		defer func() { <-resourceMenuSlot }()
	default:
		return result, ErrUnavailable
	}
	err = withCOM(ctx, func() error {
		instance := resourceMenuClassInstance()
		if instance == 0 {
			return ErrUnavailable
		}
		var point struct{ X, Y int32 }
		ok, _, _ := resourceUser.NewProc("GetCursorPos").Call(uintptr(unsafe.Pointer(&point)))
		if ok == 0 {
			return ErrUnavailable
		}
		hwnd, _, _ := resourceUser.NewProc("CreateWindowExW").Call(0x80, uintptr(unsafe.Pointer(resourceMenuClassName)), 0, 0x80000000, uintptr(point.X), uintptr(point.Y), 1, 1, uintptr(owner), 0, instance, 0)
		if hwnd == 0 {
			return ErrUnavailable
		}
		defer resourceUser.NewProc("DestroyWindow").Call(hwnd)
		value, _ := windows.UTF16PtrFromString(path)
		var pidl uintptr
		hr, _, _ := shellDLL.NewProc("SHParseDisplayName").Call(uintptr(unsafe.Pointer(value)), 0, uintptr(unsafe.Pointer(&pidl)), 0, 0)
		if failedHRESULT(hr) || pidl == 0 {
			return ErrNotFound
		}
		defer freeCOM(pidl)
		var folder *comInterface
		var child uintptr
		hr, _, _ = shellDLL.NewProc("SHBindToParent").Call(pidl, uintptr(unsafe.Pointer(&shellFolder)), uintptr(unsafe.Pointer(&folder)), uintptr(unsafe.Pointer(&child)))
		if failedHRESULT(hr) || folder == nil || child == 0 {
			return ErrUnavailable
		}
		defer releaseCOM(folder)
		var menu *comInterface
		if failedHRESULT(comCall(folder, 10, hwnd, 1, uintptr(unsafe.Pointer(&child)), uintptr(unsafe.Pointer(&resourceContextMenu)), 0, uintptr(unsafe.Pointer(&menu)))) || menu == nil {
			return ErrUnavailable
		}
		defer releaseCOM(menu)
		state := &resourceMenuState{ctx: ctx}
		comCall(menu, 0, uintptr(unsafe.Pointer(&resourceContextMenu3)), uintptr(unsafe.Pointer(&state.three)))
		if state.three != nil {
			defer releaseCOM(state.three)
		} else {
			comCall(menu, 0, uintptr(unsafe.Pointer(&resourceContextMenu2)), uintptr(unsafe.Pointer(&state.two)))
			defer releaseCOM(state.two)
		}
		popup, _, _ := resourceUser.NewProc("CreatePopupMenu").Call()
		if popup == 0 {
			return ErrUnavailable
		}
		defer resourceUser.NewProc("DestroyMenu").Call(popup)
		shift, _, _ := resourceUser.NewProc("GetKeyState").Call(0x10)
		control, _, _ := resourceUser.NewProc("GetKeyState").Call(0x11)
		flags := uintptr(0x400)
		if shift&0x8000 != 0 {
			flags |= 0x100
		}
		if failedHRESULT(comCall(menu, 3, popup, 0, 1, 0x7fff, flags)) {
			return ErrUnavailable
		}
		if err := appendWorkbenchMenu(popup, request.Language); err != nil {
			return err
		}
		resourceMenuWindows.Lock()
		resourceMenuWindows.entries[hwnd] = state
		resourceMenuWindows.Unlock()
		stop := context.AfterFunc(ctx, func() {
			resourceMenuWindows.Lock()
			defer resourceMenuWindows.Unlock()
			if resourceMenuWindows.entries[hwnd] == state {
				resourceUser.NewProc("PostMessageW").Call(hwnd, 0x84a0, uintptr(unsafe.Pointer(state)), 0)
			}
		})
		defer func() {
			stop()
			resourceMenuWindows.Lock()
			delete(resourceMenuWindows.entries, hwnd)
			resourceMenuWindows.Unlock()
		}()
		if ctx.Err() != nil {
			return ErrUnavailable
		}
		resourceUser.NewProc("ShowWindow").Call(hwnd, 4)
		// Activating the cross-process helper can block its owner's shared input queue.
		command, _, _ := resourceUser.NewProc("TrackPopupMenuEx").Call(popup, 0x102, uintptr(point.X), uintptr(point.Y), hwnd, 0)
		resourceUser.NewProc("PostMessageW").Call(hwnd, 0, 0, 0)
		if ctx.Err() != nil {
			return ErrUnavailable
		}
		if command == 0 {
			result.Cancelled = true
			return nil
		}
		if command == 0x8001 || command == 0x8002 {
			result.Cancelled = true
			if command == 0x8001 {
				result.WorkbenchAction = "edit"
			} else {
				result.WorkbenchAction = "settings"
			}
			return nil
		}
		if command > 0x7fff {
			return ErrUnknown
		}
		invoke := resourceMenuInvocation{Mask: 0x4000 | 0x20000000, Window: hwnd, Verb: command - 1, VerbW: command - 1, Show: 1, X: point.X, Y: point.Y}
		invoke.Size = uint32(unsafe.Sizeof(invoke))
		if shift&0x8000 != 0 {
			invoke.Mask |= 0x10000000
		}
		if control&0x8000 != 0 {
			invoke.Mask |= 0x40000000
		}
		if err := checkDispatch(ctx); err != nil {
			return err
		}
		if failedHRESULT(comCall(menu, 4, uintptr(unsafe.Pointer(&invoke)))) || ctx.Err() != nil {
			return ErrUnknown
		}
		return nil
	})
	return result, err
}

func appendWorkbenchMenu(popup uintptr, language string) error {
	count, _, _ := resourceUser.NewProc("GetMenuItemCount").Call(popup)
	if int32(count) < 0 {
		return ErrUnavailable
	}
	more := popup
	if count > 0 {
		more, _, _ = resourceUser.NewProc("CreatePopupMenu").Call()
	}
	if more == 0 {
		return ErrUnavailable
	}
	attached := count == 0
	defer func() {
		if !attached {
			resourceUser.NewProc("DestroyMenu").Call(more)
		}
	}()
	labels := []string{"More", "Edit workbench", "Workbench settings"}
	if language == "zh" {
		labels = []string{"更多", "编辑工作台界面", "工作台设置"}
	}
	for i, id := range []uintptr{0x8001, 0x8002} {
		text, _ := windows.UTF16PtrFromString(labels[i+1])
		ok, _, _ := resourceUser.NewProc("AppendMenuW").Call(more, 0, id, uintptr(unsafe.Pointer(text)))
		if ok == 0 {
			return ErrUnavailable
		}
	}
	if count == 0 {
		return nil
	}
	if ok, _, _ := resourceUser.NewProc("AppendMenuW").Call(popup, 0x800, 0, 0); ok == 0 {
		return ErrUnavailable
	}
	text, _ := windows.UTF16PtrFromString(labels[0])
	if ok, _, _ := resourceUser.NewProc("AppendMenuW").Call(popup, 0x10, more, uintptr(unsafe.Pointer(text))); ok == 0 {
		return ErrUnavailable
	}
	attached = true
	return nil
}
