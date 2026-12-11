package storage

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"unicode/utf16"
	"unsafe"

	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"golang.org/x/sys/windows"
)

func resourceFailure(err error) error {
	if errors.Is(err, os.ErrNotExist) {
		return errors.Join(ErrNotFound, err)
	}
	if errors.Is(err, os.ErrPermission) {
		return errors.Join(ErrForbidden, err)
	}
	return err
}
func protectedResourcePath(path string, protected []string) bool {
	for _, root := range protected {
		if resourcePathInside(path, root) {
			return true
		}
	}
	return false
}
func resourceIdentity(file *os.File) (string, error) {
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(windows.Handle(file.Fd()), &info); err != nil {
		return "", err
	}
	if info.FileAttributes&windows.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		return "", ErrUnsafePath
	}
	if info.FileAttributes&windows.FILE_ATTRIBUTE_DIRECTORY == 0 && info.NumberOfLinks != 1 {
		return "", ErrUnsafePath
	}
	var identity struct {
		Volume uint64
		FileID [16]byte
	}
	if err := windows.GetFileInformationByHandleEx(windows.Handle(file.Fd()), windows.FileIdInfo, (*byte)(unsafe.Pointer(&identity)), uint32(unsafe.Sizeof(identity))); err != nil {
		return "", err
	}
	if identity.FileID == [16]byte{} {
		return "", ErrIncompatible
	}
	return fmt.Sprintf("%016x:%x:%08x%08x", identity.Volume, identity.FileID, info.CreationTime.HighDateTime, info.CreationTime.LowDateTime), nil
}
func InspectResourceDirectory(ctx context.Context, path string, protected []string) (platform.DirectoryGrant, error) {
	if ctx.Err() != nil || !platform.ValidSystemText(path, 8192) || !filepath.IsAbs(path) || protectedResourcePath(path, protected) {
		return platform.DirectoryGrant{}, ErrForbidden
	}
	pin, err := pinSystemDirectory(path, false, false)
	if err != nil {
		return platform.DirectoryGrant{}, resourceFailure(err)
	}
	defer pin.close()
	id, err := resourceIdentity(pin.file())
	if err != nil {
		return platform.DirectoryGrant{}, err
	}
	name := filepath.Base(filepath.Clean(path))
	if !platform.ValidSystemText(name, 512) {
		return platform.DirectoryGrant{}, ErrIncompatible
	}
	result := platform.DirectoryGrant{Backend: "filesystem", Path: filepath.Clean(path), DisplayName: name, Options: platform.DirectoryOptions{Identity: id}}
	if err := pin.verify(); err != nil {
		return platform.DirectoryGrant{}, err
	}
	return result, ctx.Err()
}
func pinResourceDirectory(ctx context.Context, grant platform.DirectoryGrant, parent string, protected []string) (*directoryPin, error) {
	return pinResourceDirectoryMode(ctx, grant, parent, protected, false)
}
func pinResourceDirectoryMode(ctx context.Context, grant platform.DirectoryGrant, parent string, protected []string, write bool) (*directoryPin, error) {
	if ctx.Err() != nil || !platform.ValidDirectoryGrant(grant) || parent != "" && !platform.ResourceEntryKey(parent) || protectedResourcePath(grant.Path, protected) {
		return nil, ErrForbidden
	}
	pin, err := pinSystemDirectory(grant.Path, write && parent == "", false)
	if err != nil {
		return nil, resourceFailure(err)
	}
	id, err := resourceIdentity(pin.file())
	if err != nil || id != grant.Options.Identity {
		pin.close()
		return nil, errors.Join(ErrForbidden, err)
	}
	if parent == "" {
		return pin, nil
	}
	target := filepath.Join(grant.Path, filepath.FromSlash(parent))
	if protectedResourcePath(target, protected) {
		pin.close()
		return nil, ErrForbidden
	}
	next, err := pinSystemDirectory(target, write, false)
	if err != nil {
		pin.close()
		return nil, resourceFailure(err)
	}
	if err := pin.verify(); err != nil {
		next.close()
		pin.close()
		return nil, err
	}
	// Keep the selected root pinned while all descendant names are opened.
	next.nodes = append(pin.nodes, next.nodes...)
	pin.nodes = nil
	return next, nil
}
func openResourceLeaf(parent *directoryPin, name string) (*os.File, os.FileInfo, error) {
	return openResourceLeafSharing(parent, name, false)
}
func openResourceLeafSharing(parent *directoryPin, name string, mutable bool) (*os.File, os.FileInfo, error) {
	value, err := windows.NewNTUnicodeString(name)
	if err != nil {
		return nil, nil, err
	}
	attributes := windows.OBJECT_ATTRIBUTES{RootDirectory: windows.Handle(parent.file().Fd()), ObjectName: value, Attributes: windows.OBJ_DONT_REPARSE | windows.OBJ_CASE_INSENSITIVE}
	attributes.Length = uint32(unsafe.Sizeof(attributes))
	var status windows.IO_STATUS_BLOCK
	var handle windows.Handle
	sharing := uint32(windows.FILE_SHARE_READ | windows.FILE_SHARE_WRITE)
	if mutable {
		sharing |= windows.FILE_SHARE_DELETE
	}
	err = windows.NtCreateFile(&handle, windows.FILE_READ_ATTRIBUTES|windows.SYNCHRONIZE, &attributes, &status, nil, 0, sharing, windows.FILE_OPEN, windows.FILE_OPEN_REPARSE_POINT|windows.FILE_SYNCHRONOUS_IO_NONALERT, 0, 0)
	if err != nil {
		return nil, nil, windowsFileError("resource_entry", name, err)
	}
	file := os.NewFile(uintptr(handle), filepath.Join(parent.nodes[len(parent.nodes)-1].path, name))
	info, err := file.Stat()
	if err != nil {
		file.Close()
		return nil, nil, err
	}
	if _, err := resourceIdentity(file); err != nil {
		file.Close()
		return nil, nil, err
	}
	return file, info, nil
}
func ListResourceDirectory(ctx context.Context, grant platform.DirectoryGrant, parent string, protected []string) ([]platform.ResourceEntry, error) {
	pin, err := pinResourceDirectory(ctx, grant, parent, protected)
	if err != nil {
		return nil, err
	}
	defer pin.close()
	entries, err := pin.file().ReadDir(4097)
	if err != nil && !errors.Is(err, io.EOF) {
		return nil, resourceFailure(err)
	}
	if len(entries) > 4096 {
		return nil, ErrBodyTooLarge
	}
	result := []platform.ResourceEntry{}
	for _, entry := range entries {
		if entry.Type()&os.ModeSymlink != 0 {
			continue
		}
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		key := entry.Name()
		if parent != "" {
			key = parent + "/" + key
		}
		if !platform.ResourceEntryKey(key) {
			continue
		}
		path := filepath.Join(grant.Path, filepath.FromSlash(key))
		if protectedResourcePath(path, protected) {
			continue
		}
		file, info, err := openResourceLeaf(pin, entry.Name())
		if errors.Is(err, ErrUnsafePath) || errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return nil, resourceFailure(err)
		}
		file.Close()
		item := platform.ResourceEntry{EntryKey: key, DisplayName: entry.Name(), Kind: "file"}
		if info.IsDir() {
			item.Kind = "directory"
		} else if info.Mode().IsRegular() {
			size := info.Size()
			if size < 0 || size > maxSafeInteger {
				return nil, ErrBodyTooLarge
			}
			item.Size = &size
		} else {
			continue
		}
		extension := strings.ToLower(filepath.Ext(item.DisplayName))
		if grant.Options.HideWindowsShortcutFiles && (extension == ".lnk" || extension == ".url") {
			continue
		}
		if grant.Options.LaunchableOnly && (item.Kind != "file" || !slices.Contains([]string{".exe", ".com", ".lnk", ".url", ".appref-ms", ".bat", ".cmd"}, extension)) {
			continue
		}
		result = append(result, item)
	}
	sort.Slice(result, func(i, j int) bool {
		a, b := result[i], result[j]
		if a.Kind != b.Kind {
			return a.Kind == "directory"
		}
		order := slices.Compare(utf16.Encode([]rune(a.DisplayName)), utf16.Encode([]rune(b.DisplayName)))
		if order == 0 {
			return a.EntryKey < b.EntryKey
		}
		return order < 0
	})
	if err := pin.verify(); err != nil {
		return nil, err
	}
	return result, ctx.Err()
}

