package account

import (
	"errors"
	"io/fs"
	"os"
	"syscall"
)

func init() {
	publishInstallationKey = publishAndroidInstallationKey
}

func publishAndroidInstallationKey(root *os.Root, pendingName, destination string) error {
	lock, err := root.OpenFile(".account-installation.lock", os.O_CREATE|os.O_RDWR|syscall.O_NOFOLLOW, 0600)
	if err != nil {
		return err
	}
	defer lock.Close()
	info, err := lock.Stat()
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() || info.Mode().Perm()&0077 != 0 {
		return ErrUnavailable
	}
	if err := syscall.Flock(int(lock.Fd()), syscall.LOCK_EX); err != nil {
		return err
	}
	if _, err := root.Lstat(destination); err == nil {
		return fs.ErrExist
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return root.Rename(pendingName, destination)
}
