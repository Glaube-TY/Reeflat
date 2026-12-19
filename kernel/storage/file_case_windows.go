package storage

import (
	"errors"
	"os"
	"path"
	"path/filepath"
	"strings"
	"unsafe"

	"golang.org/x/sys/windows"
)

// A case-only directory rename remains reachable by either spelling after an interruption on Windows.
func normalizePresentationParents(root, location string, check func() error) (resultErr error) {
	current := root
	for _, name := range strings.Split(path.Dir(location), "/") {
		directory, err := pinDirectory(current, true)
		if err != nil {
			return err
		}
		entries, err := os.ReadDir(current)
		if err != nil {
			return errors.Join(err, directory.close())
		}
		actual := ""
		for _, entry := range entries {
			if strings.EqualFold(entry.Name(), name) {
				actual = entry.Name()
				break
			}
		}
		if actual == "" {
			return errors.Join(ErrExternal, directory.close())
		}
		if actual != name {
			if err := check(); err != nil {
				return errors.Join(err, directory.close())
			}
			unicodeName, err := windows.NewNTUnicodeString(actual)
			if err != nil {
				return errors.Join(err, directory.close())
			}
			attributes := windows.OBJECT_ATTRIBUTES{RootDirectory: windows.Handle(directory.file().Fd()), ObjectName: unicodeName, Attributes: windows.OBJ_DONT_REPARSE | windows.OBJ_CASE_INSENSITIVE}
			attributes.Length = uint32(unsafe.Sizeof(attributes))
			var status windows.IO_STATUS_BLOCK
			var handle windows.Handle
			err = windows.NtCreateFile(&handle, windows.GENERIC_READ|windows.DELETE|windows.SYNCHRONIZE, &attributes, &status, nil, windows.FILE_ATTRIBUTE_NORMAL, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE, windows.FILE_OPEN, windows.FILE_OPEN_REPARSE_POINT|windows.FILE_SYNCHRONOUS_IO_NONALERT|windows.FILE_DIRECTORY_FILE, 0, 0)
			if err != nil {
				return errors.Join(windowsFileError("open_directory", actual, err), directory.close())
			}
			file := os.NewFile(uintptr(handle), filepath.Join(current, actual))
			moved, moveErr := moveHeldFile(&heldFile{file: file, parent: directory, path: filepath.Join(current, actual)}, directory, name, false)
			closeErr := file.Close()
			if moveErr != nil || !moved || closeErr != nil {
				return errors.Join(ErrExternal, moveErr, closeErr, directory.close())
			}
			if err := directory.synchronize(); err != nil {
				return errors.Join(err, directory.close())
			}
		}
		if err := directory.close(); err != nil {
			return err
		}
		current = filepath.Join(current, name)
	}
	return nil
}