// WithResourceEntry pins the granted namespace through a trusted native action.
func WithResourceEntry(ctx context.Context, grant platform.DirectoryGrant, key string, protected []string, action func(string, bool) error) error {
	return withResourceEntry(ctx, grant, key, protected, false, func(path string, directory bool, _ func(context.Context) error) error { return action(path, directory) })
}

// WithResourceMenuEntry permits shell mutations while preserving the selected namespace and a final identity check.
func WithResourceMenuEntry(ctx context.Context, grant platform.DirectoryGrant, key string, protected []string, action func(string, bool, func(context.Context) error) error) error {
	return withResourceEntry(ctx, grant, key, protected, true, action)
}
func withResourceEntry(ctx context.Context, grant platform.DirectoryGrant, key string, protected []string, mutable bool, action func(string, bool, func(context.Context) error) error) error {
	if !platform.ResourceEntryKey(key) {
		return ErrForbidden
	}
	parent := filepath.ToSlash(filepath.Dir(filepath.FromSlash(key)))
	if parent == "." {
		parent = ""
	}
	pin, err := pinResourceDirectory(ctx, grant, parent, protected)
	if err != nil {
		return err
	}
	defer pin.close()
	target := filepath.Join(grant.Path, filepath.FromSlash(key))
	if protectedResourcePath(target, protected) {
		return ErrForbidden
	}
	if mutable {
		for _, root := range protected {
			if resourcePathInside(root, target) {
				return ErrForbidden
			}
		}
	}
	file, info, err := openResourceLeafSharing(pin, filepath.Base(target), mutable)
	if err != nil {
		return resourceFailure(err)
	}
	defer file.Close()
	if !info.IsDir() && !info.Mode().IsRegular() {
		return ErrForbidden
	}
	if err := pin.verify(); err != nil {
		return err
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	identity, err := resourceIdentity(file)
	if err != nil {
		return err
	}
	verify := func(now context.Context) error {
		if err := now.Err(); err != nil {
			return err
		}
		if err := pin.verify(); err != nil {
			return err
		}
		if _, err := resourceIdentity(file); err != nil {
			return err
		}
		current, _, err := openResourceLeafSharing(pin, filepath.Base(target), mutable)
		if err != nil {
			return resourceFailure(err)
		}
		defer current.Close()
		actual, err := resourceIdentity(current)
		if err != nil {
			return err
		}
		if actual != identity {
			return ErrForbidden
		}
		return nil
	}
	return action(target, info.IsDir(), verify)
}
