package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type mobileHomeVersion struct {
	control  fileControl
	previous *string
	created  int64
	clock    syncv1.TimeStamp
	value    json.RawMessage
}

func (r *Root) validateMobileHomeBaseline(ctx context.Context, tx *sql.Tx) error {
	rows, err := tx.QueryContext(ctx, "SELECT "+managedFileColumns+",f.revision FROM managed_files f LEFT JOIN managed_file_versions v ON v.file_id=f.file_id LEFT JOIN file_objects o ON o.object_id=v.object_id WHERE f.module_key='platform' AND f.logical_path=? COLLATE NOCASE ORDER BY v.revision DESC", mobileHomePath)
	if err != nil {
		return err
	}
	defer rows.Close()
	fileID := ""
	for rows.Next() {
		var revision int64
		record, err := scanManagedFileRecord(rows, &revision)
		if err != nil {
			return err
		}
		control := record.control
		if control.ContentDeleted || control.Size > 8192 || control.RelativePath != mobileHomePath || control.Extension != "json" ||
			fileID != "" && control.FileID != fileID || fileID == "" && control.ExpectedRevision+1 != revision {
			return ErrIncompatible
		}
		fileID = control.FileID
		source, err := r.fileObjectBytes(&control)
		if err != nil {
			return err
		}
		if _, err := decodeMobileHomeDocument(source); err != nil {
			return err
		}
	}
	return rows.Err()
}

func (r *Root) syncProjectionRow(change syncv1.Change) (map[string]any, error) {
	adapter := r.sharedRows[change.Wire()]
	row := map[string]any{}
	for _, column := range adapter.columns {
		field, exists := change.Fields[column.field]
		if !exists && change.Wire() == "platform:managed-file" && change.BaseRevision != nil {
			continue
		}
		decoder := json.NewDecoder(bytes.NewReader(field.Value))
		decoder.UseNumber()
		var value any
		if decoder.Decode(&value) != nil {
			return nil, ErrTypedRow
		}
		decoded, err := column.decode(value)
		if err != nil {
			return nil, err
		}
		row[column.name] = decoded
	}
	if len(row) != len(change.Fields) || row["deleted_at"] != nil || row[adapter.primaryKey] != change.ID && (change.Wire() != "platform:managed-file" || row[adapter.primaryKey] != nil) {
		return nil, ErrTypedRow
	}
	return row, nil
}

func (r *Root) mobileHomeCandidate(unit syncv1.Unit, fileID string) (mobileHomeVersion, error) {
	var candidate mobileHomeVersion
	var file, version, object map[string]any
	var ref syncv1.BlobRef
	owners := map[string]string{}
	for _, change := range unit.Changes {
		if change.Domain != "platform" || change.Op != "upsert" || change.Type != "managed-file" && change.BaseRevision != nil ||
			change.Type != "file-object" && len(change.Blobs) != 0 {
			return candidate, ErrForbidden
		}
		row, err := r.syncProjectionRow(change)
		if err != nil {
			return candidate, err
		}
		switch change.Type {
		case "managed-file":
			if file != nil || change.ID != fileID || row["logical_path"] != mobileHomePath ||
				row["module_key"] != nil && row["module_key"] != "platform" || row["file_extension"] != nil && row["file_extension"] != "json" {
				return candidate, ErrForbidden
			}
			file = row
			file["file_id"], file["module_key"], file["file_extension"] = fileID, "platform", "json"
		case "managed-file-version":
			if version != nil || row["file_id"] != fileID || row["request_id"] != unit.Transaction.RequestID || row["created_at"] != row["updated_at"] {
				return candidate, ErrForbidden
			}
			version = row
			candidate.created, _ = sqlInteger(row["created_at"])
			candidate.previous, _ = optionalText(row["previous_version_id"])
			candidate.clock = change.Fields["revision"].Clock
		case "file-object":
			if object != nil || len(change.Blobs) != 1 {
				return candidate, ErrForbidden
			}
			object, ref = row, change.Blobs[0]
		case "entity-ownership":
			if row["owner_domain_key"] != "platform" || row["data_class"] != "platform" || row["container_entity_id"] != nil || row["purged_at"] != nil {
				return candidate, ErrForbidden
			}
			owners[change.ID], _ = row["entity_type_key"].(string)
		default:
			return candidate, ErrForbidden
		}
	}
	control, err := controlFromVersion(file, version, object)
	if err != nil || file["revision"] != version["revision"] || object["object_id"] != control.ObjectID ||
		control.ContentDeleted || control.MIME != nil || control.ExpectedState != nil || control.Size > 8192 ||
		(control.ExpectedRevision == 0) != (candidate.previous == nil) || candidate.previous != nil && !contract.IsID(*candidate.previous) ||
		ref.SHA256 != control.ContentHash || int64(ref.Bytes) != control.Size || owners[control.ObjectID] != "file-object" ||
		owners[control.VersionID] != "managed-file-version" || candidate.previous != nil && len(owners) != 2 ||
		candidate.previous == nil && (len(owners) != 3 || owners[fileID] != "managed-file") {
		return candidate, ErrIncompatible
	}
	source, err := r.fileObjectBytes(&control)
	if err != nil {
		return candidate, err
	}
	candidate.control = control
	candidate.value, err = decodeMobileHomeDocument(source)
	if err != nil {
		return candidate, err
	}
	parents := mobileHomeDependencies(unit, fileID)
	previous := ""
	if candidate.previous != nil {
		previous = *candidate.previous
	}
	expectedState := r.sharedSettingState(mobileHomePath, previous)
	if len(parents) > 1 {
		expectedState = mobileHomeFingerprint(parents)
	}
	var document sharedSettingDocument
	if json.Unmarshal(source, &document) != nil || document.PriorState != expectedState {
		return candidate, ErrConflict
	}
	return candidate, nil
}

