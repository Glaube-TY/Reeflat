//go:build windows && (amd64 || arm64)

package platform

import (
	"context"
	"runtime"
	"strconv"
	"sync"
	"sync/atomic"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

var resourceUser = windows.NewLazySystemDLL("user32.dll")
var resourceControls = windows.NewLazySystemDLL("comctl32.dll")
var directoryDialogClass = mustGUID("{DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}")
var directoryDialogInterface = mustGUID("{D57C7288-D4AD-4768-BE02-9D969532D960}")
var directoryEventsInterface = mustGUID("{973510DB-7D7F-452B-8975-74A85828D354}")
var directoryUnknown = mustGUID("{00000000-0000-0000-C000-000000000046}")
var directoryOleWindow = mustGUID("{00000114-0000-0000-C000-000000000046}")
var directoryDialogSlot = make(chan struct{}, 1)

type directoryEvents struct {
	references atomic.Int32
	ctx        context.Context
	hwnd       uintptr
	failed     bool
	attached   bool
	stop       func() bool
}

var directoryWindows = struct {
	sync.Mutex
	entries map[uintptr]*directoryEvents
}{entries: map[uintptr]*directoryEvents{}}
var directorySubclass = syscall.NewCallback(func(hwnd, message, wparam, lparam, id, key uintptr) uintptr {
	directoryWindows.Lock()
	state := directoryWindows.entries[key]
	if state != nil && message == 0x82 && state.hwnd == hwnd {
		state.hwnd = 0
		if state.stop != nil {
			state.stop()
		}
	}
	directoryWindows.Unlock()
	if state != nil && message == 0x849f && wparam == id && state.ctx.Err() != nil {
		// Handle cancellation on the owned dialog procedure without reentering its COM interface.
		result, _, _ := resourceControls.NewProc("DefSubclassProc").Call(hwnd, 0x10, 0, 0)
		return result
	}
	result, _, _ := resourceControls.NewProc("DefSubclassProc").Call(hwnd, message, wparam, lparam)
	return result
})

func directoryEventState(key uintptr) *directoryEvents {
	directoryWindows.Lock()
	defer directoryWindows.Unlock()
	return directoryWindows.entries[key]
}
func attachDirectoryCancellation(key uintptr, dialog *comInterface) uintptr {
	state := directoryEventState(key)
	if state == nil {
		return 0x80004005
	}
	if state.attached {
		return 0
	}
	var window *comInterface
	if failedHRESULT(comCall(dialog, 0, uintptr(unsafe.Pointer(&directoryOleWindow)), uintptr(unsafe.Pointer(&window)))) || window == nil {
		state.failed = true
		comCall(dialog, 23, 0x800704c7)
		return 0
	}
	var hwnd uintptr
	hr := comCall(window, 3, uintptr(unsafe.Pointer(&hwnd)))
	releaseCOM(window)
	var pid uint32
	thread, _, _ := resourceUser.NewProc("GetWindowThreadProcessId").Call(hwnd, uintptr(unsafe.Pointer(&pid)))
	if failedHRESULT(hr) || hwnd == 0 || uint32(thread) != windows.GetCurrentThreadId() || pid != windows.GetCurrentProcessId() {
		state.failed = true
		comCall(dialog, 23, 0x800704c7)
		return 0
	}
	ok, _, _ := resourceControls.NewProc("SetWindowSubclass").Call(hwnd, directorySubclass, key, key)
	if ok == 0 {
		state.failed = true
		comCall(dialog, 23, 0x800704c7)
		return 0
	}
	directoryWindows.Lock()
	state.hwnd = hwnd
	state.attached = true
	state.stop = context.AfterFunc(state.ctx, func() {
		directoryWindows.Lock()
		defer directoryWindows.Unlock()
		if directoryWindows.entries[key] == state && state.hwnd == hwnd {
			resourceUser.NewProc("PostMessageW").Call(hwnd, 0x849f, key, 0)
		}
	})
	directoryWindows.Unlock()
	return 0
}

var directoryEventsTable = [10]uintptr{
	syscall.NewCallback(func(key uintptr, iid *windows.GUID, out *uintptr) uintptr {
		if iid == nil || out == nil {
			return 0x80004003
		}
		*out = 0
		if *iid != directoryEventsInterface && *iid != directoryUnknown {
			return 0x80004002
		}
		state := directoryEventState(key)
		if state == nil {
			return 0x80004005
		}
		state.references.Add(1)
		*out = key
		return 0
	}),
	syscall.NewCallback(func(key uintptr) uintptr {
		state := directoryEventState(key)
		if state == nil {
			return 0
		}
		return uintptr(state.references.Add(1))
	}),
	syscall.NewCallback(func(key uintptr) uintptr {
		state := directoryEventState(key)
		if state == nil {
			return 0
		}
		return uintptr(state.references.Add(-1))
	}),
	syscall.NewCallback(func(key uintptr, dialog *comInterface) uintptr { return attachDirectoryCancellation(key, dialog) }),
	syscall.NewCallback(func(key uintptr, dialog *comInterface, _ uintptr) uintptr {
		return attachDirectoryCancellation(key, dialog)
	}),
	syscall.NewCallback(func(key uintptr, dialog *comInterface) uintptr { return attachDirectoryCancellation(key, dialog) }),
	syscall.NewCallback(func(key uintptr, dialog *comInterface) uintptr { return attachDirectoryCancellation(key, dialog) }),
	syscall.NewCallback(func(_, _, _ uintptr, response *uint32) uintptr {
		if response != nil {
			*response = 0
		}
		return 0
	}),
	syscall.NewCallback(func(key uintptr, dialog *comInterface) uintptr { return attachDirectoryCancellation(key, dialog) }),
	syscall.NewCallback(func(_, _, _ uintptr, response *uint32) uintptr {
		if response != nil {
			*response = 0
		}
		return 0
	}),
}

func directoryCancelEvents(ctx context.Context, dialog *comInterface) (*directoryEvents, func(), error) {
	state := &directoryEvents{ctx: ctx}
	state.references.Store(1)
	listener := &comInterface{vtable: &directoryEventsTable[0]}
	var listenerPin runtime.Pinner
	listenerPin.Pin(listener)
	key := uintptr(unsafe.Pointer(listener))
	directoryWindows.Lock()
	directoryWindows.entries[key] = state
	directoryWindows.Unlock()
	var cookie uint32
	hr := comCall(dialog, 7, key, uintptr(unsafe.Pointer(&cookie)))
	if failedHRESULT(hr) {
		listenerPin.Unpin()
		directoryWindows.Lock()
		delete(directoryWindows.entries, key)
		directoryWindows.Unlock()
		return nil, nil, ErrUnavailable
	}
	cleanup := func() {
		defer listenerPin.Unpin()
		comCall(dialog, 8, uintptr(cookie))
		directoryWindows.Lock()
		if state.stop != nil {
			state.stop()
		}
		hwnd := state.hwnd
		delete(directoryWindows.entries, key)
		directoryWindows.Unlock()
		if hwnd != 0 {
			resourceControls.NewProc("RemoveWindowSubclass").Call(hwnd, directorySubclass, key)
		}
	}

	return state, cleanup, nil
}

// ChooseDirectory is a private main-owned worker port, never a plugin operation.
func (s *windowsSystem) ChooseDirectory(ctx context.Context, request DirectoryDialogRequest) (*string, error) {
	paths, err := s.choosePaths(ctx, request, false)
	if err != nil || len(paths) == 0 {
		return nil, err
	}
	return &paths[0], nil
}
func (s *windowsSystem) ChoosePrograms(ctx context.Context, request DirectoryDialogRequest) ([]string, error) {
	return s.choosePaths(ctx, request, true)
}
func (s *windowsSystem) choosePaths(ctx context.Context, request DirectoryDialogRequest, programs bool) ([]string, error) {
	owner, err := strconv.ParseUint(request.OwnerWindow, 16, 64)
	if err != nil || owner == 0 || request.OwnerProcessID == 0 || !ValidSystemText(request.Title, 1024) {
		return nil, ErrInvalid
	}
	var process uint32
	thread, _, _ := resourceUser.NewProc("GetWindowThreadProcessId").Call(uintptr(owner), uintptr(unsafe.Pointer(&process)))
	if thread == 0 || process != request.OwnerProcessID {
		return nil, ErrInvalid
	}
	select {
	case directoryDialogSlot <- struct{}{}:
		defer func() { <-directoryDialogSlot }()
	default:
		return nil, ErrUnavailable
	}
	var selected []string
	err = withCOM(ctx, func() error {
		if ctx.Err() != nil {
			return ErrUnavailable
		}
		var dialog *comInterface
		hr, _, _ := oleDLL.NewProc("CoCreateInstance").Call(uintptr(unsafe.Pointer(&directoryDialogClass)), 0, 1, uintptr(unsafe.Pointer(&directoryDialogInterface)), uintptr(unsafe.Pointer(&dialog)))
		if failedHRESULT(hr) || dialog == nil {
			return ErrUnavailable
		}
		defer releaseCOM(dialog)
		flags := uintptr(0x40 | 0x800 | 0x1000 | 0x2000000 | 0x100000)
		if programs {
			flags |= 0x200
		} else {
			flags |= 0x20
		}
		if failedHRESULT(comCall(dialog, 9, flags)) {
			return ErrUnavailable
		}
		if programs {
			name, _ := windows.UTF16PtrFromString("Programs")
			pattern, _ := windows.UTF16PtrFromString("*.exe;*.com;*.lnk;*.appref-ms;*.bat;*.cmd")
			filter := struct{ Name, Pattern *uint16 }{name, pattern}
			if failedHRESULT(comCall(dialog, 4, 1, uintptr(unsafe.Pointer(&filter)))) {
				return ErrUnavailable
			}
		}
		title, _ := windows.UTF16PtrFromString(request.Title)
		if failedHRESULT(comCall(dialog, 17, uintptr(unsafe.Pointer(title)))) {
			return ErrUnavailable
		}
		state, cleanup, err := directoryCancelEvents(ctx, dialog)
		if err != nil {
			return err
		}
		defer cleanup()
		if ctx.Err() != nil {
			return ErrUnavailable
		}
		result := comCall(dialog, 3, uintptr(owner))
		if state.failed || !state.attached {
			return ErrUnavailable
		}
		if ctx.Err() != nil {
			return ErrUnavailable
		}
		if uint32(result) == 0x800704c7 {
			return nil
		}
		if failedHRESULT(result) {
			return ErrUnavailable
		}
		if programs {
			var items *comInterface
			if failedHRESULT(comCall(dialog, 27, uintptr(unsafe.Pointer(&items)))) || items == nil {
				return ErrUnavailable
			}
			defer releaseCOM(items)
			var count uint32
			if failedHRESULT(comCall(items, 7, uintptr(unsafe.Pointer(&count)))) || count < 1 || count > 20 {
				return ErrTooLarge
			}
			for i := uint32(0); i < count; i++ {
				var item *comInterface
				if failedHRESULT(comCall(items, 8, uintptr(i), uintptr(unsafe.Pointer(&item)))) || item == nil {
					return ErrUnavailable
				}
				path, err := shellFilePath(item)
				releaseCOM(item)
				if err != nil {
					return err
				}
				selected = append(selected, path)
			}
		} else {
			var item *comInterface
			if failedHRESULT(comCall(dialog, 20, uintptr(unsafe.Pointer(&item)))) || item == nil {
				return ErrUnavailable
			}
			defer releaseCOM(item)
			path, err := shellFilePath(item)
			if err != nil {
				return err
			}
			selected = append(selected, path)
		}
		return nil
	})
	return selected, err
}
func shellFilePath(item *comInterface) (string, error) {
	var name *uint16
	if failedHRESULT(comCall(item, 5, 0x80058000, uintptr(unsafe.Pointer(&name)))) || name == nil {
		return "", ErrUnavailable
	}
	defer freeCOM(uintptr(unsafe.Pointer(name)))
	value, err := comString(name)
	if err != nil {
		return "", err
	}
	if !ValidSystemText(value, 8192) {
		return "", ErrInvalid
	}
	return value, nil
}
