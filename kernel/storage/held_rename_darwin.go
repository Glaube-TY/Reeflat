//go:build darwin || ios

package storage

import "golang.org/x/sys/unix"

func renameNoReplace(directory int, from string, destination int, to string) error {
	return unix.RenameatxNp(directory, from, destination, to, unix.RENAME_EXCL)
}
