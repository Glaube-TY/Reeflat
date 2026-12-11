//go:build !windows && !linux && !android

package storage

import (
	"golang.org/x/sys/unix"
	"os"
)

func syncDirectoryHandle(file *os.File) error {
	// shortcut: directory fsync is not Apple device durability qualification; M8 must prove its native barrier.
	return unix.Fsync(int(file.Fd()))
}
