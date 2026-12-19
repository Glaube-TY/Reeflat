//go:build !windows

package storage

import (
	"errors"
	"golang.org/x/sys/unix"
	"os"
	"path/filepath"
)

func openHeldFile(parent *directoryPin, leaf string, create, movable bool) (*os.File, error) {
	flags := unix.O_RDONLY | unix.O_NOFOLLOW | unix.O_CLOEXEC | unix.O_NONBLOCK
	if create {
		flags = unix.O_RDWR | unix.O_CREAT | unix.O_EXCL | unix.O_NOFOLLOW | unix.O_CLOEXEC
	}
	fd, err := unix.Openat(int(parent.file().Fd()), leaf, flags, 0600)
	if err != nil {
		return nil, &os.PathError{Op: "open_relative", Path: leaf, Err: err}
	}
	return os.NewFile(uintptr(fd), filepath.Join(parent.nodes[len(parent.nodes)-1].path, leaf)), nil
}
func moveHeldFile(file *heldFile, destination *directoryPin, leaf string, replace bool) (bool, error) {
	if replace {
		err := unix.Renameat(int(file.parent.file().Fd()), filepath.Base(file.path), int(destination.file().Fd()), leaf)
		return err == nil, err
	}
	if err := renameNoReplace(int(file.parent.file().Fd()), filepath.Base(file.path), int(destination.file().Fd()), leaf); err != nil {
		if errors.Is(err, unix.EEXIST) {
			return false, nil
		}
		return false, err
	}
	return true, nil
}
func discardHeldFile(file *heldFile) error {
	return unix.Unlinkat(int(file.parent.file().Fd()), filepath.Base(file.path), 0)
}