func (r *Root) projectMobileHome(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, fileID string) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {
	original := syncv1.CommittedUnit{Kind: unit.Kind, Rule: unit.Rule, Original: &unit}
	result := syncv1.Result{State: "accepted", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
	t := unit.Transaction
	incoming, err := r.mobileHomeCandidate(unit, fileID)
	if err != nil {
		return original, result, nil, false, err
	}
	if int64(incoming.clock.Millis) > time.Now().UnixMilli()+5000 {
		return original, result, nil, false, ErrForbidden
	}
	current, err := r.managedFileRecord(ctx, tx, "platform", "f.logical_path=? AND v.revision=f.revision", mobileHomePath)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return original, result, nil, false, err
	}
	if (current == nil) != (incoming.previous == nil) || current != nil && current.control.FileID != fileID {
		return original, result, nil, false, ErrConflict
	}
	if current == nil {
		binding, err := r.readSyncBinding(ctx)
		if err != nil || binding != nil && binding.Role != "client" {
			return original, result, nil, false, errors.Join(ErrForbidden, err)
		}
		if binding == nil {
			peer, err := readPeerBinding(ctx, tx, r.spaceID)
			if err != nil || peer == nil || !bytes.Equal(t.PublicKey, peer.Trust.Administrator) {
				return original, result, nil, false, errors.Join(ErrForbidden, err)
			}
		}
	}
	previous, err := mobileHomeHeads(ctx, tx, t.Epoch, fileID)
	if err != nil {
		return original, result, nil, false, err
	}
	parents := mobileHomeDependencies(unit, fileID)
	if len(parents) == 1 {
		parent, err := r.mobileHomeTransaction(ctx, tx, t.SpaceID, t.Epoch, fileID, parents[0])
		if err != nil || incoming.previous == nil || !slices.ContainsFunc(parent.Changes, func(change syncv1.Change) bool {
			return change.Wire() == "platform:managed-file-version" && change.ID == *incoming.previous
		}) {
			return original, result, nil, false, errors.Join(ErrConflict, err)
		}
	}
	if len(parents) == 0 && incoming.previous != nil {
		if _, err := r.managedFileRecord(ctx, tx, "platform", "f.file_id=? AND v.version_id=?", fileID, *incoming.previous); err != nil {
			return original, result, nil, false, err
		}
	}
	heads := []string{t.ID}
	conflict := false
	for _, id := range previous {
		if slices.Contains(parents, id) {
			continue
		}
		sibling, err := r.mobileHomeTransaction(ctx, tx, t.SpaceID, t.Epoch, fileID, id)
		if err != nil {
			return original, result, nil, false, err
		}
		candidate, err := r.mobileHomeCandidate(sibling, fileID)
		if err != nil {
			return original, result, nil, false, err
		}
		heads = append(heads, id)
		conflict = conflict || !bytes.Equal(incoming.value, candidate.value)
	}
	slices.Sort(heads)
	if err := saveMobileHomeHeads(ctx, tx, transactionRecord{Unit: unit}, fileID, heads, conflict); err != nil {
		return original, result, nil, false, err
	}
	domains := map[string]bool{"platform": true}
	if len(heads) > 1 {
		if conflict {
			result.State, result.ConflictIDs = "conflict", heads
			return original, result, domains, false, nil
		}
		result.State = "merged"
		local, err := r.sharedSettingValue(current.control)
		if err != nil || bytes.Equal(local.Value, incoming.value) {
			return original, result, domains, false, err
		}
	}
	control := incoming.control
	if current != nil {
		control.ExpectedRevision = current.control.ExpectedRevision + 1
		incoming.created = max(incoming.created, current.created)
	}
	files := r.sharedSettingFiles()
	inputs, err := files.journalFileInputs(ctx, tx, control, current)
	if err != nil {
		return original, result, nil, false, err
	}
	if err := files.insertFileMutation(ctx, tx, control, current, incoming.created); err != nil {
		return original, result, nil, false, err
	}
	_, projected, err := r.buildWriterSyncUnit(ctx, tx, "platform", t.WriterID, incoming.clock, inputs)
	if err != nil {
		return original, result, nil, false, err
	}
	projected.Original = &unit
	return projected, result, domains, true, nil
}
