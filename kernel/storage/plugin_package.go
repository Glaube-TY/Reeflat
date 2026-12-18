package storage

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxStoredPluginPackages = 128

var ErrPackageQuota = errors.New("plugin_package_quota_exceeded")

func (r *Root) pluginPackageDirectory(declaration *contract.PluginDeclaration) (string, error) {
	if !validFileLeaf(declaration.Key) || !validFileLeaf(declaration.Version) {
		return "", ErrUnsafePath
	}
	base := "plugins/"
	if declaration.Appearance != nil {
		base = "themes/"
	}
	return base + declaration.Key + "/" + declaration.Version, nil
}

func (r *Root) CheckPluginPackage(ctx context.Context, pkg *contract.PackageEnvelope, declaration *contract.PluginDeclaration) error {
	if pkg == nil || declaration == nil || !extensionKey(declaration.Key) {
		return ErrForbidden
	}
	directory, err := r.pluginPackageDirectory(declaration)
	if err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	bytesOnDisk, err := r.read(directory+"/package.reefplugin", contract.MaxPluginPackageBytes)
	if errors.Is(err, os.ErrNotExist) {
		return r.pluginPackageBudget()
	}
	if err != nil {
		return err
	}
	if !bytes.Equal(bytesOnDisk, pkg.Bytes()) {
		return ErrConflict
	}
	return nil
}

// StorePluginPackage only publishes inert distribution bytes. Selection and execution are separate.
func (r *Root) StorePluginPackage(ctx context.Context, pkg *contract.PackageEnvelope) (resultErr error) {
	if pkg == nil {
		return ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil {
		return err
	}
	if !extensionKey(declaration.Key) {
		return ErrForbidden
	}
	if _, err := compilePluginStorage(declaration); err != nil {
		return err
	}
	relative, err := r.pluginPackageDirectory(declaration)
	if err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	for _, directory := range []string{filepath.ToSlash(filepath.Dir(relative)), relative} {
		if err := r.ensureDirectory(directory); err != nil {
			return err
		}
	}
	pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(relative)), true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, pin.close()) }()
	existing, err := pin.openFile("package.reefplugin", false, true)
	if err == nil {
		content, readErr := existing.read(contract.MaxPluginPackageBytes)
		if readErr != nil || !bytes.Equal(content, pkg.Bytes()) {
			return errors.Join(ErrConflict, readErr, existing.close())
		}
		syncErr := existing.synchronize()
		closeErr := existing.close()
		if syncErr != nil || closeErr != nil {
			return errors.Join(ErrUnknown, syncErr, closeErr)
		}
		return pin.synchronize()
	}
	if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if err := r.pluginPackageBudget(); err != nil {
		return err
	}
	id, err := contract.NewID()
	if err != nil {
		return err
	}
	staged, err := pin.openFile(".staging-"+id, true, true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, staged.close()) }()
	if err := staged.write(pkg.Bytes()); err != nil {
		return err
	}
	if err := staged.synchronize(); err != nil {
		return err
	}
	if err := pin.synchronize(); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("plugin-package-staged"); err != nil {
			return errors.Join(ErrUnknown, err)
		}
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	moved, err := staged.moveNoReplace("package.reefplugin")
	if err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if !moved {
		return ErrConflict
	}
	if err := pin.synchronize(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	content, err := staged.read(contract.MaxPluginPackageBytes)
	if err != nil || !bytes.Equal(content, pkg.Bytes()) {
		return errors.Join(ErrUnknown, err)
	}
	if r.fail != nil {
		if err := r.fail("plugin-package-published"); err != nil {
			return errors.Join(ErrUnknown, err)
		}
	}
	return nil
}

