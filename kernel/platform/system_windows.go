//go:build windows && (amd64 || arm64)

package platform

import (
	"bytes"
	"context"
	"image"
	"image/png"
	"path/filepath"
	"runtime"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var shellDLL = windows.NewLazySystemDLL("shell32.dll")
var oleDLL = windows.NewLazySystemDLL("ole32.dll")
var gdiDLL = windows.NewLazySystemDLL("gdi32.dll")
var appsFolder = mustGUID("{1e87508d-89c2-42f0-8a7e-645a0f50ca58}")
var shellFolder = mustGUID("{000214E6-0000-0000-C000-000000000046}")
var imageFactory = mustGUID("{bcc18b79-ba16-442f-80c4-8a59c30c463b}")

func mustGUID(value string) windows.GUID {
	result, err := windows.GUIDFromString(value)
	if err != nil {
		panic(err)
	}
	return result
}
func failedHRESULT(value uintptr) bool { return int32(value) < 0 }

type comInterface struct {
	vtable *uintptr
}

//go:uintptrescapes
func comCall(object *comInterface, index int, args ...uintptr) uintptr {
	method := unsafe.Slice(object.vtable, index+1)[index]
	value, _, _ := syscall.SyscallN(method, append([]uintptr{uintptr(unsafe.Pointer(object))}, args...)...)
	return value
}
func releaseCOM(object *comInterface) {
	if object != nil {
		comCall(object, 2)
	}
}
func freeCOM(value uintptr) {
	if value != 0 {
		oleDLL.NewProc("CoTaskMemFree").Call(value)
	}
}
func withCOM(ctx context.Context, action func() error) error {
	if ctx.Err() != nil {
		return ErrUnavailable
	}
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	result, _, _ := oleDLL.NewProc("CoInitializeEx").Call(0, 6)
	if failedHRESULT(result) {
		return ErrUnavailable
	}
	defer oleDLL.NewProc("CoUninitialize").Call()
	return action()
}
func shellName(pidl uintptr, kind uintptr) (string, error) {
	var value *uint16
	result, _, _ := shellDLL.NewProc("SHGetNameFromIDList").Call(pidl, kind, uintptr(unsafe.Pointer(&value)))
	if failedHRESULT(result) || value == nil {
		return "", ErrUnavailable
	}
	defer freeCOM(uintptr(unsafe.Pointer(value)))
	return comString(value)
}
func comString(value *uint16) (string, error) {
	text := unsafe.Slice(value, 32769)
	for i, r := range text {
		if r == 0 {
			return windows.UTF16ToString(text[:i]), nil
		}
	}
	return "", ErrUnavailable
}
func enumerateApplications(ctx context.Context) (result []Application, err error) {
	err = withCOM(ctx, func() error {
		var apps uintptr
		var desktop, folder, enumerator *comInterface
		hr, _, _ := shellDLL.NewProc("SHGetKnownFolderIDList").Call(uintptr(unsafe.Pointer(&appsFolder)), 0, 0, uintptr(unsafe.Pointer(&apps)))
		if failedHRESULT(hr) || apps == 0 {
			return ErrUnavailable
		}
		defer freeCOM(apps)
		hr, _, _ = shellDLL.NewProc("SHGetDesktopFolder").Call(uintptr(unsafe.Pointer(&desktop)))
		if failedHRESULT(hr) || desktop == nil {
			return ErrUnavailable
		}
		defer releaseCOM(desktop)
		if failedHRESULT(comCall(desktop, 5, apps, 0, uintptr(unsafe.Pointer(&shellFolder)), uintptr(unsafe.Pointer(&folder)))) || folder == nil {
			return ErrUnavailable
		}
		defer releaseCOM(folder)
		hr = comCall(folder, 4, 0, 0x60, uintptr(unsafe.Pointer(&enumerator)))
		if hr == 1 && enumerator == nil {
			result = []Application{}
			return nil
		}
		if failedHRESULT(hr) || enumerator == nil {
			return ErrUnavailable
		}
		defer releaseCOM(enumerator)
		result = []Application{}
		seen := map[string]bool{}
		for count := 0; count <= 4096; count++ {
			if ctx.Err() != nil {
				return ErrUnavailable
			}
			var child uintptr
			var fetched uint32
			hr = comCall(enumerator, 3, 1, uintptr(unsafe.Pointer(&child)), uintptr(unsafe.Pointer(&fetched)))
			if hr == 1 {
				freeCOM(child)
				return nil
			}
			if failedHRESULT(hr) || fetched != 1 || child == 0 {
				freeCOM(child)
				return ErrUnavailable
			}
			absolute, _, _ := shellDLL.NewProc("ILCombine").Call(apps, child)
			freeCOM(child)
			if absolute == 0 {
				return ErrUnavailable
			}
			name, nameErr := shellName(absolute, 0)
			key, keyErr := shellName(absolute, 0x80028000)
			freeCOM(absolute)
			if nameErr != nil || keyErr != nil || name == "" || key == "" {
				continue
			}
			if !ValidSystemText(key, 2048) || !ValidSystemText(name, 512) {
				return ErrUnavailable
			}
			if !seen[key] {
				result = append(result, Application{key, name})
				seen[key] = true
			}
		}
		return ErrTooLarge
	})
	if err != nil {
		return nil, err
	}
	return result, nil
}

type windowsSystem struct {
	mu     sync.Mutex
	apps   []Application
	loaded time.Time
}

func NewSystem() System { return &windowsSystem{} }
func (s *windowsSystem) Applications(ctx context.Context) ([]Application, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if ctx.Err() != nil {
		return nil, ErrUnavailable
	}
	if s.apps == nil || time.Since(s.loaded) > 5*time.Second {
		apps, err := enumerateApplications(ctx)
		if err != nil {
			return nil, err
		}
		s.apps, s.loaded = apps, time.Now()
	}
	return append([]Application{}, s.apps...), nil
}
func (s *windowsSystem) requireApplication(ctx context.Context, key string) error {
	if !ValidSystemText(key, 2048) {
		return ErrInvalid
	}
	// Recheck the actual system catalog before an external action; a parsing name alone grants nothing.
	apps, err := enumerateApplications(ctx)
	if err != nil {
		return err
	}
	for _, item := range apps {
		if item.ApplicationKey == key {
			return nil
		}
	}
	return ErrNotFound
}
func (s *windowsSystem) ApplicationIcon(ctx context.Context, key string, size int) (result []byte, err error) {
	if !ValidResourceIconSize(size) {
		return nil, ErrInvalid
	}
	if err = s.requireApplication(ctx, key); err != nil {
		return nil, err
	}
	return shellItemIcon(ctx, key, size)
}

// ResourceIcon is a private worker port; the worker pins and authorizes the path.
func (s *windowsSystem) ResourceIcon(ctx context.Context, path string, size int) ([]byte, error) {
	if !ValidSystemText(path, 8192) || !filepath.IsAbs(path) || filepath.Clean(path) != path || !ValidResourceIconSize(size) {
		return nil, ErrInvalid
	}
	return shellItemIcon(ctx, path, size)
}
func shellItemIcon(ctx context.Context, key string, size int) (result []byte, err error) {
	err = withCOM(ctx, func() error {
		value, _ := windows.UTF16PtrFromString(key)
		var factory *comInterface
		hr, _, _ := shellDLL.NewProc("SHCreateItemFromParsingName").Call(uintptr(unsafe.Pointer(value)), 0, uintptr(unsafe.Pointer(&imageFactory)), uintptr(unsafe.Pointer(&factory)))
		if failedHRESULT(hr) || factory == nil {
			return nil
		}
		defer releaseCOM(factory)
		// shortcut: PNGs fit one frame; add chunked delivery if larger icons must stay at full resolution.
		for _, candidate := range []int{256, 192, 128, 96, 64, 48, 32, 24, 16} {
			if candidate > size {
				continue
			}
			if ctx.Err() != nil {
				return ErrUnavailable
			}
			icon := shellItemBitmap(factory, candidate)
			if len(icon) > 0 && len(icon) <= MaxResourceIconBytes {
				result = icon
				return nil
			}
		}
		return nil
	})
	return result, err
}

func shellItemBitmap(factory *comInterface, size int) []byte {
	var bitmap uintptr
	if failedHRESULT(comCall(factory, 3, uintptr(uint64(size)|uint64(size)<<32), 4, uintptr(unsafe.Pointer(&bitmap)))) || bitmap == 0 {
		return nil
	}
	defer gdiDLL.NewProc("DeleteObject").Call(bitmap)
	var info struct {
		Kind, Width, Height, RowBytes int32
		Planes, Bits                  uint16
		Data                          uintptr
	}
	n, _, _ := gdiDLL.NewProc("GetObjectW").Call(bitmap, unsafe.Sizeof(info), uintptr(unsafe.Pointer(&info)))
	if n == 0 || info.Width < 1 || info.Height < 1 || info.Width > 256 || info.Height > 256 {
		return nil
	}
	dc, _, _ := gdiDLL.NewProc("CreateCompatibleDC").Call(0)
	if dc == 0 {
		return nil
	}
	defer gdiDLL.NewProc("DeleteDC").Call(dc)
	var header struct {
		Size                    uint32
		Width, Height           int32
		Planes, Bits            uint16
		Compression, ImageBytes uint32
		XPels, YPels            int32
		Used, Important         uint32
		Color                   uint32
	}
	header.Size = 40
	header.Width = info.Width
	header.Height = -info.Height
	header.Planes = 1
	header.Bits = 32
	pixels := make([]byte, int(info.Width)*int(info.Height)*4)
	n, _, _ = gdiDLL.NewProc("GetDIBits").Call(dc, bitmap, 0, uintptr(info.Height), uintptr(unsafe.Pointer(&pixels[0])), uintptr(unsafe.Pointer(&header)), 0)
	if n != uintptr(info.Height) {
		return nil
	}
	// GetDIBits returns straight BGRA; RGBA would unpremultiply these channels a second time.
	image := image.NewNRGBA(image.Rect(0, 0, int(info.Width), int(info.Height)))
	for i := 0; i < len(pixels); i += 4 {
		image.Pix[i], image.Pix[i+1], image.Pix[i+2], image.Pix[i+3] = pixels[i+2], pixels[i+1], pixels[i], pixels[i+3]
	}
	var output bytes.Buffer
	if (&png.Encoder{CompressionLevel: png.BestCompression}).Encode(&output, image) != nil {
		return nil
	}
	return output.Bytes()
}

type shellExecuteInfo struct {
	Size, Mask                        uint32
	Window                            uintptr
	Verb, File, Parameters, Directory *uint16
	Show                              int32
	Instance, IDList                  uintptr
	Class                             *uint16
	ClassKey                          uintptr
	HotKey                            uint32
	Icon, Process                     uintptr
}

func executeShell(ctx context.Context, key string, application bool) error {
	return withCOM(ctx, func() error {
		verb, _ := windows.UTF16PtrFromString("open")
		value, _ := windows.UTF16PtrFromString(key)
		info := shellExecuteInfo{Mask: 0x400 | 0x100 | 0x40, Verb: verb, Show: 1}
		info.Size = uint32(unsafe.Sizeof(info))
		if application {
			hr, _, _ := shellDLL.NewProc("SHParseDisplayName").Call(uintptr(unsafe.Pointer(value)), 0, uintptr(unsafe.Pointer(&info.IDList)), 0, 0)
			if failedHRESULT(hr) || info.IDList == 0 {
				return ErrNotFound
			}
			defer freeCOM(info.IDList)
			info.Mask |= 0x0c
		} else {
			info.File = value
		}
		if err := checkDispatch(ctx); err != nil {
			return err
		}
		accepted, _, shellErr := shellDLL.NewProc("ShellExecuteExW").Call(uintptr(unsafe.Pointer(&info)))
		if info.Process != 0 {
			windows.CloseHandle(windows.Handle(info.Process))
		}
		if accepted == 0 && ctx.Err() == nil && (shellErr == windows.ERROR_NO_ASSOCIATION || info.Instance == 31) {
			return ErrUnavailable
		}
		if accepted == 0 || ctx.Err() != nil {
			return ErrUnknown
		}
		return nil
	})
}
func (s *windowsSystem) OpenApplication(ctx context.Context, key string) error {
	if err := s.requireApplication(ctx, key); err != nil {
		return err
	}
	return executeShell(ctx, key, true)
}

// OpenResource is a private worker port; the caller pins the granted path through dispatch.
func (s *windowsSystem) OpenResource(ctx context.Context, path string) error {
	if !ValidSystemText(path, 8192) || !filepath.IsAbs(path) || filepath.Clean(path) != path {
		return ErrInvalid
	}
	return executeShell(ctx, path, false)
}
func (s *windowsSystem) OpenLink(ctx context.Context, uri string) error {
	if !ValidLink(uri) {
		return ErrInvalid
	}
	return executeShell(ctx, uri, false)
}
