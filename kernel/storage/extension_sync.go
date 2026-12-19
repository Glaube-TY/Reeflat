package storage

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"math"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrPackageReinstall = errors.New("package_reinstall_required")
var ErrExtensionUpgrade = errors.New("extension_update_incompatible")

type extensionChunk struct {
	FileID string `json:"fileId"`
	Hash   string `json:"hash"`
	Size   int    `json:"size"`
}
type extensionSelection struct {
	Format    int              `json:"format"`
	Key       string           `json:"key"`
	Digest    string           `json:"digest"`
	Installed bool             `json:"installed"`
	Enabled   bool             `json:"enabled"`
	Chunks    []extensionChunk `json:"chunks"`
}

// Platform packages use the existing managed-file journal, objects and conflict handling.
// The reserved platform namespace cannot be bound by a user plugin.
func (r *Root) extensionFiles() *Session {
	return &Session{root: r, owner: "platform", installation: r.localDeviceID, read: true, write: true}
}

func (r *Root) PendingExtensionWrites(ctx context.Context) ([]string, error) {
	return r.extensionFiles().PendingFileWrites(ctx)
}

func (r *Root) ExtensionStamp(ctx context.Context, device string) (string, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return "", err
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return "", err
	}
	files, err := queryRows(ctx, r.db["state"], "SELECT file_id,revision,logical_path FROM managed_files WHERE module_key='platform' AND logical_path LIKE 'extensions/%/selection.json' AND deleted_at IS NULL ORDER BY file_id LIMIT 129")
	if err != nil {
		return "", err
	}
	if len(files) > maxStoredPluginPackages {
		return "", ErrPackageQuota
	}
	return canonicalHash(map[string]any{"files": files, "conflicts": r.conflictCount})
}
func extensionPath(key string) string { return "extensions/" + key + "/selection.json" }
func extensionKey(key string) bool {
	if !contract.PluginKey(key) {
		return false
	}
	switch key {
	case "platform", "reeflat-default", "kestrel-web", "reeflat-linear", "welcome", "notes", "tasks", "launcher", "files", "calendar", "accounting", "journal", "capsules", "assistant":
		return false
	default:
		return true
	}
}

func (r *Root) writeExtensionFile(ctx context.Context, name string, body []byte, previous *FileMetadata) (*FileMetadata, error) {
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	s := r.extensionFiles()
	id, revision := "", int64(0)
	if previous != nil {
		id, revision = previous.FileID, previous.Revision
	} else {
		var err error
		id, err = contract.NewID()
		if err != nil {
			return nil, err
		}
	}
	request, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	if _, err := s.Put(ctx, PutRequest{RequestID: request, FileID: id, ExpectedRevision: revision, RelativePath: &name, Extension: name[strings.LastIndexByte(name, '.')+1:], Content: body}); err != nil {
		return nil, err
	}
	return s.LookupFile(ctx, name)
}

