package storage

import (
	"context"
	"errors"
	"os"
	"time"
)

// Explicit recovery completes only the protected original, after checking every extant byte under pinned names.
func (s *Session) reconcileScopedFile(ctx context.Context, parent *directoryPin, leaf string, value *scopedFileRequest) (map[string]any, error) {
	if int64(len(value.Body)) != value.TotalBytes {
		return nil, ErrIncompatible
	}
	open := func(name string) (*heldFile, string, error) {
		file, err := parent.openFile(name, false, true)
		if errors.Is(err, os.ErrNotExist) {
			return nil, "", nil
		}
		if err != nil {
			return nil, "", err
		}
		body, err := file.read(MaxFileBytes)
		if err != nil {
			file.close()
			return nil, "", err
		}
		return file, digest(body), nil
	}
	target, targetHash, err := open(leaf)
	if err != nil {
		return nil, err
	}
	if target != nil {
		defer target.close()
	}
	backup, backupHash, err := open(".reeflat-backup-" + value.RequestID)
	if err != nil {
		return nil, err
	}
	if backup != nil {
		defer backup.close()
	}
	stage, stageHash, err := open(".reeflat-write-" + value.RequestID)
	if err != nil {
		return nil, err
	}
	if stage != nil {
		defer stage.close()
	}
	expected := ""
	if value.ExpectedHash != nil {
		expected = *value.ExpectedHash
	}
	if backup != nil && (expected == "" || backupHash != expected) {
		return nil, ErrExternal
	}
	if stage != nil && (value.Delete || stageHash != digest(value.Body)) {
		return nil, ErrExternal
	}
	published := !value.Delete && target != nil && targetHash == digest(value.Body) && stage == nil || value.Delete && target == nil && backup != nil
	if !published {
		if !value.Delete && stage == nil || target == nil && expected != "" && backup == nil {
			return nil, ErrUnknown
		}
		if target != nil {
			if backup != nil || expected == "" || targetHash != expected {
				return nil, ErrExternal
			}
			if moved, err := target.moveNoReplace(".reeflat-backup-" + value.RequestID); err != nil || !moved {
				return nil, errors.Join(ErrUnknown, err)
			}
			backup = target
		} else if value.Delete && backup == nil {
			return nil, ErrUnknown
		}
		if !value.Delete {
			if moved, err := stage.moveNoReplace(leaf); err != nil || !moved {
				return nil, errors.Join(ErrUnknown, err)
			}
		}
	} else if expected != "" && backup == nil {
		return nil, ErrUnknown
	}
	if err := parent.synchronize(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if _, err := s.root.db["runtime"].ExecContext(ctx, "UPDATE plugin_scoped_file_requests SET phase='committed' WHERE request_id=? AND phase='prepared'", value.RequestID); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	value.Phase = "committed"
	if value.Scope == "external" && s.root.trackWrites.Load() {
		s.root.savedAt.Store(time.Now().UnixNano())
	}
	if backup != nil && !value.Delete {
		_ = backup.discard()
	}
	return scopedProgress(value), nil
}
