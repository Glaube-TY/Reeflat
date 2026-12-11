package storage

import (
	"context"
	"errors"
	"path"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

func validDataPath(value string) bool {
	if value == "" || len(value) > 512 || !utf8.ValidString(value) || path.Clean(value) != value || strings.ContainsAny(value, "\\:\x00<>\"|?*") || strings.HasPrefix(value, "/") {
		return false
	}
	for _, part := range strings.Split(value, "/") {
		if part == "" || part == "." || part == ".." || strings.EqualFold(part, ".local") || strings.EqualFold(part, ".reeflat") || strings.EqualFold(part, ".nosync") || len(part) > 128 || strings.TrimRight(part, ". ") != part {
			return false
		}
		base := strings.ToUpper(strings.SplitN(part, ".", 2)[0])
		if base == "CON" || base == "PRN" || base == "AUX" || base == "NUL" || len(base) == 4 && (strings.HasPrefix(base, "COM") || strings.HasPrefix(base, "LPT")) && base[3] >= '0' && base[3] <= '9' {
			return false
		}
		for _, r := range part {
			if r < 32 || r == 127 {
				return false
			}
		}
	}
	return true
}

func fileDataPath(control *fileControl) string {
	if control.RelativePath != "" {
		return control.RelativePath
	}
	name := control.FileID
	if control.Extension != "" {
		name += "." + control.Extension
	}
	return name
}
func (r *Root) ensurePresentedParent(location string) (string, error) {
	parent := path.Dir(location)
	parts := strings.Split(parent, "/")
	for i := 2; i <= len(parts); i++ {
		if err := r.ensureDirectory(strings.Join(parts[:i], "/")); err != nil {
			return "", err
		}
	}
	return parent, nil
}

// Absolute paths within this plugin's own folder have the same identity as relative paths.
func (s *Session) DataPath(value string) (string, error) {
	if value == "" {
		value = "data.json"
	}
	if filepath.IsAbs(value) {
		rel, err := filepath.Rel(filepath.Join(s.root.path, "files", s.owner), value)
		if err != nil {
			return "", ErrForbidden
		}
		value = filepath.ToSlash(rel)
	}
	if !validDataPath(value) {
		return "", errors.New("invalid_argument")
	}
	return value, nil
}

func (s *Session) LookupFile(ctx context.Context, value string) (*FileMetadata, error) {
	return s.lookupFile(ctx, value, false)
}

func (s *Session) LookupLogicalFile(ctx context.Context, path string) (*FileMetadata, error) {
	return s.lookupFile(ctx, path, true)
}

func (s *Session) lookupFile(ctx context.Context, value string, logicalOnly bool) (*FileMetadata, error) {
	value, err := s.DataPath(value)
	if err != nil {
		return nil, err
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT request_id FROM plugin_file_write_intents WHERE module_key=? AND (CASE WHEN logical_path='' THEN file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END ELSE logical_path END)=? COLLATE NOCASE", s.owner, value)
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		var committed int
		if err := r.db["state"].QueryRowContext(ctx, "SELECT count(*) FROM managed_file_versions WHERE request_id=?", row.(map[string]any)["request_id"]).Scan(&committed); err != nil {
			return nil, err
		}
		if committed == 0 {
			return nil, ErrUnknown
		}
	}
	var uploading int
	if err := r.db["runtime"].QueryRowContext(ctx, "SELECT count(*) FROM plugin_file_uploads WHERE module_key=? AND logical_path=? COLLATE NOCASE", s.owner, value).Scan(&uploading); err != nil {
		return nil, err
	}
	if uploading != 0 {
		return nil, ErrUnknown
	}
	const logical = managedFileLogicalPath + "=? AND v.revision=f.revision"
	where, reference := logical, value
	if !logicalOnly {
		if err := requireProjectionBudget(ctx, r.db["runtime"]); err != nil {
			return nil, err
		}
		locations, err := queryRows(ctx, r.db["runtime"], "SELECT "+projectionColumns+" FROM plugin_file_projections WHERE module_key=?", s.owner)
		if err != nil {
			return nil, err
		}
		for _, row := range locations {
			p, err := projectionFromRow(row.(map[string]any))
			if err != nil {
				return nil, err
			}
			if !strings.EqualFold(p.location, value) && !strings.EqualFold(p.nextLocation, value) {
				continue
			}
			if p.phase != "ready" {
				return nil, ErrUnknown
			}
			if p.baseline == nil || p.baseline.ContentDeleted {
				continue
			}
			if where != logical {
				return nil, ErrConflict
			}
			where, reference = "f.file_id=? AND v.revision=f.revision", p.fileID
		}
	}
	record, err := s.fileRecord(ctx, r.db["state"], where, reference)
	if errors.Is(err, ErrNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if err := r.requireConflictFile(ctx, r.db["state"], s.owner, record.control.FileID); err != nil {
		return nil, err
	}
	item := metadata(record.control)
	return &item, nil
}

// Presentation paths are rebuildable locations; immutable file identity and receipts never change.
func (r *Root) presentedPath(ctx context.Context, control *fileControl) (string, error) {
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT "+projectionColumns+" FROM plugin_file_projections WHERE module_key=? AND file_id=?", control.ModuleKey, control.FileID)
	if err != nil {
		return "", err
	}
	location := fileDataPath(control)
	if len(rows) > 1 {
		return "", ErrIncompatible
	}
	if len(rows) == 1 {
		p, err := projectionFromRow(rows[0].(map[string]any))
		if err != nil {
			return "", err
		}
		location = p.location
	}
	return "files/" + control.ModuleKey + "/" + location, nil
}

func (r *Root) pruneEmptyPresentedParents(module, parent string) {
	for ; parent != "files/"+module && parent != "files/"+module+"/docs" && parent != "files"; parent = path.Dir(parent) {
		if err := r.dir.Remove(parent); err != nil {
			break
		}
	}
}
