package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type ProjectionContract struct {
	BeginReplay     func(context.Context) (context.Context, func())
	EditField       func(syncv1.Unit, syncv1.Change) string
	BlockDependents func(syncv1.Unit) bool
	PairFile        func(syncv1.Unit) string
	PairKeys        func(syncv1.Unit) []string
	CheckPair       func(context.Context, *ProjectionOperation, []string) (bool, error)
	Local           func(context.Context, *ProjectionOperation) error
	Available       func(string) bool
	Describe        func(context.Context, *ProjectionOperation) error
}

type projectionRows map[[2]string]contract.Mutation

func (rows projectionRows) read(ctx context.Context, r *Root, tx *sql.Tx, wire, id string) (*contract.Mutation, error) {
	if mutation, ok := rows[[2]string{wire, id}]; ok {
		return &mutation, nil
	}
	return r.captureJournalRow(ctx, tx, wire, id)
}

type ProjectionOperation struct {
	written projectionRows
	Owner   string
	Unit    syncv1.Unit
	root    *Root
	tx      *sql.Tx
	keys    map[string]bool
}

func (r *Root) SetProjectionContract(contract *ProjectionContract) { r.projection.Store(contract) }

func (r *Root) projectionAvailable(owner string) bool {
	if owner == "platform" {
		return true
	}
	contract := r.projection.Load()
	return contract != nil && contract.Available(owner)
}

func projectionDependencyKey(owner, name string, parts []string) string {
	encoded, _ := json.Marshal(parts)
	return "op/" + owner + "/" + name + "/" + digest(encoded)
}

func (op *ProjectionOperation) Depend(write bool, name string, parts ...string) {
	key := projectionDependencyKey(op.Owner, name, parts)
	op.keys[key] = op.keys[key] || write
}

func (op *ProjectionOperation) Record(ctx context.Context, kind, id string) (map[string]any, error) {
	if coldFuture(ctx, id) {
		return nil, ErrConflict
	}
	record, err := op.written.read(ctx, op.root, op.tx, op.Owner+":"+kind, id)
	if err != nil || record == nil {
		return nil, errors.Join(ErrNotFound, err)
	}
	return record.Payload(), nil
}

type ProjectionFile struct {
	ID, Path, Extension, MIME string
	Body                      []byte
	Deleted                   bool
}

func (op *ProjectionOperation) Path(ctx context.Context, id string) (string, error) {
	if coldFuture(ctx, id) {
		return "", ErrConflict
	}
	if records := recordsIn(ctx, op.tx); records != nil {
		if head := records.heads[id]; head != nil && head.control.ModuleKey == op.Owner {
			return head.control.RelativePath, nil
		}
	}
	var path string
	err := op.tx.QueryRowContext(ctx, "SELECT coalesce(logical_path,'') FROM managed_files WHERE module_key=? AND file_id=?", op.Owner, id).Scan(&path)
	return path, err
}

func (op *ProjectionOperation) File(ctx context.Context, id string, previous bool) (ProjectionFile, error) {
	if coldFuture(ctx, id) {
		return ProjectionFile{}, ErrConflict
	}
	record, err := op.root.managedFileRecord(ctx, op.tx, op.Owner, "f.file_id=? AND v.revision=f.revision", id)
	if err != nil {
		return ProjectionFile{}, err
	}
	if previous {
		if record.previous == nil {
			return ProjectionFile{}, nil
		}
		record, err = op.root.managedFileRecord(ctx, op.tx, op.Owner, "v.version_id=?", *record.previous)
		if err != nil {
			return ProjectionFile{}, err
		}
	}
	control := record.control
	file := ProjectionFile{ID: id, Path: control.RelativePath, Extension: control.Extension, Deleted: control.ContentDeleted}
	if control.MIME != nil {
		file.MIME = *control.MIME
	}
	if !file.Deleted {
		file.Body, err = op.root.fileObjectBytes(&control)
	}
	return file, err
}

func (op *ProjectionOperation) Files(ctx context.Context) (*ProjectionFiles, error) {
	if coldFuture(ctx, "") {
		return nil, ErrConflict
	}
	return op.root.projectionFiles(ctx, op.tx, op.Owner)
}

func (r *Root) projectionKeys(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, keys map[string]bool) error {
	return r.describeProjection(ctx, tx, unit, keys, nil)
}

func (r *Root) describeProjection(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, keys map[string]bool, written projectionRows) error {
	owner := transactionOwner(unit)
	for _, change := range unit.Changes {
		if change.Domain != "platform" && change.Domain != owner {
			return ErrForbidden
		}
		switch change.Wire() {
		case "platform:managed-file":
			if records := recordsIn(ctx, tx); records != nil {
				if head := records.heads[change.ID]; head != nil && head.control.ModuleKey == owner {
					continue
				}
			}
			var key string
			if err := tx.QueryRowContext(ctx, "SELECT module_key FROM managed_files WHERE file_id=?", change.ID).Scan(&key); err != nil || owner != key {
				return errors.Join(ErrForbidden, err)
			}
		case "platform:file-object":
			if records := recordsIn(ctx, tx); records != nil && records.owners[change.ID] == owner && owner != "" {
				continue
			}
			var path string
			if err := tx.QueryRowContext(ctx, "SELECT relative_path FROM file_objects WHERE object_id=?", change.ID).Scan(&path); err != nil || !strings.HasPrefix(path, owner+"/") {
				return ErrForbidden
			}
		}
	}
	if owner == "platform" {
		return nil
	}
	contract := r.projection.Load()
	if contract == nil || !contract.Available(owner) {
		if signedRecordUnit(unit) {
			for _, dep := range unit.Transaction.Dependencies {
				if strings.HasPrefix(dep.Key, "op/"+owner+"/") {
					if _, exists := keys[dep.Key]; !exists {
						keys[dep.Key] = dep.Write
					}
				}
			}
			return nil
		}
		return ErrForbidden
	}
	return contract.Describe(ctx, &ProjectionOperation{Owner: owner, Unit: unit, root: r, tx: tx, keys: keys, written: written})
}

