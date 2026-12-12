package storage

import (
	"context"
	"database/sql"
	"errors"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func optionalText(value any) (*string, bool) {
	if value == nil {
		return nil, true
	}
	text, ok := value.(string)
	return &text, ok
}

func controlFromInput(row map[string]any) (fileControl, error) {
	var control fileControl
	for _, field := range []struct {
		key string
		to  *string
	}{
		{"module_key", &control.ModuleKey}, {"file_id", &control.FileID},
		{"version_id", &control.VersionID}, {"object_id", &control.ObjectID},
		{"request_id", &control.RequestID}, {"content_hash", &control.ContentHash},
		{"file_extension", &control.Extension},
	} {
		text, ok := row[field.key].(string)
		if !ok {
			return fileControl{}, ErrIncompatible
		}
		*field.to = text
	}
	if path, present := row["logical_path"]; present {
		var ok bool
		control.RelativePath, ok = path.(string)
		if !ok {
			return fileControl{}, ErrIncompatible
		}
	}
	var ok bool
	control.ExpectedRevision, ok = sqlInteger(row["expected_revision"])
	if !ok {
		return fileControl{}, ErrIncompatible
	}
	control.Size, ok = sqlInteger(row["byte_count"])
	if !ok {
		return fileControl{}, ErrIncompatible
	}
	deleted, ok := sqlInteger(row["content_deleted"])
	if !ok || (deleted != 0 && deleted != 1) {
		return fileControl{}, ErrIncompatible
	}
	control.ContentDeleted = deleted == 1
	if control.MIME, ok = optionalText(row["mime"]); !ok {
		return fileControl{}, ErrIncompatible
	}
	if control.ExpectedState, ok = optionalText(row["expected_state"]); !ok {
		return fileControl{}, ErrIncompatible
	}
	return control, control.validate()
}

func controlFromVersion(file, version, object map[string]any) (fileControl, error) {
	revision, ok := sqlInteger(version["revision"])
	if !ok {
		return fileControl{}, ErrIncompatible
	}
	control, err := controlFromInput(map[string]any{
		"module_key": file["module_key"], "file_id": file["file_id"], "file_extension": file["file_extension"], "logical_path": file["logical_path"],
		"version_id": version["version_id"], "object_id": version["object_id"], "request_id": version["request_id"],
		"expected_revision": revision - 1, "content_hash": object["content_hash"], "byte_count": object["size"],
		"mime": object["mime"], "expected_state": version["expected_state"], "content_deleted": version["content_deleted"],
	})
	if err != nil {
		return fileControl{}, err
	}
	hash, err := control.digest()
	if err != nil || version["request_digest"] != hash ||
		object["relative_path"] != objectRelativePath(control.ModuleKey, control.ObjectID) {
		return fileControl{}, ErrIncompatible
	}
	return control, nil
}

func objectRelativePath(module, id string) string { return module + "/.reeflat/versions/" + id }

func tableRecords(db sqlQueryer, table, idColumn string) (map[string]map[string]any, error) {
	return projectedRecords(db, quoteSQL(table), idColumn)
}

func projectedRecords(db sqlQueryer, source, idColumn string) (map[string]map[string]any, error) {
	rows, err := schemaRows(db, "SELECT * FROM "+source)
	if err != nil {
		return nil, err
	}
	result := make(map[string]map[string]any, len(rows))
	for _, value := range rows {
		row := value.(map[string]any)
		id, ok := row[idColumn].(string)
		if !ok || !contract.IsID(id) || result[id] != nil {
			return nil, ErrIncompatible
		}
		result[id] = row
	}
	return result, nil
}

// Admit the snapshot before its first mutation, while the Root lock is held.
func (r *Root) admitManagedGraph(ctx context.Context, db *sql.Tx) (journalValidation, error) {
	cookie, err := r.journalValidationState(ctx, db)
	if err != nil {
		return journalValidation{}, err
	}
	if r.managedGraphCookie == nil || *r.managedGraphCookie != cookie {
		if err := r.validateManagedGraph(db); err != nil {
			return journalValidation{}, err
		}
		r.managedGraphCookie = &cookie
	}
	return cookie, nil
}

// Only an unchanged SQLite connection may reuse the complete graph admission.
func (r *Root) validateManagedGraph(db sqlQueryer) (resultErr error) {
	if store, ok := db.(*sql.DB); ok && store == r.db["state"] {
		before, err := r.journalValidationState(context.Background(), store)
		if err != nil {
			return err
		}
		if r.managedGraphCookie != nil && *r.managedGraphCookie == before {
			return nil
		}
		defer func() {
			r.managedGraphCookie = nil
			if resultErr != nil {
				return
			}
			after, err := r.journalValidationState(context.Background(), store)
			if err != nil || before != after {
				resultErr = errors.Join(ErrIncompatible, err)
				return
			}
			r.managedGraphCookie = &after
		}()
	}
	files, err := tableRecords(db, "managed_files", "file_id")
	if err != nil {
		return err
	}
	objects, err := tableRecords(db, "file_objects", "object_id")
	if err != nil {
		return err
	}
	versions, err := tableRecords(db, "managed_file_versions", "version_id")
	if err != nil {
		return err
	}
	ownerships, err := tableRecords(db, "entity_ownerships", "entity_id")
	if err != nil {
		return err
	}
	lower := make(map[string]bool, len(ownerships))
	retired := 0
	for id, row := range ownerships {
		if row["purged_at"] != nil {
			stamp, valid := sqlInteger(row["purged_at"])
			kind := row["entity_type_key"]
			if !valid || stamp < 0 || stamp > maxSQLTime || row["data_class"] != "platform" || row["owner_domain_key"] != "platform" ||
				row["container_entity_id"] != nil || kind != "file-object" && kind != "managed-file-version" && kind != "user-preferences" ||
				files[id] != nil || objects[id] != nil || versions[id] != nil {
				return ErrIncompatible
			}
			retired++
		}

		key := strings.ToLower(id)
		if lower[key] {
			return ErrIncompatible
		}
		lower[key] = true
	}

	owned := func(id, kind string) bool {
		row := ownerships[id]
		return row != nil && row["data_class"] == "platform" && row["owner_domain_key"] == "platform" &&
			row["entity_type_key"] == kind && row["container_entity_id"] == nil && row["purged_at"] == nil
	}
	preferences, err := readWorkspacePreferences(context.Background(), db)
	if err != nil {
		return err
	}
	preferenceCount := 0
	if preferences.ID != nil {
		if !owned(*preferences.ID, "user-preferences") {
			return ErrIncompatible
		}
		preferenceCount = 1
	}
	moduleCount, err := r.validateModuleGraph(db, ownerships)
	if err != nil {
		return err
	}
	workspaceCount, err := validateWorkspaceGraph(db, owned)
	if err != nil {
		return err
	}
	if len(ownerships) != len(files)+len(objects)+len(versions)+workspaceCount+preferenceCount+moduleCount+retired {
		return ErrIncompatible
	}
	for id, object := range objects {
		hash, ok := object["content_hash"].(string)
		size, validSize := sqlInteger(object["size"])
		path, validPath := object["relative_path"].(string)
		pathOK := false
		parts := strings.Split(path, "/")
		if len(parts) == 4 && machineKey(parts[0]) && parts[1] == ".reeflat" &&
			parts[2] == "versions" && parts[3] == id {
			pathOK = true
		}
		if !owned(id, "file-object") || !ok || !bareHashPattern.MatchString(hash) ||
			!validSize || size < 0 || size > 256*1024*1024 || !validPath || !pathOK ||
			!validRecordTimes(object) {
			return ErrIncompatible
		}
		if mime, ok := optionalText(object["mime"]); !ok || mime != nil && len(*mime) == 0 {
			return ErrIncompatible
		}
	}
	grouped, requests := make(map[string][]map[string]any), make(map[string]bool)
	for id, version := range versions {
		fileID, _ := version["file_id"].(string)
		objectID, _ := version["object_id"].(string)
		file, object := files[fileID], objects[objectID]
		requestID, _ := version["request_id"].(string)
		if !owned(id, "managed-file-version") || file == nil || object == nil || object["deleted_at"] != nil ||
			requests[requestID] || version["deleted_at"] != nil || version["created_at"] != version["updated_at"] ||
			!validRecordTimes(version) {
			return ErrIncompatible
		}
		if _, err := controlFromVersion(file, version, object); err != nil {
			return err
		}
		requests[requestID] = true
		grouped[fileID] = append(grouped[fileID], version)
	}
	for id, file := range files {
		module, moduleOK := file["module_key"].(string)
		extension, extensionOK := file["file_extension"].(string)
		revision, revisionOK := sqlInteger(file["revision"])
		if !owned(id, "managed-file") || !moduleOK || !machineKey(module) || !extensionOK ||
			extension != "" && !fileExtensionPattern.MatchString(extension) || !revisionOK ||
			revision < 1 || revision > maxSafeInteger || !validRecordTimes(file) {
			return ErrIncompatible
		}
		var current map[string]any
		for _, version := range grouped[id] {
			versionRevision, valid := sqlInteger(version["revision"])
			previous, previousOK := optionalText(version["previous_version_id"])
			if !valid || versionRevision < 1 || versionRevision > revision || !previousOK ||
				(versionRevision == 1) != (previous == nil) ||
				version["created_at"].(int64) < file["created_at"].(int64) ||
				version["created_at"].(int64) > file["updated_at"].(int64) {
				return ErrIncompatible
			}
			if previous != nil {
				if !contract.IsID(*previous) || *previous == version["version_id"] {
					return ErrIncompatible
				}
				if prior := versions[*previous]; prior != nil && (prior["file_id"] != id || prior["revision"] != versionRevision-1 ||
					prior["created_at"].(int64) > version["created_at"].(int64)) {
					return ErrIncompatible
				}
			}
			if versionRevision == revision {
				if current != nil {
					return ErrIncompatible
				}
				current = version
			}
		}
		if current == nil {
			return ErrIncompatible
		}
		var deleted any
		if current["content_deleted"] == int64(1) {
			deleted = current["created_at"]
		}
		if file["updated_at"] != current["created_at"] || file["deleted_at"] != deleted {
			return ErrIncompatible
		}
	}
	return nil
}

func validRecordTimes(row map[string]any) bool {
	created, createdOK := sqlInteger(row["created_at"])
	updated, updatedOK := sqlInteger(row["updated_at"])
	if !createdOK || !updatedOK || created < -maxSQLTime || updated > maxSQLTime || created > updated {
		return false
	}
	if row["deleted_at"] == nil {
		return true
	}
	deleted, ok := sqlInteger(row["deleted_at"])
	return ok && deleted >= created && deleted <= updated
}

func validateProtectedFileInputs(db sqlQueryer) error {
	if err := validateFileInputBudget(db); err != nil {
		return err
	}
	// Budget metadata is admitted before any protected BLOB is materialized.
	rows, err := schemaRows(db, "SELECT * FROM plugin_file_write_intents")
	if err != nil || len(rows) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	total, owners := int64(0), make(map[[2]string]int)
	for _, value := range rows {
		row := value.(map[string]any)
		control, err := controlFromInput(row)
		installation, _ := row["installation_id"].(string)
		body, ok := row["body"].([]byte)
		created, createdOK := sqlInteger(row["created_at"])
		if err != nil || !contract.IsID(installation) || !ok || !createdOK || created < 0 ||
			created > maxSQLTime || int64(len(body)) != control.Size || digest(body) != control.ContentHash {
			return ErrIncompatible
		}
		total += int64(len(body))
		key := [2]string{installation, control.ModuleKey}
		owners[key]++
		if total > 40*1024*1024 || owners[key] > 128 {
			return ErrIncompatible
		}
	}
	if err := validateScopedFileInputs(db); err != nil {
		return err
	}
	if err := validateFileUploads(db); err != nil {
		return err
	}
	if err := validateFileProjections(db); err != nil {
		return err
	}
	if err := validateDialogInputs(db); err != nil {
		return err
	}
	if err := validateDataIntents(db); err != nil {
		return err
	}
	if err := validatePlatformIntents(db); err != nil {
		return err
	}
	if err := validateNotificationJobs(db); err != nil {
		return err
	}
	// shortcut: remaining protected responsibilities stay closed until their writers are ported.
	for _, table := range []string{"scheduled_jobs"} {
		rows, err := schemaRows(db, "SELECT 1 FROM "+quoteSQL(table)+" LIMIT 1")
		if err != nil || len(rows) != 0 {
			return ErrIncompatible
		}
	}
	return nil
}
