//go:build !windows

package account

import (
	"os"
	"syscall"
)

func lockEntitlementCache(file *os.File) error {
	return syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
}
