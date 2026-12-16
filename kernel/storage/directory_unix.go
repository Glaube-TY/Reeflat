//go:build !windows

package storage

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"syscall"

	"golang.org/x/sys/unix"
)

func sameStorageVolume(a, b string) (bool, error) {
	var first, second unix.Stat_t
	if err := unix.Stat(a, &first); err != nil {
		return false, err
	}
	if err := unix.Stat(b, &second); err != nil {
		return false, err
	}
	return first.Dev == second.Dev, nil
}

func availableStorage(path string) (uint64, error) {
	var volume unix.Statfs_t
	if err := unix.Statfs(path, &volume); err != nil {
		return 0, err
	}
	return uint64(volume.Bavail) * uint64(volume.Bsize), nil
}

type directoryNode struct {
	path     string
	file     *os.File
	identity os.FileInfo
}
type directoryPin struct {
	nodes    []directoryNode
	writable bool
}

func pinBackupParent(path string) (*directoryPin, error) {
	return pinDirectory(path, true)
}

func pinDirectory(path string, writable bool) (_ *directoryPin, resultErr error) {
	absolute, err := filepath.Abs(path)
	if err != nil || absolute == "/" {
		return nil, ErrUnsafePath
	}
	pin := &directoryPin{writable: writable}
	defer func() {
		if resultErr != nil {
			pin.close()
		}
	}()
	fd, err := unix.Open("/", ancestorDirectoryFlags(), 0)
	if err != nil {
		return nil, err
	}
	file := os.NewFile(uintptr(fd), "/")
	info, err := file.Stat()
	if err != nil {
		file.Close()
		return nil, err
	}
	pin.nodes = append(pin.nodes, directoryNode{path: "/", file: file, identity: info})
	current := "/"
	parts := strings.Split(strings.TrimPrefix(absolute, "/"), "/")
	for i, part := range parts {
		if part == "" || part == "." || part == ".." {
			return nil, ErrUnsafePath
		}
		flags := ancestorDirectoryFlags()
		if i == len(parts)-1 {
			flags = unix.O_RDONLY | unix.O_DIRECTORY | unix.O_CLOEXEC | unix.O_NOFOLLOW
		}
		fd, err = unix.Openat(int(file.Fd()), part, flags, 0)
		if err != nil {
			return nil, err
		}
		current = filepath.Join(current, part)
		file = os.NewFile(uintptr(fd), current)
		info, err = file.Stat()
		if err != nil {
			file.Close()
			return nil, err
		}
		pin.nodes = append(pin.nodes, directoryNode{path: current, file: file, identity: info})
	}
	if err := pin.verify(); err != nil {
		return nil, err
	}
	return pin, nil
}
func (p *directoryPin) file() *os.File { return p.nodes[len(p.nodes)-1].file }
func (p *directoryPin) verify() error {
	return p.verifyAlongside(nil)
}
func (p *directoryPin) verifyLeaf() error {
	if p == nil || len(p.nodes) == 0 {
		return ErrUnsafePath
	}
	return p.verifyNodes(len(p.nodes)-1, nil)
}
func (p *directoryPin) verifyAlongside(previous *directoryPin) error {
	if p == nil || len(p.nodes) == 0 {
		return ErrUnsafePath
	}
	return p.verifyNodes(0, previous)
}
func (p *directoryPin) verifyNodes(start int, previous *directoryPin) error {
	for i := start; i < len(p.nodes); i++ {
		node := p.nodes[i]
		initial, ok := node.identity.Sys().(*syscall.Stat_t)
		var held, current syscall.Stat_t
		if !ok || syscall.Fstat(int(node.file.Fd()), &held) != nil || held.Mode&syscall.S_IFMT != syscall.S_IFDIR ||
			held.Dev != initial.Dev || held.Ino != initial.Ino {
			return ErrUnsafePath
		}
		if previous != nil && i < len(previous.nodes) && previous.nodes[i].path == node.path && os.SameFile(previous.nodes[i].identity, node.identity) {
			continue
		}
		if syscall.Lstat(node.path, &current) != nil || current.Mode&syscall.S_IFMT != syscall.S_IFDIR ||
			held.Dev != current.Dev || held.Ino != current.Ino {
			return ErrUnsafePath
		}
	}
	return nil
}
func (p *directoryPin) synchronize() error {
	if !p.writable {
		return ErrForbidden
	}
	if err := p.verify(); err != nil {
		return err
	}
	if err := syncDirectoryHandle(p.file()); err != nil {
		return err
	}
	return p.verify()
}
func (p *directoryPin) close() error {
	var failures []error
	for i := len(p.nodes) - 1; i >= 0; i-- {
		failures = append(failures, p.nodes[i].file.Close())
	}
	p.nodes = nil
	return errors.Join(failures...)
}
