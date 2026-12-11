package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type FileOpenRequest struct {
	FileID   string `json:"fileId"`
	Revision int64  `json:"revision"`
	Name     string `json:"name"`
}

func ValidFileOpenRequest(value FileOpenRequest) bool {
	return contract.IsID(value.FileID) && value.Revision > 0 && value.Revision < 9007199254740991 && validFileLeaf(value.Name)
}

func documentFileName(name string) bool {
	if !validFileLeaf(name) {
		return false
	}
	switch strings.ToLower(filepath.Ext(name)) {
	case ".txt", ".md", ".markdown", ".log", ".csv", ".tsv", ".json", ".xml", ".yaml", ".yml", ".toml", ".ini", ".pdf", ".rtf", ".doc", ".docx", ".odt", ".xls", ".xlsx", ".ods", ".ppt", ".pptx", ".odp", ".epub", ".mobi", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".avif", ".heic", ".mp3", ".wav", ".flac", ".ogg", ".m4a", ".mp4", ".mkv", ".mov", ".avi", ".webm", ".zip", ".7z", ".rar", ".tar", ".gz":
		return true
	}
	return false
}

func managedFilePrefix(hash string) string {
	return "files/.platform/open/" + hash[:2] + "/" + hash + "/"
}

// Open a reusable read-only snapshot: external editors must not mutate shared asset bytes.
func (s *Session) PrepareFileOpen(ctx context.Context, request FileOpenRequest) (platform.ManagedFile, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if !ValidFileOpenRequest(request) {
		return platform.ManagedFile{}, platform.ErrInvalid
	}
	control, content, err := s.readFileVersion(ctx, FileReadRequest{FileID: request.FileID, Revision: &request.Revision}, MaxFileBytes)
	if err != nil {
		return platform.ManagedFile{}, err
	}
	name := request.Name
	if filepath.Ext(name) == "" {
		name += "." + control.Extension
	}
	if !documentFileName(name) || !strings.EqualFold(filepath.Ext(name), "."+control.Extension) {
		return platform.ManagedFile{}, ErrForbidden
	}
	location := managedFilePrefix(control.ContentHash) + name
	previous, err := s.root.read(location, MaxFileBytes)
	if errors.Is(err, os.ErrNotExist) {
		if _, err := s.root.ensurePresentedParent(location); err != nil {
			return platform.ManagedFile{}, err
		}
		parent, pinErr := pinDirectory(filepath.Join(s.root.path, filepath.Dir(filepath.FromSlash(location))), true)
		if pinErr != nil {
			return platform.ManagedFile{}, pinErr
		}
		defer parent.close()
		if err := s.root.check(location, true); err != nil {
			return platform.ManagedFile{}, err
		}
		file, err := s.root.dir.OpenFile(location, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0444)
		if err != nil {
			return platform.ManagedFile{}, err
		}
		_, writeErr := file.Write(content)
		err = errors.Join(writeErr, file.Sync(), file.Close(), parent.synchronize())
		if err != nil {
			return platform.ManagedFile{}, err
		}
	} else if err != nil || int64(len(previous)) != control.Size || digest(previous) != control.ContentHash {
		return platform.ManagedFile{}, errors.Join(ErrIncompatible, err)
	}
	if err := s.allowed(false); err != nil {
		return platform.ManagedFile{}, err
	}
	return platform.ManagedFile{Path: location, ContentHash: control.ContentHash, Size: control.Size}, nil
}

// The native worker receives the Root only from its owning desktop process.
func WithManagedFile(ctx context.Context, directory string, spec platform.ManagedFile, action func(context.Context, string) error) error {
	if !bareHashPattern.MatchString(spec.ContentHash) || spec.Size < 0 || spec.Size > MaxFileBytes || !filepath.IsAbs(directory) || filepath.Clean(directory) != directory {
		return platform.ErrInvalid
	}
	prefix := managedFilePrefix(spec.ContentHash)
	name := strings.TrimPrefix(spec.Path, prefix)
	if name == spec.Path || !documentFileName(name) || prefix+name != spec.Path {
		return ErrForbidden
	}
	parent, err := pinDirectory(filepath.Join(directory, filepath.Dir(filepath.FromSlash(spec.Path))), false)
	if err != nil {
		return err
	}
	defer parent.close()
	file, err := parent.openFile(name, false, false)
	if err != nil {
		return err
	}
	defer file.close()
	content, err := file.read(MaxFileBytes)
	if err != nil || int64(len(content)) != spec.Size || digest(content) != spec.ContentHash {
		return errors.Join(ErrIncompatible, err)
	}
	return action(platform.WithDispatchCheck(ctx, func(now context.Context) error { return errors.Join(now.Err(), file.verify()) }), file.path)
}
