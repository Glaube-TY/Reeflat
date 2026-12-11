package storage

import "golang.org/x/sys/unix"

// App-private paths have searchable ancestors that cannot be listed; retain their identities without read access.
func ancestorDirectoryFlags() int {
	return unix.O_PATH | unix.O_DIRECTORY | unix.O_CLOEXEC | unix.O_NOFOLLOW
}