// LoadPluginPackage resolves only the selected user package, never a scan result or self-reported source.
func (r *Root) LoadPluginPackage(ctx context.Context, expected *PluginInstallation) (pkg *contract.PackageEnvelope, resultErr error) {
	if expected == nil || expected.source != PluginUser {
		return nil, ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(expected.descriptor)
	if err != nil {
		return nil, err
	}
	if _, err := r.CheckPluginVersion(ctx, declaration); err != nil {
		return nil, err
	}
	relative, err := r.pluginPackageDirectory(declaration)
	if err != nil {
		return nil, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	records, err := r.pluginInstallations(ctx, expected.device)
	if err != nil {
		return nil, err
	}
	var current *PluginInstallation
	for _, record := range records {
		if record.key == expected.key {
			current = record
		}
	}
	if !sameInstallation(current, expected) {
		return nil, ErrConflict
	}
	if err := r.check(relative, false); err != nil {
		return nil, err
	}
	pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(relative)), false)
	if err != nil {
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, pin.close()) }()
	file, err := pin.openFile("package.reefplugin", false, false)
	if err != nil {
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, file.close()) }()
	content, err := file.read(contract.MaxPluginPackageBytes)
	if err != nil {
		return nil, err
	}
	pkg, err = contract.DecodeExtensionPackage(content)
	if err != nil {
		return nil, err
	}
	if pkg.Digest() != current.digest || !bytes.Equal(pkg.Declaration(), current.descriptor) {
		return nil, ErrIncompatible
	}
	return pkg, nil
}

// Package files, including retained interrupted staging, share one bounded Root budget.
func (r *Root) pluginPackageBudget() error {
	_, count, err := r.pluginPackageDirectories("")
	if err == nil && count >= maxStoredPluginPackages {
		return ErrPackageQuota
	}
	return err
}
func (r *Root) pluginPackageDirectories(key string) ([]string, int, error) {
	versionDirectories := []string{}
	directories, files := 0, 0
	var visit func(string, int) error
	visit = func(relative string, depth int) (resultErr error) {
		if err := r.check(relative, false); err != nil {
			return err
		}
		pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(relative)), false)
		if err != nil {
			return err
		}
		defer func() { resultErr = errors.Join(resultErr, pin.close()) }()
		entries, err := pin.file().ReadDir(maxStoredPluginPackages*2 + 1)
		if err != nil && !errors.Is(err, io.EOF) {
			return err
		}
		if len(entries) > maxStoredPluginPackages*2 {
			return ErrPackageQuota
		}
		for _, entry := range entries {
			if depth == 0 && entry.Name() == ".nosync" {
				body, err := r.read(relative+"/.nosync", 256)
				if err != nil || string(body) != noSyncMarker {
					return ErrIncompatible
				}
				continue
			}
			if !validFileLeaf(entry.Name()) || entry.Type()&os.ModeSymlink != 0 {
				return ErrUnsafePath
			}
			child := relative + "/" + entry.Name()
			info, err := entry.Info()
			if err != nil {
				return err
			}
			if info.IsDir() {
				directories++
				if depth == 1 {
					versionDirectories = append(versionDirectories, child)
				}
				if depth >= 2 || directories > maxStoredPluginPackages*2 {
					return ErrPackageQuota
				}
				if err := visit(child, depth+1); err != nil {
					return err
				}
			} else {
				if !info.Mode().IsRegular() || depth != 2 {
					return ErrUnsafePath
				}
				if entry.Name() != "package.reefplugin" && (!strings.HasPrefix(entry.Name(), ".staging-") || !contract.IsID(strings.TrimPrefix(entry.Name(), ".staging-"))) {
					return ErrUnsafePath
				}
				files++
				if files > maxStoredPluginPackages || info.Size() > contract.MaxPluginPackageBytes {
					return ErrPackageQuota
				}
				if err := r.check(child, false); err != nil {
					return err
				}
			}
		}
		return pin.verify()
	}
	for _, container := range []string{"plugins", "themes"} {
		directory, depth := container, 0
		if key != "" {
			directory, depth = container+"/"+key, 1
			if err := r.check(directory, false); errors.Is(err, os.ErrNotExist) {
				continue
			} else if err != nil {
				return nil, 0, err
			}
		}
		if err := visit(directory, depth); err != nil {
			return nil, 0, err
		}
	}
	return versionDirectories, files, nil
}
