package storage

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unsafe"

	"golang.org/x/sys/windows"
)

func sameStorageVolume(a, b string) (bool, error) {
	serial := func(path string) (uint32, error) {
		file, err := os.Open(path)
		if err != nil {
			return 0, err
		}
		defer file.Close()
		var info windows.ByHandleFileInformation
		err = windows.GetFileInformationByHandle(windows.Handle(file.Fd()), &info)
		return info.VolumeSerialNumber, err
	}
	first, err := serial(a)
	if err != nil {
		return false, err
	}
	second, err := serial(b)
	return first == second, err
}

func availableStorage(path string) (uint64, error) {
	location, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return 0, err
	}
	var available uint64
	err = windows.GetDiskFreeSpaceEx(location, &available, nil, nil)
	return available, err
}

type directoryNode struct {
	path     string
	file     *os.File
	identity os.FileInfo
}
type directoryPin struct {
	nodes    []directoryNode
	writable bool
}

// Hold every ancestor without delete sharing, as in the original NTFS durability adapter.
func pinDirectory(path string, writable bool) (*directoryPin, error) {
	return pinSystemDirectory(path, writable, true)
}

func pinBackupParent(path string) (*directoryPin, error) {
	return pinSystemDirectory(path, true, false)
}

func pinSystemDirectory(path string, writable, private bool) (_ *directoryPin, resultErr error) {
	absolute, err := filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	volume := filepath.VolumeName(absolute)
	if volume == "" || !filepath.IsAbs(absolute) || private && (len(volume) != 2 || volume[1] != ':' || absolute == volume+string(filepath.Separator)) {
		return nil, ErrUnsafePath
	}
	root := volume + string(filepath.Separator)
	rootName, err := windows.UTF16PtrFromString(root)
	if err != nil {
		return nil, err
	}
	if private && windows.GetDriveType(rootName) != windows.DRIVE_FIXED {
		return nil, ErrIncompatible
	}
	pin := &directoryPin{writable: writable}
	defer func() {
		if resultErr != nil {
			pin.close()
		}
	}()
	paths := []string{root}
	current := root
	for _, part := range strings.Split(strings.TrimPrefix(absolute, root), string(filepath.Separator)) {
		if part == "" || part == "." || part == ".." {
			return nil, ErrUnsafePath
		}
		current = filepath.Join(current, part)
		paths = append(paths, current)
	}
	for i, name := range paths {
		native, err := windows.UTF16PtrFromString(name)
		if err != nil {
			return nil, err
		}
		access := uint32(windows.FILE_READ_ATTRIBUTES)
		if i == len(paths)-1 {
			access = windows.GENERIC_READ
			if writable {
				access |= windows.GENERIC_WRITE
			}
		}
		handle, err := windows.CreateFile(native, access, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE, nil,
			windows.OPEN_EXISTING, windows.FILE_FLAG_OPEN_REPARSE_POINT|windows.FILE_FLAG_BACKUP_SEMANTICS, 0)
		if err != nil {
			return nil, err
		}
		file := os.NewFile(uintptr(handle), name)
		info, err := file.Stat()
		if err != nil {
			file.Close()
			return nil, err
		}
		pin.nodes = append(pin.nodes, directoryNode{path: name, file: file, identity: info})
		if err := verifyDirectoryNode(pin.nodes[len(pin.nodes)-1]); err != nil {
			return nil, err
		}
	}
	if private {
		var filesystem [32]uint16
		if err := windows.GetVolumeInformationByHandle(windows.Handle(pin.file().Fd()), nil, 0, nil, nil, nil, &filesystem[0], uint32(len(filesystem))); err != nil {
			return nil, err
		}
		if private && windows.UTF16ToString(filesystem[:]) != "NTFS" {
			return nil, ErrIncompatible
		}
	}
	if err := pin.verify(); err != nil {
		return nil, err
	}
	return pin, nil
}

func verifyDirectoryNode(node directoryNode) error {
	handle := windows.Handle(node.file.Fd())
	var attributes struct{ Attributes, ReparseTag uint32 }
	if err := windows.GetFileInformationByHandleEx(handle, windows.FileAttributeTagInfo, (*byte)(unsafe.Pointer(&attributes)), uint32(unsafe.Sizeof(attributes))); err != nil {
		return err
	}
	if attributes.Attributes&windows.FILE_ATTRIBUTE_REPARSE_POINT != 0 || attributes.Attributes&windows.FILE_ATTRIBUTE_DIRECTORY == 0 {
		return ErrUnsafePath
	}
	var path [32768]uint16
	n, err := windows.GetFinalPathNameByHandle(handle, &path[0], uint32(len(path)), 0)
	if err != nil {
		return err
	}
	if n == 0 || n >= uint32(len(path)) {
		return ErrUnsafePath
	}
	actual := strings.TrimSuffix(strings.TrimPrefix(filepath.ToSlash(windows.UTF16ToString(path[:n])), "//?/"), "/")
	if strings.HasPrefix(actual, "UNC/") {
		actual = "//" + strings.TrimPrefix(actual, "UNC/")
	}
	expected := strings.TrimSuffix(filepath.ToSlash(node.path), "/")
	info, statErr := node.file.Stat()
	if statErr != nil || !os.SameFile(info, node.identity) || !strings.EqualFold(actual, expected) {
		return ErrUnsafePath
	}
	return nil
}
func (p *directoryPin) file() *os.File { return p.nodes[len(p.nodes)-1].file }
func (p *directoryPin) verifyLeaf() error {
	return p.verify()
}
func (p *directoryPin) verifyAlongside(_ *directoryPin) error {
	return p.verify()
}
func (p *directoryPin) verify() error {
	if p == nil || len(p.nodes) == 0 {
		return ErrUnsafePath
	}
	for _, node := range p.nodes {
		if err := verifyDirectoryNode(node); err != nil {
			return err
		}
	}
	return nil
}
func (p *directoryPin) synchronize() error {
	if !p.writable {
		return ErrForbidden
	}
	if err := p.verify(); err != nil {
		return err
	}
	if err := windows.FlushFileBuffers(windows.Handle(p.file().Fd())); err != nil {
		return err
	}
	return p.verify()
}
func (p *directoryPin) close() error {
	var failures []error
	for i := len(p.nodes) - 1; i >= 0; i-- {
		failures = append(failures, p.nodes[i].file.Close())
	}
	p.nodes = nil
	return errors.Join(failures...)
}
