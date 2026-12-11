//go:build !windows && !android

package storage

import "golang.org/x/sys/unix"

func ancestorDirectoryFlags() int {
	return unix.O_RDONLY | unix.O_DIRECTORY | unix.O_CLOEXEC | unix.O_NOFOLLOW
}
