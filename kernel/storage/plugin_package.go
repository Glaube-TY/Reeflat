package storage

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxStoredPluginPackages = 128

var ErrPackageQuota = errors.New("plugin_package_quota_exceeded")

func (r *Root) pluginPackageDirectory(declaration *contract.PluginDeclaration) (string, error) {
	if !validFileLeaf(declaration.Key) {
		return "", ErrUnsafePath
	}
	base := "plugins/"
	if declaration.Appearance != nil {
		base = "themes/"
	}
	return base + declaration.Key, nil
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
	bytesOnDisk, err := r.read(directory+"/package.zip", contract.MaxPluginPackageBytes)
	if errors.Is(err, os.ErrNotExist) {
		return r.pluginPackageBudget()
	}
	if err != nil {
		return err
	}
	if !bytes.Equal(bytesOnDisk, pkg.Bytes()) {
		prior, err := contract.DecodeExtensionPackage(bytesOnDisk)
		if err == nil {
			before, err := contract.DecodePluginDeclaration(prior.Declaration())
			if err != nil || before.Key != declaration.Key || before.Version == declaration.Version {
				return ErrConflict
			}
		}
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
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	return r.publishPackage(ctx, declaration, pkg.Bytes(), nil)
}

func (r *Root) publishPackage(ctx context.Context, declaration *contract.PluginDeclaration, body []byte, commit func() error) (resultErr error) {
	relative, err := r.pluginPackageDirectory(declaration)
	if err != nil {
		return err
	}
	if err := r.ensureDirectory(relative); err != nil {
		return err
	}
	pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(relative)), true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, pin.close()) }()
	existing, err := pin.openFile("package.zip", false, false)
	var prior []byte
	if err == nil {
		prior, err = existing.read(contract.MaxPluginPackageBytes)
		if err = errors.Join(err, existing.close()); err != nil {
			return err
		}
		if bytes.Equal(prior, body) {
			if commit != nil {
				return commit()
			}
			return nil
		}
		if commit == nil {
			return ErrConflict
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	} else if err := r.pluginPackageBudget(); err != nil {
		return err
	}
	switched := false
	write := func(content []byte, rollback bool) (writeErr error) {
		id, err := contract.NewID()
		if err != nil {
			return err
		}
		staged, err := pin.openFile(".staging-"+id, true, true)
		if err != nil {
			return err
		}
		defer func() { writeErr = errors.Join(writeErr, staged.close()) }()
		if err := staged.write(content); err != nil {
			return err
		}
		if err := staged.synchronize(); err != nil {
			return err
		}
		if err := pin.synchronize(); err != nil {
			return err
		}
		if !rollback {
			if r.fail != nil {
				if err := r.fail("plugin-package-staged"); err != nil {
					return errors.Join(ErrUnknown, err)
				}
			}
			if err := ctx.Err(); err != nil {
				return err
			}
			if existing != nil {
				current, err := pin.openFile("package.zip", false, false)
				if err != nil {
					return err
				}
				observed, err := current.read(contract.MaxPluginPackageBytes)
				if err = errors.Join(err, current.close()); err != nil || !os.SameFile(existing.identity, current.identity) || !bytes.Equal(observed, prior) {
					return errors.Join(ErrConflict, err)
				}
			}
		}
		stored, err := staged.read(contract.MaxPluginPackageBytes)
		if err != nil || !bytes.Equal(stored, content) {
			return errors.Join(ErrUnknown, err)
		}
		moved, err := staged.moveTo(pin, "package.zip", existing != nil || rollback)
		switched = moved
		if err != nil {
			return errors.Join(ErrUnknown, err)
		}
		if !moved {
			return ErrConflict
		}
		return pin.synchronize()
	}
	err = write(body, false)
	if err == nil && r.fail != nil {
		if failure := r.fail("plugin-package-published"); failure != nil {
			err = errors.Join(ErrUnknown, failure)
		}
	}
	if commit != nil {
		if err == nil {
			err = commit()
		}
		if err != nil && switched {
			if existing != nil {
				return errors.Join(err, write(prior, true))
			}
			return errors.Join(err, r.dir.Remove(relative+"/package.zip"), pin.synchronize())
		}
	}
	return err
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
	file, err := pin.openFile("package.zip", false, false)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return nil, errors.Join(ErrPackageReinstall, err)
		}
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, file.close()) }()
	content, err := file.read(contract.MaxPluginPackageBytes)
	if err != nil {
		return nil, err
	}
	pkg, err = contract.DecodeExtensionPackage(content)
	if err != nil {
		return nil, errors.Join(ErrPackageReinstall, err)
	}
	if pkg.Digest() != current.digest || !bytes.Equal(pkg.Declaration(), current.descriptor) {
		return nil, errors.Join(ErrPackageReinstall, ErrIncompatible)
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
	packageDirectories := []string{}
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
				if depth == 0 {
					packageDirectories = append(packageDirectories, child)
				}
				if depth >= 2 || directories > maxStoredPluginPackages*2 {
					return ErrPackageQuota
				}
				if err := visit(child, depth+1); err != nil {
					return err
				}
			} else {
				if !info.Mode().IsRegular() || depth == 0 {
					return ErrUnsafePath
				}
				if legacyPackageName(entry.Name()) || depth == 2 && packageStagingName(entry.Name()) {
					continue
				}
				if depth != 1 {
					return ErrUnsafePath
				}
				if entry.Name() != "package.zip" && !packageStagingName(entry.Name()) {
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
		if depth == 1 {
			packageDirectories = append(packageDirectories, directory)
		}
		if err := visit(directory, depth); err != nil {
			return nil, 0, err
		}
	}
	return packageDirectories, files, nil
}