// PublishExtension first commits all bytes, then publishes one CAS selection referring to them.
// Interrupted writes remain protected by the same original managed-file requests.
func (r *Root) PublishExtension(ctx context.Context, pkg *contract.PackageEnvelope, installed, enabled bool) error {
	if pkg == nil || !installed && enabled {
		return ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil || !extensionKey(declaration.Key) {
		return errors.Join(ErrForbidden, err)
	}
	for _, view := range declaration.Views {
		if view.Kind == "component" {
			return ErrForbidden
		}
	}
	s := r.extensionFiles()
	previous, err := s.LookupFile(ctx, extensionPath(declaration.Key))
	if err != nil {
		return err
	}
	value, err := r.PublishExtensionResources(ctx, pkg)
	if err != nil {
		return err
	}
	value.Installed, value.Enabled = installed, enabled
	encoded, err := contract.MarshalJSON(value)
	if err != nil {
		return err
	}
	if previous != nil {
		stored, err := s.Get(ctx, previous.FileID)
		if err != nil {
			return err
		}
		if bytes.Equal(stored.Content, encoded) {
			if !installed {
				return nil
			}
			r.mu.Lock()
			defer r.mu.Unlock()
			if err := r.requireExtensionSelection(ctx, previous); err != nil {
				return err
			}
			return r.publishPackage(ctx, declaration, pkg.Bytes(), func() error { return nil })
		}
	}
	_, err = r.writeExtensionFile(ctx, extensionPath(value.Key), encoded, previous)
	return err
}

func (r *Root) publishedExtensionFile(ctx context.Context, name string) (*FileMetadata, []byte, error) {
	files := r.extensionFiles()
	metadata, err := files.LookupFile(ctx, name)
	if err != nil || metadata == nil {
		return nil, nil, err
	}
	stored, err := files.Get(ctx, metadata.FileID)
	return metadata, stored.Content, err
}

func (r *Root) committedExtensionFile(ctx context.Context, name string) (*FileMetadata, []byte, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	state := r.db["state"]
	if err := r.guardState(ctx, state); err != nil {
		return nil, nil, err
	}
	return r.extensionObject(ctx, state, name, true)
}

func (r *Root) extensionObject(ctx context.Context, state stateReader, name string, visible bool) (*FileMetadata, []byte, error) {
	record, err := r.managedFileRecord(ctx, state, "platform", "f.logical_path=? AND f.deleted_at IS NULL AND v.revision=f.revision", name)
	if errors.Is(err, ErrNotFound) {
		return nil, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	if visible {
		if err := r.requireConflictFile(ctx, state, "platform", record.control.FileID); err != nil {
			return nil, nil, err
		}
	}
	meta := metadata(record.control)
	body, err := r.fileObjectBytes(&record.control)
	return &meta, body, err
}

func (r *Root) admitExtensionForSyncProjection(ctx context.Context, key string) (string, error) {
	if !extensionKey(key) {
		return "", ErrForbidden
	}
	r.mu.Unlock()
	defer r.mu.Lock()
	value, pkg, file, err := r.readExtension(ctx, key, r.committedExtensionFile)
	if err != nil {
		return "", err
	}
	if value == nil {
		return "", ErrForbidden
	}
	if _, err := r.adoptExtension(ctx, r.localDeviceID, value, pkg, file); err != nil {
		return "", err
	}
	records, err := r.PluginInstallations(ctx, r.localDeviceID)
	if err != nil {
		return "", err
	}
	for _, record := range records {
		if record.Key() == key {
			return record.ID(), nil
		}
	}
	return "", ErrForbidden
}

func readExtensionSelection(ctx context.Context, key string, lookup func(context.Context, string) (*FileMetadata, []byte, error)) (*extensionSelection, *FileMetadata, error) {
	file, contents, err := lookup(ctx, extensionPath(key))
	if err != nil || file == nil {
		return nil, nil, err
	}
	var value extensionSelection
	var fields map[string]any
	if contract.Decode(contents, &fields) != nil || len(fields) != 6 || contract.Decode(contents, &value) != nil || value.Format != 1 || value.Key != key || !extensionKey(key) || !bareHashPattern.MatchString(value.Digest) || !value.Installed && value.Enabled || len(value.Chunks) < 1 || len(value.Chunks) > 4 {
		return nil, nil, ErrIncompatible
	}
	return &value, file, nil
}

type ExtensionIntent struct {
	Version   string
	Installed bool
	Enabled   bool
}

func (r *Root) ExtensionIntents(ctx context.Context) (map[string]ExtensionIntent, error) {
	keys, err := r.extensionKeys(ctx)
	if err != nil {
		return nil, err
	}
	intents := make(map[string]ExtensionIntent)
	for _, key := range keys {
		value, file, err := readExtensionSelection(ctx, key, r.publishedExtensionFile)
		if err == nil && value != nil {
			intents[key] = ExtensionIntent{file.VersionID, value.Installed, value.Enabled}
		}
	}
	return intents, nil
}

func (r *Root) RescueExtension(ctx context.Context, key, version string, record *PluginInstallation, installed bool) (*PluginInstallation, error) {
	if !extensionKey(key) || record != nil && (record.key != key || record.source != PluginUser) {
		return nil, ErrForbidden
	}
	value, file, err := readExtensionSelection(ctx, key, r.publishedExtensionFile)
	if err != nil {
		return nil, err
	}
	if value == nil {
		if version != "" || record == nil {
			return nil, ErrConflict
		}
	} else {
		if !value.Installed || version != "" && version != file.VersionID || version == "" && (record == nil || record.digest != value.Digest || record.enabled != value.Enabled) {
			return nil, ErrConflict
		}
		value.Installed, value.Enabled = installed, false
		body, err := contract.MarshalJSON(value)
		if err != nil {
			return nil, err
		}
		if _, err := r.writeExtensionFile(ctx, extensionPath(key), body, file); err != nil {
			return nil, err
		}
	}
	var selected *PluginInstallation
	if record != nil {
		selected, err = r.SetPluginState(ctx, record, installed, false)
	}
	if err == nil && !installed {
		r.mu.Lock()
		defer r.mu.Unlock()
		retained, lookupErr := r.installedPackageDirectories(ctx, key)
		if lookupErr != nil {
			return nil, lookupErr
		}
		err = r.cleanPackageFiles(ctx, key, retained)
	}
	return selected, err
}

func (r *Root) readExtension(ctx context.Context, key string, lookup func(context.Context, string) (*FileMetadata, []byte, error)) (*extensionSelection, *contract.PackageEnvelope, *FileMetadata, error) {
	selection, file, err := readExtensionSelection(ctx, key, lookup)
	if err != nil || selection == nil {
		return nil, nil, nil, err
	}
	value := *selection
	body := []byte{}
	seen := map[string]bool{}
	for index, chunk := range value.Chunks {
		if !contract.IsID(chunk.FileID) || seen[chunk.FileID] || !bareHashPattern.MatchString(chunk.Hash) || chunk.Size < 1 || chunk.Size > MaxFileBytes || index < len(value.Chunks)-1 && chunk.Size != MaxFileBytes {
			return nil, nil, nil, ErrIncompatible
		}
		seen[chunk.FileID] = true
		name := fmt.Sprintf("extensions/%s/%s/%d.bin", key, value.Digest, index)
		metadata, part, err := lookup(ctx, name)
		if err != nil || metadata == nil || metadata.FileID != chunk.FileID {
			return nil, nil, nil, errors.Join(ErrNotFound, err)
		}
		if len(part) != chunk.Size || digest(part) != chunk.Hash {
			return nil, nil, nil, ErrIncompatible
		}
		body = append(body, part...)
	}
	if digest(body) != value.Digest {
		return nil, nil, nil, ErrIncompatible
	}
	pkg, err := contract.DecodeExtensionPackage(body)
	if err != nil {
		return &value, nil, file, errors.Join(ErrPackageReinstall, err)
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil {
		return &value, nil, file, errors.Join(ErrPackageReinstall, err)
	}
	if declaration.Key != key {
		return nil, nil, nil, ErrIncompatible
	}
	for _, view := range declaration.Views {
		if view.Kind == "component" {
			return nil, nil, nil, ErrForbidden
		}
	}
	return &value, pkg, file, nil
}

func (r *Root) extensionKeys(ctx context.Context) ([]string, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["state"], "SELECT logical_path FROM managed_files WHERE module_key='platform' AND logical_path LIKE 'extensions/%/selection.json' AND deleted_at IS NULL LIMIT 129")
	if err != nil {
		return nil, err
	}
	if len(rows) > 128 {
		return nil, ErrPackageQuota
	}
	keys := []string{}
	for _, row := range rows {
		name, ok := row.(map[string]any)["logical_path"].(string)
		key := strings.TrimSuffix(strings.TrimPrefix(name, "extensions/"), "/selection.json")
		if !ok || !extensionKey(key) || extensionPath(key) != name {
			continue
		}
		keys = append(keys, key)
	}
	return keys, nil
}

// ReconcileExtensions materializes verified packages and device-local execution bindings.
// Receiving bytes never gives a plugin native grants or trusted-builtin status.
func (r *Root) ReconcileExtensions(ctx context.Context, device string) (bool, map[string]error, error) {
	if contract.IsReadOnly(ctx) {
		return false, nil, ErrForbidden
	}
	keys, err := r.extensionKeys(ctx)
	if err != nil {
		return false, nil, err
	}
	records, err := r.PluginInstallations(ctx, device)
	if err != nil {
		return false, nil, err
	}
	selected := make(map[string]*PluginInstallation, len(records))
	for _, record := range records {
		selected[record.key] = record
	}
	changed := false
	issues := map[string]error{}
	for _, key := range keys {
		previous := selected[key]
		if previous != nil && (previous.source == PluginBundled || len(previous.descriptor) == 0) {
			continue
		}
		value, pkg, file, err := r.readExtension(ctx, key, r.publishedExtensionFile)
		if err == nil && value != nil {
			declaration, decodeErr := contract.DecodePluginDeclaration(pkg.Declaration())
			if decodeErr != nil {
				issues[key] = decodeErr
				continue
			}
			_, issue := r.CheckPluginVersion(ctx, declaration)
			if issue != nil && value.Installed && declaration.CompatibilityIssue() != "app_version_too_low" {
				issues[key] = &ExtensionVersionIssue{declaration, issue}
				continue
			}
			var updated bool
			updated, err = r.adoptExtension(ctx, device, value, pkg, file)
			changed = changed || updated
			if err == nil {
				if pruneErr := r.prunePluginPackages(ctx, key, file); pruneErr != nil {
					err = errors.Join(ErrExtensionCleanup, pruneErr)
				}
				if issue != nil && value.Installed {
					err = &ExtensionVersionIssue{declaration, issue}
				}
			}
		}
		if errors.Is(err, ErrExternal) || errors.Is(err, ErrIncompatible) || errors.Is(err, ErrNotFound) {
			err = errors.Join(ErrPackageReinstall, err)
		}
		if err != nil {
			issues[key] = err
		} else if value != nil {
			delete(issues, key)
		}
	}
	return changed, issues, nil
}
func (r *Root) requireExtensionSelection(ctx context.Context, file *FileMetadata) error {
	state := r.db["state"]
	current, err := r.managedFileRecord(ctx, state, "platform", "f.file_id=? AND f.deleted_at IS NULL AND v.revision=f.revision", file.FileID)
	if err != nil || current.control.ExpectedRevision+1 != file.Revision || current.control.VersionID != file.VersionID {
		return errors.Join(ErrConflict, err)
	}
	return r.requireConflictFile(ctx, state, "platform", file.FileID)
}

func (r *Root) adoptExtension(ctx context.Context, device string, value *extensionSelection, pkg *contract.PackageEnvelope, file *FileMetadata) (bool, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return false, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return false, err
	}
	if err := r.requireExtensionSelection(ctx, file); err != nil {
		return false, err
	}
	records, err := r.pluginInstallations(ctx, device)
	if err != nil {
		return false, err
	}
	var previous *PluginInstallation
	for _, record := range records {
		if record.key == value.Key {
			previous = record
		}
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil {
		return false, err
	}
	if previous != nil {
		if previous.source != PluginUser {
			return false, nil
		}
		if previous.digest == value.Digest && previous.installed == value.Installed && previous.enabled == value.Enabled && bytes.Equal(previous.descriptor, pkg.Declaration()) {
			if value.Installed {
				err := r.publishPackage(ctx, declaration, pkg.Bytes(), nil)
				if errors.Is(err, ErrConflict) {
					return false, ErrPackageReinstall
				}
				return false, err
			}
			return false, nil
		}
		before, err := contract.DecodePluginDeclaration(previous.descriptor)
		if err != nil {
			return false, err
		}
		if !declaration.PreservesPublishedContract(before) {
			return false, ErrExtensionUpgrade
		}
	}
	id, revision := "", int64(0)
	if previous != nil {
		if previous.revision == math.MaxInt64 {
			return false, ErrConflict
		}
		id, revision = previous.id, previous.revision+1
	} else {
		if len(records) >= 128 {
			return false, ErrPackageQuota
		}
		id, err = contract.NewID()
		if err != nil {
			return false, err
		}
	}
	commit := func() error {
		_, err := r.storeInstallation(ctx, device, value.Key, id, revision, pkg.Declaration(), pkg.Digest(), PluginUser, value.Installed, value.Enabled, previous)
		return err
	}
	if value.Installed {
		err = r.publishPackage(ctx, declaration, pkg.Bytes(), commit)
	} else {
		err = commit()
	}
	return err == nil, err
}

func (r *Root) PublishExtensionState(ctx context.Context, record *PluginInstallation, installed, enabled bool) error {
	if record == nil || record.source != PluginUser {
		return ErrForbidden
	}
	if !installed && enabled {
		return ErrForbidden
	}
	if _, err := r.LoadPluginPackage(ctx, record); err != nil {
		return err
	}
	value, file, err := readExtensionSelection(ctx, record.key, r.publishedExtensionFile)
	if err != nil || value == nil || value.Digest != record.digest {
		return errors.Join(ErrConflict, err)
	}
	if installed == value.Installed && enabled == value.Enabled {
		return nil
	}
	if value.Installed != record.installed || value.Enabled != record.enabled {
		return ErrConflict
	}
	value.Installed, value.Enabled = installed, enabled
	body, err := contract.MarshalJSON(value)
	if err != nil {
		return err
	}
	_, err = r.writeExtensionFile(ctx, extensionPath(record.key), body, file)
	return err
}

func (r *Root) PublishExtensionResources(ctx context.Context, pkg *contract.PackageEnvelope) (*extensionSelection, error) {
	if pkg == nil || contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil || !extensionKey(declaration.Key) {
		return nil, errors.Join(ErrForbidden, err)
	}
	for _, view := range declaration.Views {
		if view.Kind == "component" {
			return nil, ErrForbidden
		}
	}
	s := r.extensionFiles()
	value := extensionSelection{Format: 1, Key: declaration.Key, Digest: pkg.Digest(), Installed: false, Enabled: false, Chunks: []extensionChunk{}}
	body := pkg.Bytes()
	for start, index := 0, 0; start < len(body); start, index = start+MaxFileBytes, index+1 {
		chunk := body[start:min(start+MaxFileBytes, len(body))]
		name := fmt.Sprintf("extensions/%s/%s/%d.bin", declaration.Key, pkg.Digest(), index)
		file, err := s.LookupFile(ctx, name)
		if err != nil {
			return nil, err
		}
		if file == nil {
			file, err = r.writeExtensionFile(ctx, name, chunk, nil)
			if err != nil {
				return nil, err
			}
		}
		stored, err := s.Get(ctx, file.FileID)
		if err != nil || !bytes.Equal(stored.Content, chunk) {
			return nil, errors.Join(ErrIncompatible, err)
		}
		value.Chunks = append(value.Chunks, extensionChunk{file.FileID, digest(chunk), len(chunk)})
	}
	return &value, nil
}
