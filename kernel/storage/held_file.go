package storage

import (
	"bytes"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

type heldFile struct {
	file     *os.File
	parent   *directoryPin
	path     string
	identity os.FileInfo
	fileID   heldFileID
	movable  bool
	created  bool
}

func validFileLeaf(name string) bool {
	if name == "" || name == "." || name == ".." || !utf8.ValidString(name) || len(utf16.Encode([]rune(name))) > 255 ||
		strings.HasSuffix(name, ".") || strings.HasSuffix(name, " ") || strings.ContainsAny(name, "<>:\"/\\|?*") ||
		strings.ContainsFunc(name, func(r rune) bool { return r < 32 }) {
		return false
	}
	base := strings.ToUpper(strings.TrimRight(strings.SplitN(name, ".", 2)[0], " "))
	switch base {
	case "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$":
		return false
	}
	letters := []rune(base)
	if len(letters) == 4 && (strings.HasPrefix(base, "COM") || strings.HasPrefix(base, "LPT")) && strings.ContainsRune("123456789¹²³", letters[3]) {
		return false
	}
	return true
}

func (p *directoryPin) openFile(leaf string, create, movable bool) (*heldFile, error) {
	return p.openRelative(leaf, create, movable, p.verify)
}

func (p *directoryPin) openRelative(leaf string, create, movable bool, verifyParent func() error) (*heldFile, error) {
	if !validFileLeaf(leaf) {
		return nil, ErrUnsafePath
	}
	if err := verifyParent(); err != nil {
		return nil, err
	}
	file, err := openHeldFile(p, leaf, create, movable)
	if err != nil {
		return nil, err
	}
	held := &heldFile{file: file, parent: p, path: filepath.Join(p.nodes[len(p.nodes)-1].path, leaf), movable: movable || create, created: create}
	held.identity, err = held.verifiedIdentity()
	if err != nil {
		file.Close()
		return nil, err
	}
	return held, nil
}
func (f *heldFile) verify() error {
	held, err := f.verifiedIdentity()
	if err != nil {
		return err
	}
	if !os.SameFile(held, f.identity) {
		return ErrUnsafePath
	}
	return nil
}
func (f *heldFile) verifiedIdentity() (os.FileInfo, error) {
	if err := f.parent.verify(); err != nil {
		return nil, err
	}
	return f.identityAfterParent()
}
func (f *heldFile) identityAfterParent() (os.FileInfo, error) {
	held, err := f.singleFileInfo()
	if err != nil {
		return nil, err
	}
	current, pathErr := os.Lstat(f.path)
	if pathErr != nil || !held.Mode().IsRegular() || !current.Mode().IsRegular() || !os.SameFile(held, current) {
		return nil, ErrUnsafePath
	}
	return held, nil
}
func (f *heldFile) read(maximum int64) ([]byte, error) {
	if err := f.verify(); err != nil {
		return nil, err
	}
	return f.readAfterOpen(maximum)
}
func (f *heldFile) readAfterOpen(maximum int64) ([]byte, error) {
	if _, err := f.file.Seek(0, io.SeekStart); err != nil {
		return nil, err
	}
	content, err := io.ReadAll(io.LimitReader(f.file, maximum+1))
	if err != nil || int64(len(content)) > maximum {
		return nil, errors.Join(ErrExternal, err)
	}
	if err := f.verify(); err != nil {
		return nil, err
	}
	return content, nil
}
func (f *heldFile) write(content []byte) error {
	if err := f.verify(); err != nil {
		return err
	}
	return f.writeAfterCreate(content)
}
func (f *heldFile) writeAfterCreate(content []byte) error {
	if !f.created {
		return ErrForbidden
	}
	if _, err := io.Copy(f.file, bytes.NewReader(content)); err != nil {
		return err
	}
	return f.verify()
}
func (f *heldFile) synchronize() error {
	if err := f.verify(); err != nil {
		return err
	}
	if err := f.file.Sync(); err != nil {
		return err
	}
	return f.verify()
}
func (f *heldFile) moveNoReplace(leaf string) (bool, error) {
	return f.moveToNoReplace(f.parent, leaf)
}
func (f *heldFile) moveToNoReplace(destination *directoryPin, leaf string) (bool, error) {
	return f.moveTo(destination, leaf, false)
}
func (f *heldFile) moveTo(destination *directoryPin, leaf string, replace bool) (bool, error) {
	if !f.movable {
		return false, ErrForbidden
	}
	if !validFileLeaf(leaf) {
		return false, ErrUnsafePath
	}
	if err := f.verify(); err != nil {
		return false, err
	}
	if destination != f.parent {
		if err := destination.verify(); err != nil {
			return false, err
		}
	}
	moved, err := moveHeldFile(f, destination, leaf, replace)
	if err != nil || !moved {
		return moved, err
	}
	f.created = false
	f.parent = destination
	f.path = filepath.Join(destination.nodes[len(destination.nodes)-1].path, leaf)
	return true, f.verify()
}
func (f *heldFile) discard() error {
	if !f.movable {
		return ErrForbidden
	}
	if err := f.verify(); err != nil {
		return err
	}
	return discardHeldFile(f)
}
func (f *heldFile) close() error { return f.file.Close() }
