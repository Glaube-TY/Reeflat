package storage

import (
	"archive/zip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/ncruces/go-sqlite3/driver"
)

const backupMetadataPath = "backup_metadata.json"
const serverKeyPath = "files/.platform/server.key"

type BackupMetadata struct {
	Features storeFeatures `json:"requiredFeatures"`

	Format        string      `json:"format"`
	Schema        int         `json:"schema"`
	MinAppVersion string      `json:"minAppVersion"`
	Scope         string      `json:"scope"`
	Encryption    string      `json:"encryption"`
	MemberIndex   backupIndex `json:"memberIndex"`
	BackupID      string      `json:"backupId"`
	DataSpaceID   string      `json:"dataSpaceId"`
	CreatedAt     int64       `json:"createdAt"`
	FilesCount    int         `json:"filesCount"`
	Snapshot      bool        `json:"snapshot,omitempty"`
}

// CreateBackup captures committed SQLite pages and their files under the Root write lock.
func (r *Root) CreateBackup(ctx context.Context, destPath string) (*BackupMetadata, error) {
	return r.createBackup(ctx, destPath, false)
}

func (r *Root) createBackup(ctx context.Context, destPath string, snapshot bool) (_ *BackupMetadata, resultErr error) {
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	destination, err := filepath.Abs(destPath)
	if err != nil || destPath == "" || !validFileLeaf(filepath.Base(destination)) {
		return nil, errors.Join(ErrUnsafePath, err)
	}
	relative, err := filepath.Rel(r.path, destination)
	if snapshot {
		if filepath.Dir(destination) != filepath.Join(r.path, snapshotDirectory) {
			return nil, ErrUnsafePath
		}
	} else if err == nil && (relative == "." || backupRootEntry(strings.ToLower(filepath.ToSlash(relative)))) {
		return nil, ErrUnsafePath
	}

	r.attachments.gate.RLock()
	defer r.attachments.gate.RUnlock()
	r.attachments.backup.Lock()
	defer r.attachments.backup.Unlock()
	r.mu.Lock()
	locked := true
	defer func() {
		if locked {
			r.mu.Unlock()
		}
	}()
	if r.closed.Load() {
		return nil, ErrConflict
	}
	if err := r.verifyDirectoryPins(); err != nil {
		return nil, err
	}

	if r.generation != nil && r.generation.Features.Sparse() {
		if err := r.inspectManifest(); err != nil {
			return nil, err
		}
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	parentPath := filepath.Dir(destination)
	if err := os.MkdirAll(parentPath, 0700); err != nil {
		return nil, err
	}
	parent, err := pinBackupParent(parentPath)
	if err != nil {
		return nil, err
	}
	defer func() { resultErr = errors.Join(resultErr, parent.close()) }()

	archive, err := parent.openFile(".reeflat-backup-"+id+".zip", true, true)
	if err != nil {
		return nil, err
	}
	defer func() {
		if archive.created {
			resultErr = errors.Join(resultErr, archive.discard())
		}
		resultErr = errors.Join(resultErr, archive.close())
	}()

	zw := zip.NewWriter(archive.file)
	var members []backupMember
	meta := &BackupMetadata{Format: "reeflat-backup", Schema: 1, MinAppVersion: "0.0.4", Scope: "workspace-full", Encryption: "none", BackupID: id, DataSpaceID: r.spaceID, CreatedAt: time.Now().Unix(), Snapshot: snapshot}
	if r.generation != nil {
		meta.Features = r.generation.Features
	}
	add := func(name string, input io.Reader) error {
		if err := ctx.Err(); err != nil {
			return err
		}
		method := uint16(zip.Deflate)
		if snapshot || strings.HasPrefix(name, sparseObjects+"/") {
			method = zip.Store
		}
		entry, err := zw.CreateHeader(&zip.FileHeader{Name: name, Method: method})
		if err != nil {
			return err
		}
		if len(members) >= maxBackupMembers || !validBackupMember(name) {
			return ErrIncompatible
		}
		h := sha256.New()
		n, err := io.Copy(io.MultiWriter(entry, h), io.LimitReader(backupReader{ctx, input}, (1<<40)+1))
		if n > 1<<40 {
			return ErrIncompatible
		}
		if err != nil {
			return err
		}
		members = append(members, backupMember{name, n, hex.EncodeToString(h.Sum(nil))})
		meta.FilesCount++
		return nil
	}

	addRootFile := func(name string) error {
		if err := r.check(name, false); err != nil {
			return err
		}
		file, err := r.dir.Open(name)
		if err != nil {
			return err
		}
		return errors.Join(add(name, file), file.Close())
	}
	for _, name := range databaseNames {
		if err := r.backupDatabase(ctx, parentPath, name, add); err != nil {
			return nil, err
		}
	}
	if _, err := r.dir.Lstat("database/manifest.json"); err == nil {
		if err := addRootFile("database/manifest.json"); err != nil {
			return nil, err
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	if err := addRootFile(generationFloor); err != nil {
		return nil, err
	}
	if err := addRootFile("reeflat.json"); err != nil {
		return nil, err
	}
	var largeFiles []string
	for _, directory := range []string{"files", "plugins", "themes", "icons"} {
		if _, err := r.dir.Lstat(directory); errors.Is(err, os.ErrNotExist) && directory != "files" {
			continue
		}

		err := fs.WalkDir(r.dir.FS(), directory, func(name string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if entry.IsDir() || strings.EqualFold(name, serverKeyPath) {
				return nil
			}
			if !entry.Type().IsRegular() {
				return ErrUnsafePath
			}
			if (directory == "plugins" || directory == "themes") && (legacyPackageName(entry.Name()) || packageStagingName(entry.Name())) {
				return nil
			}
			if meta.Features.Sparse() && (strings.HasPrefix(name, sparseObjects+"/") || strings.HasPrefix(name, sparseIncoming+"/")) {
				largeFiles = append(largeFiles, name)
				return nil
			}
			return addRootFile(name)
		})
		if err != nil {
			return nil, err
		}
	}
	if meta.Features.Sparse() {
		refs, err := sparseReferences(ctx, r.db["state"])
		if err != nil {
			return nil, err
		}
		locked = false
		r.mu.Unlock()
		for hash, size := range refs {
			if err = r.checkObject(ctx, hash, size, io.Discard); err != nil {
				return nil, err
			}
		}
		for _, name := range largeFiles {
			if err = addRootFile(name); err != nil {
				return nil, err
			}
		}
	}
	meta.MemberIndex, err = writeBackupIndex(zw, members)
	if err != nil {
		return nil, err
	}
	entry, err := zw.Create(backupMetadataPath)
	if err != nil {
		return nil, err
	}
	if err := json.NewEncoder(entry).Encode(meta); err != nil {
		return nil, err
	}
	if err := zw.Close(); err != nil {
		return nil, err
	}
	if err := archive.synchronize(); err != nil {
		return nil, err
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if moved, err := archive.moveNoReplace(filepath.Base(destination)); err != nil || !moved {
		return nil, errors.Join(ErrConflict, err)
	}
	if err := parent.synchronize(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return meta, nil
}

func (r *Root) backupDatabase(ctx context.Context, parent, name string, add func(string, io.Reader) error) (resultErr error) {
	// Keep only one database image on disk while streaming the archive.
	temporary, err := os.CreateTemp(parent, ".reeflat-sqlite-")
	if err != nil {
		return err
	}
	destination := temporary.Name()
	defer func() { resultErr = errors.Join(resultErr, os.Remove(destination)) }()
	if err := temporary.Close(); err != nil {
		return err
	}
	conn, err := r.db[name].Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if err := conn.Raw(func(native any) error {
		source := native.(driver.Conn).Raw()
		previous := source.SetInterrupt(ctx)
		defer source.SetInterrupt(previous)
		backup, err := source.BackupInit("main", sqliteURI(destination, "rw"))
		if err != nil {
			return err
		}
		done, stepErr := backup.Step(-1)
		closeErr := backup.Close()
		if !done && stepErr == nil {
			stepErr = ErrConflict
		}
		return errors.Join(stepErr, closeErr)
	}); err != nil {
		return err
	}
	image, err := os.Open(destination)
	if err != nil {
		return err
	}
	return errors.Join(add(r.storeFile(name), image), image.Close())
}

func backupRootEntry(name string) bool {
	top, _, _ := strings.Cut(name, "/")
	return name == "reeflat.json" || top == "database" || top == "files" || top == "plugins" || top == "themes" || top == "icons"
}

// PrepareBackupRestore publishes an offline copy; opening it still requires the device-use lock.
func (r *Root) PrepareBackupRestore(ctx context.Context, backupPath, targetDir string) (BackupMetadata, error) {
	if backupPath == "" {
		return BackupMetadata{}, ErrUnsafePath
	}
	return r.prepareBackup(ctx, targetDir, func() (*zip.Reader, func() error, error) {
		archive, err := zip.OpenReader(backupPath)
		if err != nil {
			return nil, nil, err
		}
		return &archive.Reader, archive.Close, nil
	})
}

func (r *Root) PrepareManagedBackupRestore(ctx context.Context, backupName, requestID string) (BackupMetadata, string, error) {
	if !validFileLeaf(backupName) || !strings.HasSuffix(backupName, ".zip") || !contract.IsID(requestID) {
		return BackupMetadata{}, "", ErrUnsafePath
	}
	parentPath := filepath.Join(r.path, "backups")
	target := filepath.Join(filepath.Dir(r.path), "reeflat-restored-"+requestID)
	meta, err := r.prepareBackup(ctx, target, func() (*zip.Reader, func() error, error) {
		parent, err := pinBackupParent(parentPath)
		if err != nil {
			return nil, nil, fmt.Errorf("pin managed backup directory: %w", err)
		}
		archive, err := parent.openFile(backupName, false, false)
		if err != nil {
			return nil, nil, fmt.Errorf("open managed backup: %w", errors.Join(err, parent.close()))
		}
		closeArchive := func() error { return errors.Join(archive.close(), parent.close()) }
		info, err := archive.file.Stat()
		if err != nil {
			return nil, nil, errors.Join(err, closeArchive())
		}
		reader, err := zip.NewReader(archive.file, info.Size())
		if err != nil {
			return nil, nil, errors.Join(err, closeArchive())
		}
		return reader, closeArchive, nil
	})
	return meta, target, err
}

func (r *Root) restoreServerKey() ([]byte, error) {
	key, err := r.read(serverKeyPath, 32)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil || len(key) != 32 {
		clear(key)
		return nil, errors.Join(ErrIncompatible, err)
	}
	return key, nil
}

func (r *Root) prepareBackup(ctx context.Context, targetDir string, openArchive func() (*zip.Reader, func() error, error)) (result BackupMetadata, resultErr error) {
	if contract.IsReadOnly(ctx) {
		return BackupMetadata{}, ErrForbidden
	}
	key, err := r.restoreServerKey()
	if err != nil {
		return BackupMetadata{}, err
	}
	defer clear(key)
	archive, closeArchive, err := openArchive()
	if err != nil {
		return BackupMetadata{}, err
	}
	defer func() { resultErr = errors.Join(resultErr, closeArchive()) }()
	return prepareBackupRestoreArchive(ctx, archive, targetDir, r.nativeSecrets, key, snapshotRestore{})
}

// RestoreBackup opens a prepared recovery copy using the original native protector when needed.
func RestoreBackup(ctx context.Context, backupPath, targetDir string, secrets platform.SecretProtector, plans ...*ModulePlan) (*Root, error) {
	_, err := prepareBackupRestore(ctx, backupPath, targetDir, secrets, nil, plans...)
	if err != nil {
		return nil, err
	}
	return Open(targetDir, false, secrets, plans...)
}

func prepareBackupRestore(ctx context.Context, backupPath, targetDir string, secrets platform.SecretProtector, key []byte, plans ...*ModulePlan) (_ BackupMetadata, resultErr error) {
	if backupPath == "" {
		return BackupMetadata{}, ErrUnsafePath
	}
	archive, err := zip.OpenReader(backupPath)
	if err != nil {
		return BackupMetadata{}, err
	}
	defer archive.Close()
	return prepareBackupRestoreArchive(ctx, &archive.Reader, targetDir, secrets, key, snapshotRestore{}, plans...)
}

func prepareBackupRestoreArchive(ctx context.Context, archive *zip.Reader, targetDir string, secrets platform.SecretProtector, key []byte, recovery snapshotRestore, plans ...*ModulePlan) (_ BackupMetadata, resultErr error) {
	if contract.IsReadOnly(ctx) {
		return BackupMetadata{}, ErrForbidden
	}
	if err := ctx.Err(); err != nil {
		return BackupMetadata{}, err
	}
	target, err := filepath.Abs(targetDir)
	if err != nil || targetDir == "" || !validFileLeaf(filepath.Base(target)) {
		return BackupMetadata{}, errors.Join(ErrUnsafePath, err)
	}
	original, err := emptyRestoreTarget(target)
	if err != nil {
		return BackupMetadata{}, err
	}
	meta, members, err := readBackupManifest(ctx, archive)
	if err != nil {
		return BackupMetadata{}, err
	}
	if meta.Snapshot != (recovery.record != nil) || recovery.record != nil && (recovery.record.Space != meta.DataSpaceID || recovery.record.Created != meta.CreatedAt) {
		return BackupMetadata{}, ErrIncompatible
	}

	parentPath := filepath.Dir(target)
	if meta.Features.Sparse() {
		if err := sparseRestoreBudget(parentPath, archive); err != nil {
			return BackupMetadata{}, err
		}
	}
	if err := os.MkdirAll(parentPath, 0700); err != nil {
		return BackupMetadata{}, err
	}
	parent, err := pinBackupParent(parentPath)
	if err != nil {
		return BackupMetadata{}, err
	}
	defer parent.close()
	anchor, err := os.OpenRoot(parentPath)
	if err != nil {
		return BackupMetadata{}, err
	}
	defer anchor.Close()

	id, err := contract.NewID()
	if err != nil {
		return BackupMetadata{}, err
	}
	stage := ".reeflat-restore-" + id
	if err := anchor.Mkdir(stage, 0700); err != nil {
		return BackupMetadata{}, err
	}
	identity, err := anchor.Lstat(stage)
	if err != nil {
		return BackupMetadata{}, err
	}
	published := false
	defer func() {
		if published {
			return
		}
		current, err := anchor.Lstat(stage)
		if err == nil && current.IsDir() && os.SameFile(current, identity) {
			err = anchor.RemoveAll(stage)
		}
		resultErr = errors.Join(resultErr, err)
	}()
	dir, err := anchor.OpenRoot(stage)
	if err != nil {
		return BackupMetadata{}, err
	}
	err = unpackBackup(ctx, archive, dir, !recovery.verifyOnly, members)
	if err == nil {
		err = dir.WriteFile(".kernel.lock", nil, 0600)
	}
	if err = errors.Join(err, dir.Close()); err != nil {
		return BackupMetadata{}, fmt.Errorf("unpack backup: %w", err)
	}

	root, err := openRoot(filepath.Join(parentPath, stage), false, secrets, false, true, plans...)
	if err != nil {
		return BackupMetadata{}, fmt.Errorf("validate restored workspace: %w", err)
	}
	if root.SpaceID() != meta.DataSpaceID || !recovery.matches(root) || root.generation.Features != meta.Features {
		return BackupMetadata{}, errors.Join(ErrIncompatible, root.Close())
	}
	if meta.Features.Sparse() {
		state, err := root.inspectDatabaseConnection("state")
		if err != nil {
			return BackupMetadata{}, errors.Join(err, root.Close())
		}
		if err = errors.Join(root.verifySparseFiles(ctx, state), state.Close()); err != nil {
			return BackupMetadata{}, errors.Join(err, root.Close())
		}
	}
	if len(key) != 0 {
		if err := root.exclusiveWrite(serverKeyPath, key); err != nil {
			return BackupMetadata{}, errors.Join(err, root.Close())
		}
	}
	if recovery.record != nil && !recovery.verifyOnly && !root.recoveryOffline {
		if err := root.exclusiveWrite(recoveryMarker, []byte(recovery.record.ID)); err != nil {
			return BackupMetadata{}, errors.Join(err, root.Close())
		}
	}
	if !recovery.verifyOnly {
		err = fs.WalkDir(root.dir.FS(), ".", func(name string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if err := ctx.Err(); err != nil {
				return err
			}
			if entry.IsDir() {
				return root.synchronizeDirectory(name)
			}
			return nil
		})
	}
	if err := errors.Join(err, root.Close()); err != nil {
		return BackupMetadata{}, err
	}
	if err := ctx.Err(); err != nil {
		return BackupMetadata{}, err
	}
	if err := parent.verify(); err != nil {
		return BackupMetadata{}, err
	}
	current, err := emptyRestoreTarget(target)
	if err != nil {
		return BackupMetadata{}, err
	}
	if (original == nil) != (current == nil) || original != nil && !os.SameFile(original, current) {
		return BackupMetadata{}, ErrConflict
	}
	leaf := filepath.Base(target)
	if current != nil {
		if err := anchor.Remove(leaf); err != nil {
			return BackupMetadata{}, err
		}
	}
	if err := anchor.Rename(stage, leaf); err != nil {
		if current != nil {
			err = errors.Join(err, anchor.Mkdir(leaf, current.Mode().Perm()))
		}
		return BackupMetadata{}, err
	}
	published = true
	if err := parent.synchronize(); err != nil {
		return BackupMetadata{}, errors.Join(ErrUnknown, err)
	}
	return meta, nil
}

func emptyRestoreTarget(target string) (os.FileInfo, error) {
	info, err := os.Lstat(target)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
		return nil, ErrUnsafePath
	}
	entries, err := os.ReadDir(target)
	if err != nil {
		return nil, err
	}
	if len(entries) != 0 {
		return nil, ErrConflict
	}
	return info, nil
}

func unpackBackup(ctx context.Context, zr *zip.Reader, dir *os.Root, durable bool, members map[string]backupMember) error {
	for _, name := range []string{"database", "plugins", "themes", "files/.platform/recovery", "files/.platform/transfers"} {
		if err := dir.MkdirAll(name, 0700); err != nil {
			return err
		}
	}
	seen := make(map[string]bool)
	for _, entry := range zr.File {
		key := strings.ToLower(entry.Name)
		if seen[key] || entry.UncompressedSize64 > 1<<40 {
			return ErrUnsafePath
		}
		seen[key] = true
		if err := ctx.Err(); err != nil {
			return err
		}
		name := strings.TrimSuffix(entry.Name, "/")
		if name == backupMetadataPath || name == backupIndexPath {
			continue
		}
		if !fs.ValidPath(name) || !backupRootEntry(name) {
			return ErrUnsafePath
		}
		for _, part := range strings.Split(name, "/") {
			if !validFileLeaf(part) {
				return ErrUnsafePath
			}
		}
		if entry.FileInfo().IsDir() {
			if err := dir.MkdirAll(name, 0700); err != nil {
				return err
			}
		} else if err := unpackBackupFile(ctx, dir, name, entry, durable, members[name]); err != nil {
			return err
		}
	}
	return nil
}

type backupReader struct {
	ctx context.Context
	io.Reader
}

func (r backupReader) Read(dst []byte) (int, error) {
	if err := r.ctx.Err(); err != nil {
		return 0, err
	}
	return r.Reader.Read(dst)
}

func unpackBackupFile(ctx context.Context, dir *os.Root, name string, entry *zip.File, durable bool, expected backupMember) error {
	if !entry.Mode().IsRegular() {
		return ErrUnsafePath
	}
	if err := dir.MkdirAll(path.Dir(name), 0700); err != nil {
		return err
	}
	in, err := entry.Open()
	if err != nil {
		return err
	}
	out, err := dir.OpenFile(name, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return errors.Join(err, in.Close())
	}
	h := sha256.New()
	n, err := io.Copy(io.MultiWriter(out, h), backupReader{ctx, in})
	if err == nil && (n != expected.Bytes || hex.EncodeToString(h.Sum(nil)) != expected.SHA256) {
		err = ErrIncompatible
	}
	if err == nil && durable {
		err = out.Sync()
	}
	return errors.Join(err, in.Close(), out.Close())
}