func (op *ProjectionOperation) Setting(ctx context.Context, key string) (string, error) {
	var value string
	err := op.tx.QueryRowContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key=? AND setting_key=?", op.Owner, key).Scan(&value)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return value, err
}

func (op *ProjectionOperation) FileAt(ctx context.Context, path string) (ProjectionFile, error) {
	if coldFuture(ctx, "") {
		return ProjectionFile{}, ErrConflict
	}
	var id string
	if err := op.tx.QueryRowContext(ctx, "SELECT file_id FROM managed_files WHERE module_key=? AND logical_path=? AND deleted_at IS NULL", op.Owner, path).Scan(&id); err != nil {
		return ProjectionFile{}, ErrNotFound
	}
	return op.File(ctx, id, false)
}

func (r *Root) validateProjection(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, written projectionRows) error {
	keys := entityDependencies(unit)
	if err := r.describeProjection(ctx, tx, unit, keys, written); err != nil {
		return err
	}
	if unit.Transaction == nil || len(keys) != len(unit.Transaction.Dependencies) {
		return ErrForbidden
	}
	for _, dep := range unit.Transaction.Dependencies {
		if write, ok := keys[dep.Key]; !ok || write != dep.Write {
			return ErrForbidden
		}
	}
	return nil
}

func (r *Root) SetExtensionRescue(active bool) {
	r.extensionRescue.Store(active)
}

func (r *Root) extensionLookup(state stateReader) func(context.Context, string) (*FileMetadata, []byte, error) {
	return func(ctx context.Context, name string) (*FileMetadata, []byte, error) {
		return r.extensionObject(ctx, state, name, false)
	}
}

func (r *Root) checkExtensionProjection(ctx context.Context, state stateReader, key string, paused map[string]bool) error {
	if _, checked := paused[key]; checked || !extensionKey(key) {
		return nil
	}
	paused[key] = false
	lookup := r.extensionLookup(state)
	value, _, err := readExtensionSelection(ctx, key, lookup)
	if err != nil {
		if errors.Is(err, ErrIncompatible) {
			paused[key] = true
			return nil
		}
		return err
	}
	records, err := r.pluginInstallations(ctx, r.localDeviceID)
	if err != nil {
		return err
	}
	for _, record := range records {
		if record.key != key {
			continue
		}
		if record.source == PluginBundled {
			return nil
		}
		if value == nil || record.digest == value.Digest {
			declaration, err := contract.DecodePluginDeclaration(record.descriptor)
			paused[key] = r.extensionRescue.Load() || err != nil || declaration.CompatibilityIssue() != "" || value != nil && !value.Installed
			return nil
		}
		r.invalidatePlugin(r.localDeviceID, key)
	}
	if value == nil {
		return nil
	}
	if !value.Installed || r.extensionRescue.Load() {
		paused[key] = true
		return nil
	}
	_, pkg, _, err := r.readExtension(ctx, key, lookup)
	if err != nil {
		paused[key] = true
		return ctx.Err()
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	paused[key] = err != nil || declaration.CompatibilityIssue() != ""
	return nil
}

func (r *Root) deferExtensionFile(ctx context.Context, owner, id string) error {
	_, err := r.db["core"].ExecContext(ctx, "INSERT OR IGNORE INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,'true',unixepoch())", "deferred-projection:"+owner, id)
	return err
}

func (s *Session) resumeExtensionFiles(ctx context.Context) error {
	r := s.root
	scope := "deferred-projection:" + s.owner
	rows, err := queryRows(ctx, r.db["core"], "SELECT setting_key FROM app_settings WHERE scope=?", scope)
	if err != nil {
		return err
	}
	if len(rows) == 0 {
		return nil
	}
	value, _, err := readExtensionSelection(ctx, s.owner, r.extensionLookup(r.db["state"]))
	if err != nil || value == nil || !value.Installed || value.Digest != s.selection.digest {
		return errors.Join(ErrConflict, err)
	}
	for _, row := range rows {
		id := row.(map[string]any)["setting_key"].(string)
		if !contract.IsID(id) {
			return ErrIncompatible
		}
		if err := r.requireConflictFile(ctx, r.db["state"], s.owner, id); err != nil {
			return err
		}
		record, err := r.managedFileRecord(ctx, r.db["state"], s.owner, "f.file_id=? AND v.revision=f.revision", id)
		if errors.Is(err, ErrNotFound) {
			continue
		}
		if err != nil {
			return err
		}
		content, err := r.fileObjectBytes(&record.control)
		if err != nil {
			return err
		}
		if err := s.materialize(ctx, record.control, nil, content, record.control.RelativePath); err != nil {
			return err
		}
	}
	_, err = r.db["core"].ExecContext(ctx, "DELETE FROM app_settings WHERE scope=?", scope)
	return err
}
