package storage

import (
	"context"
	"errors"
	"os"
	"path"
	"path/filepath"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (s *Session) checkPresentationPath(ctx context.Context, fileID, location string) error {
	if s.owner == "platform" && strings.EqualFold(location, mobileHomePath) {
		return ErrForbidden
	}
	if !validDataPath(location) {
		return errors.New("invalid_argument")
	}
	if err := s.allowed(true); err != nil {
		return err
	}
	if err := requireProjectionBudget(ctx, s.root.db["runtime"]); err != nil {
		return err
	}
	rows, err := queryRows(ctx, s.root.db["runtime"], "SELECT "+projectionColumns+" FROM plugin_file_projections WHERE module_key=? AND file_id!=? AND ("+
		"reeflat_path_matches(json_extract(descriptor,'$.location'),?) OR reeflat_path_matches(json_extract(descriptor,'$.nextLocation'),?))", s.owner, fileID, location, location)
	if err != nil {
		return err
	}
	for _, row := range rows {
		p, err := projectionFromRow(row.(map[string]any))
		if err != nil {
			return err
		}
		for _, other := range []string{p.location, p.nextLocation} {
			if other != "" && strings.EqualFold(location, other) && (p.baseline == nil || !p.baseline.ContentDeleted || p.phase != "ready") {
				return ErrConflict
			}
		}
	}
	current, err := s.projection(ctx, fileID)
	if err != nil {
		return err
	}
	if current != nil && strings.EqualFold(current.location, location) {
		return nil
	}
	full := "files/" + s.owner + "/" + location
	if _, err := s.root.dir.Lstat(full); !errors.Is(err, os.ErrNotExist) {
		return errors.Join(ErrConflict, err)
	}
	// Existing ancestors must be ordinary directories; creation/publication repeats this check under pins.
	for parent := path.Dir(full); parent != "files" && parent != "."; parent = path.Dir(parent) {
		info, err := s.root.dir.Lstat(parent)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return err
		}
		if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return ErrConflict
		}
	}
	return nil
}

func (s *Session) relocateFile(ctx context.Context, control fileControl, location string) error {
	if control.isMobileHome() {
		return ErrForbidden
	}
	p, err := s.projection(ctx, control.FileID)
	if err != nil {
		return err
	}
	if p == nil || p.phase != "ready" || !sameFileControl(p.baseline, &control) {
		return ErrConflict
	}
	if p.location == location {
		return nil
	}
	if control.ContentDeleted {
		return ErrConflict
	}
	if err := s.checkPresentationPath(ctx, control.FileID, location); err != nil {
		return err
	}
	stage, err := contract.NewID()
	if err != nil {
		return err
	}
	backup, err := contract.NewID()
	if err != nil {
		return err
	}
	next := *p
	next.revision++
	next.phase = "preparing"
	next.target = &control
	next.nextLocation = location
	next.stagingID = stage
	next.backupID = backup
	if err := s.saveProjection(ctx, p, &next); err != nil {
		return err
	}
	return s.finishFileRelocation(ctx, &next)
}

// Resume only a recorded namespace move. The original Markdown commit is never replayed.
func (s *Session) finishFileRelocation(ctx context.Context, p *fileProjection) (resultErr error) {
	if p.phase != "preparing" || p.location == p.nextLocation || p.nextLocation == "" || !sameFileControl(p.baseline, p.target) || p.target.ContentDeleted {
		return ErrIncompatible
	}
	check := func() error {
		if err := ctx.Err(); err != nil {
			return err
		}
		return s.allowed(true)
	}
	if err := check(); err != nil {
		return err
	}
	if _, err := s.presentationWork(ctx, nil).bytesFor(p.target); err != nil {
		return err
	}
	oldParent := "files/" + s.owner + "/" + path.Dir(p.location)
	parent, err := s.root.ensurePresentedParent("files/" + s.owner + "/" + p.nextLocation)
	if err != nil {
		return err
	}
	if err := normalizePresentationParents(s.root.path, "files/"+s.owner+"/"+p.nextLocation, check); err != nil {
		return err
	}
	source, err := pinDirectory(filepath.Join(s.root.path, filepath.FromSlash(oldParent)), true)
	if err != nil {
		return err
	}
	defer func() {
		if source != nil {
			resultErr = errors.Join(resultErr, source.close())
		}
	}()
	destination, err := pinDirectory(filepath.Join(s.root.path, filepath.FromSlash(parent)), true)
	if err != nil {
		return err
	}
	defer func() {
		if destination != nil {
			resultErr = errors.Join(resultErr, destination.close())
		}
	}()
	open := func(directory *directoryPin, leaf string) (*heldFile, error) {
		if err := check(); err != nil {
			return nil, err
		}
		f, err := directory.openFile(leaf, false, true)
		if errors.Is(err, os.ErrNotExist) {
			return nil, nil
		}
		if err != nil {
			return nil, err
		}
		body, err := f.read(MaxFileBytes)
		if err != nil || int64(len(body)) != p.target.Size || digest(body) != p.target.ContentHash {
			return nil, errors.Join(ErrExternal, err, f.close())
		}
		return f, nil
	}
	stageName := "staging-" + p.stagingID
	staged, err := open(source, stageName)
	if err != nil {
		return err
	}
	if staged == nil {
		previous, err := open(source, path.Base(p.location))
		if err != nil {
			return err
		}
		if previous != nil {
			if err := check(); err != nil {
				return errors.Join(err, previous.close())
			}
			moved, moveErr := previous.moveNoReplace(stageName)
			closeErr := previous.close()
			if moveErr != nil || !moved || closeErr != nil {
				return errors.Join(ErrExternal, moveErr, closeErr)
			}
			if err := source.synchronize(); err != nil {
				return err
			}
			if s.root.fail != nil {
				if err := s.root.fail("relocation-staged"); err != nil {
					return err
				}
			}
			staged, err = open(source, stageName)
			if err != nil {
				return err
			}
		}
	}
	if staged != nil {
		if err := check(); err != nil {
			return errors.Join(err, staged.close())
		}
		moved, moveErr := staged.moveToNoReplace(destination, path.Base(p.nextLocation))
		closeErr := staged.close()
		if moveErr != nil || !moved || closeErr != nil {
			return errors.Join(ErrExternal, moveErr, closeErr)
		}
	}
	visible, err := open(destination, path.Base(p.nextLocation))
	if err != nil {
		return err
	}
	if visible == nil {
		return ErrExternal
	}
	if err := check(); err != nil {
		return errors.Join(err, visible.close())
	}
	err = errors.Join(visible.synchronize(), visible.close())
	if err != nil {
		return err
	}
	if err := source.synchronize(); err != nil {
		return err
	}
	if err := destination.synchronize(); err != nil {
		return err
	}
	if s.root.fail != nil {
		if err := s.root.fail("relocation-published"); err != nil {
			return err
		}
	}
	next := *p
	next.revision++
	next.phase = "ready"
	next.location = p.nextLocation
	next.nextLocation = ""
	next.target = nil
	next.stagingID = ""
	next.backupID = ""
	if err := s.saveProjection(ctx, p, &next); err != nil {
		return err
	}
	err = errors.Join(source.close(), destination.close())
	source = nil
	destination = nil
	if err != nil {
		return err
	}
	s.root.pruneEmptyPresentedParents(s.owner, oldParent)
	return nil
}
