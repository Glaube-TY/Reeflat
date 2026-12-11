//go:build linux || android

package storage

import (
	"golang.org/x/sys/unix"
	"os"
)

func syncDirectoryHandle(file *os.File) error {
	var filesystem unix.Statfs_t
	if err := unix.Fstatfs(int(file.Fd()), &filesystem); err != nil {
		return err
	}
	// Preserve the original refusal of volatile, remote and unqualified filesystems.
	switch uint32(filesystem.Type) {
	case 0xef53, 0x58465342, 0x9123683e, 0xf2f52010:
		return unix.Fsync(int(file.Fd()))
	default:
		return ErrIncompatible
	}
}
