package storage

import (
	"errors"
	"os"
	"path/filepath"
	"unsafe"

	"golang.org/x/sys/windows"
)

func windowsFileError(operation, path string, err error) error {
	var status windows.NTStatus
	if errors.As(err, &status) {
		err = status.Errno()
	}
	return &os.PathError{Op: operation, Path: path, Err: err}
}
func openHeldFile(parent *directoryPin, leaf string, create, movable bool) (*os.File, error) {
	name, err := windows.NewNTUnicodeString(leaf)
	if err != nil {
		return nil, err
	}
	attributes := windows.OBJECT_ATTRIBUTES{RootDirectory: windows.Handle(parent.file().Fd()), ObjectName: name, Attributes: windows.OBJ_DONT_REPARSE | windows.OBJ_CASE_INSENSITIVE}
	attributes.Length = uint32(unsafe.Sizeof(attributes))
	var status windows.IO_STATUS_BLOCK
	var handle windows.Handle
	access := uint32(windows.GENERIC_READ | windows.SYNCHRONIZE)
	disposition := uint32(windows.FILE_OPEN)
	if create || movable {
		access |= windows.GENERIC_WRITE | windows.DELETE
	}
	if create {
		disposition = windows.FILE_CREATE
	}
	err = windows.NtCreateFile(&handle, access, &attributes, &status, nil, windows.FILE_ATTRIBUTE_NORMAL,
		windows.FILE_SHARE_READ, disposition, windows.FILE_OPEN_REPARSE_POINT|windows.FILE_SYNCHRONOUS_IO_NONALERT|windows.FILE_NON_DIRECTORY_FILE, 0, 0)
	if err != nil {
		return nil, windowsFileError("open_relative", leaf, err)
	}
	return os.NewFile(uintptr(handle), filepath.Join(parent.nodes[len(parent.nodes)-1].path, leaf)), nil
}
func moveHeldFile(file *heldFile, destination *directoryPin, leaf string, replace bool) (bool, error) {
	name, err := windows.UTF16FromString(leaf)
	if err != nil {
		return false, err
	}
	var header struct {
		Replace uint32
		Root    windows.Handle
		Length  uint32
		Name    [1]uint16
	}
	offset := int(unsafe.Offsetof(header.Name))
	size := offset + (len(name)-1)*2
	buffer := make([]byte, size)
	value := (*struct {
		Replace uint32
		Root    windows.Handle
		Length  uint32
		Name    [1]uint16
	})(unsafe.Pointer(&buffer[0]))
	if replace {
		value.Replace = 1
	}
	value.Root = windows.Handle(destination.file().Fd())
	value.Length = uint32((len(name) - 1) * 2)
	copy(unsafe.Slice((*uint16)(unsafe.Pointer(&buffer[offset])), len(name)-1), name[:len(name)-1])
	var status windows.IO_STATUS_BLOCK
	err = windows.NtSetInformationFile(windows.Handle(file.file.Fd()), &status, &buffer[0], uint32(size), windows.FileRenameInformation)
	if err == windows.STATUS_OBJECT_NAME_COLLISION {
		return false, nil
	}
	if err != nil {
		return false, windowsFileError("rename_relative", file.path, err)
	}
	return true, nil
}
func discardHeldFile(file *heldFile) error {
	remove := byte(1)
	var status windows.IO_STATUS_BLOCK
	if err := windows.NtSetInformationFile(windows.Handle(file.file.Fd()), &status, &remove, 1, windows.FileDispositionInformation); err != nil {
		return windowsFileError("discard_relative", file.path, err)
	}
	return nil
}
