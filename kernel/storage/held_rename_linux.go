//go:build linux || android

package storage

import "golang.org/x/sys/unix"

func renameNoReplace(directory int, from string, destination int, to string) error {
	return unix.Renameat2(directory, from, destination, to, unix.RENAME_NOREPLACE)
}
