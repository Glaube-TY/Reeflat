package storage

import (
	"context"
	"errors"
	"io/fs"
	"os"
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
	versionDirectories, _, err := r.pluginPackageDirectories(key)
	if err != nil {
		return err
	}
	for _, directory := range versionDirectories {
		if retained[directory] {
			continue
		}
		if err := ctx.Err(); err != nil {
			return err
		}
		entries, err := fs.ReadDir(r.dir.FS(), directory)
		if err != nil {
			return err
		}
		if len(entries) > 1 || len(entries) == 1 && entries[0].Name() != "package.reefplugin" {
			continue
		}
		if len(entries) == 1 {
			archive := directory + "/package.reefplugin"
			source, err := r.read(archive, contract.MaxPluginPackageBytes)
			if err != nil {
				return err
			}
			pkg, err := contract.DecodeExtensionPackage(source)
			if err != nil {
				return err
			}
			declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
			if err != nil || declaration.Key != key {
				return errors.Join(ErrIncompatible, err)
			}
			declared, err := r.pluginPackageDirectory(declaration)
			if err != nil || declared != directory {
				return errors.Join(ErrIncompatible, err)
			}
			if err := r.dir.Remove(archive); err != nil && !errors.Is(err, os.ErrNotExist) {
				return err
			}
		}
		if err := r.dir.Remove(directory); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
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
