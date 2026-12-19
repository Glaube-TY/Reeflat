package storage

import (
	"context"
	"errors"
	"io/fs"
	"os"
	"regexp"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrExtensionCleanup = errors.New("extension_package_cleanup_pending")

func (r *Root) prunePluginPackages(ctx context.Context, key string, selection *FileMetadata) error {
	r.mu.Lock()
	defer r.mu.Unlock()

	files := r.extensionFiles()
	current, err := files.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", selection.FileID)
	if err != nil || current.control.ExpectedRevision+1 != selection.Revision {
		return errors.Join(ErrConflict, err)
	}
	pending, err := files.pendingFileWritesLocked(ctx)
	if err != nil {
		return err
	}
	if len(pending) != 0 {
		return ErrUnknown
	}

	retained, err := r.installedPackageDirectories(ctx, key)
	if err != nil {
		return err
	}
	return r.cleanPackageFiles(ctx, key, retained)
}

var legacyVersionDirectory = regexp.MustCompile(`^[0-9]+\.[0-9]+\.[0-9]+$`)

func legacyPackageName(name string) bool {
	switch name {
	case "package.reefplugin", "package.reeftheme", "package.reeficon":
		return true
	}
	return false
}

func packageStagingName(name string) bool {
	id, found := strings.CutPrefix(name, ".staging-")
	return found && contract.IsID(id)
}

func (r *Root) cleanPackageFiles(ctx context.Context, key string, retained map[string]bool) error {
	directories, _, err := r.pluginPackageDirectories(key)
	if err != nil {
		return err
	}
	for _, directory := range directories {
		entries, err := fs.ReadDir(r.dir.FS(), directory)
		if err != nil {
			return err
		}
		for _, entry := range entries {
			if err := ctx.Err(); err != nil {
				return err
			}
			name := directory + "/" + entry.Name()
			if entry.IsDir() {
				if !legacyVersionDirectory.MatchString(entry.Name()) {
					continue
				}
				files, err := fs.ReadDir(r.dir.FS(), name)
				if err != nil {
					return err
				}
				for _, file := range files {
					if !legacyPackageName(file.Name()) && !packageStagingName(file.Name()) {
						return ErrUnsafePath
					}
					if err := r.dir.Remove(name + "/" + file.Name()); err != nil {
						return err
					}
				}
			} else if entry.Name() == "package.zip" {
				if retained[directory] {
					continue
				}
			} else if !legacyPackageName(entry.Name()) && !packageStagingName(entry.Name()) {
				return ErrUnsafePath
			}
			if err := r.dir.Remove(name); err != nil {
				return err
			}
		}
		if !retained[directory] {
			if err := r.dir.Remove(directory); err != nil && !errors.Is(err, os.ErrNotExist) {
				return err
			}
		}
	}
	return nil
}

func (r *Root) installedPackageDirectories(ctx context.Context, key string) (map[string]bool, error) {
	rows, err := r.db["core"].QueryContext(ctx, "SELECT scope,value_json FROM app_settings WHERE scope GLOB 'device:*' AND setting_key=?", installationPrefix+key)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	retained := map[string]bool{}
	for rows.Next() {
		var scope, encoded string
		if err := rows.Scan(&scope, &encoded); err != nil {
			return nil, err
		}
		record, err := decodeInstallation(strings.TrimPrefix(scope, "device:"), key, []byte(encoded))
		if err != nil {
			return nil, err
		}
		if !record.installed || record.source != PluginUser {
			continue
		}
		declaration, err := contract.DecodePluginDeclaration(record.descriptor)
		if err != nil {
			return nil, err
		}
		directory, err := r.pluginPackageDirectory(declaration)
		if err != nil {
			return nil, err
		}
		retained[directory] = true
	}
	return retained, rows.Err()
}
