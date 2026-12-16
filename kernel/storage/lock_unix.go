//go:build !windows

package storage

import (
	"io"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"syscall"
)

func lockDevice(identity string) (io.Closer, error) {
	if runtime.GOOS == "linux" || runtime.GOOS == "android" {
		return net.Listen("unix", "@reeflat-device-"+identity)
	}
	cache, err := os.UserCacheDir()
	if err != nil {
		return nil, err
	}
	directory := filepath.Join(cache, "Reeflat", "devices")
	if err := os.MkdirAll(directory, 0700); err != nil {
		return nil, err
	}
	root, err := os.OpenRoot(directory)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	file, err := root.OpenFile(identity, os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return nil, err
	}
	if err := singleLink(file); err != nil {
		file.Close()
		return nil, err
	}
	if err := lockFile(file); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func lockFile(file *os.File) error {
	return syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
}

type heldFileID struct{}

func (f *heldFile) singleFileInfo() (os.FileInfo, error) {
	held, err := f.file.Stat()
	if err != nil {
		return nil, err
	}
	return held, checkLinkCount(f.file, held)
}

func singleLink(file *os.File) error {
	info, err := file.Stat()
	if err != nil {
		return err
	}
	return checkLinkCount(file, info)
}

func checkLinkCount(_ *os.File, info os.FileInfo) error {
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || stat.Nlink != 1 {
		return ErrUnsafePath
	}
	return nil
}
