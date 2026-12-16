package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"github.com/google/uuid"
)

func assignProjectionIDs(control *fileControl, basis string, millis syncv1.Sequence) {
	for index, id := range []*string{&control.ObjectID, &control.VersionID, &control.RequestID} {
		hash := sha256.Sum256([]byte("reeflat/markdown/projection/" + basis + control.ContentHash + string(rune(index))))
		binary.BigEndian.PutUint64(hash[:8], uint64(millis)<<16|uint64(hash[6]&15|0x70)<<8|uint64(hash[7]))
		hash[8] = hash[8]&0x3f | 0x80
		*id = uuid.UUID(hash[:16]).String()
	}
}

func (r *Root) editableRow(unit syncv1.Unit) (syncv1.Change, string) {
	var row syncv1.Change
	for _, change := range unit.Changes {
		if change.Op != "upsert" {
			return row, ""
		}
		if change.BaseRevision == nil {
			continue
		}
		if row.ID != "" {
			return row, ""
		}
		row = change
	}
	if row.ID == "" || unit.Transaction == nil || len(unit.Transaction.Dependencies) != len(unit.Changes) {
		return row, ""
	}
	contract := r.projection.Load()
	if contract == nil || contract.EditField == nil {
		return row, ""
	}
	return row, contract.EditField(unit, row)
}

func (r *Root) concurrentEdits(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, key string, heads []string) (bool, error) {
	row, kind := r.editableRow(unit)
	if kind == "" || key != row.Wire()+"/"+row.ID || len(heads) == 0 || len(heads) >= 32 {
		return false, nil
	}
	for _, id := range heads {
		var other transactionRecord
		found, err := graphValue(ctx, tx, "v2tx:"+id, &other)
		if err != nil {
			return false, err
		}
		if !found || other.State != "applied" || other.Unit.Transaction == nil || other.Unit.Transaction.Epoch != unit.Transaction.Epoch {
			return false, nil
		}
		previous, field := r.editableRow(other.Unit)
		if other.Unit.Rule != unit.Rule || previous.EntityKey != row.EntityKey || field == "" {
			return false, nil
		}
		if len(unit.Changes) == 1 && len(other.Unit.Changes) == 1 {
			if field == kind && !slices.Contains(editParents(unit, key), id) {
				return false, nil
			}
			continue
		}
		if kind != "markdown" && (field == kind || *previous.BaseRevision != *row.BaseRevision || !slices.Equal(editParents(unit, key), editParents(other.Unit, key))) {
			return false, nil
		}
	}
	return true, nil
}

func editParents(unit syncv1.Unit, key string) []string {
	for _, dep := range unit.Transaction.Dependencies {
		if dep.Key == key {
			return mobileHomeParents(dep)
		}
	}
	return nil
}

func (r *Root) projectEdit(ctx context.Context, tx *sql.Tx, peer syncv1.Peer, unit syncv1.Unit) (syncv1.CommittedUnit, syncv1.Result, map[string]bool, bool, error) {
	row, kind := r.editableRow(unit)
	key := headName(peer.Epoch, row.Wire()+"/"+row.ID)
	var head dependencyHead
	var projected syncv1.CommittedUnit
	var result syncv1.Result
	var domains map[string]bool
	if _, err := graphValue(ctx, tx, key, &head); err != nil {
		return projected, result, nil, false, err
	}
	heads := append([]string{head.Writer, unit.Transaction.ID}, head.Readers...)
	slices.Sort(heads)
	var err error
	parents := editParents(unit, row.Wire()+"/"+row.ID)
	heads = slices.DeleteFunc(heads, func(id string) bool { return slices.Contains(parents, id) })
	if kind == "markdown" {
		projected, result, err = r.projectMarkdownBranches(ctx, tx, unit, row, heads)
		domains = map[string]bool{"platform": true}
	} else {
		adjusted := unit
		adjusted.Changes = slices.Clone(unit.Changes)
		for i, change := range adjusted.Changes {
			if change.EntityKey == row.EntityKey {
				current, readErr := readSyncEntity(ctx, tx, row.EntityKey)
				if readErr != nil || current == nil || current.Deleted || current.Revision < *change.BaseRevision {
					return projected, result, nil, false, errors.Join(ErrConflict, readErr)
				}
				if len(unit.Changes) == 1 {
					field := change.Fields[kind]
					if field.Base == nil || *field.Base != current.Fields[kind].Clock {
						return projected, result, nil, false, ErrConflict
					}
				}
				next := current.Revision
				adjusted.Changes[i].BaseRevision = &next
			}
		}
		projected, result, domains, _, err = r.mergeSyncUnit(ctx, tx, peer, adjusted, nil)
		if err == nil && result.State != "rejected" && result.State != "conflict" {
			result.State = "merged"
		}
	}
	if kind != "markdown" && result.State == "conflict" {
		return projected, result, nil, false, ErrConflict
	}
	if err == nil && result.State != "rejected" {
		if kind == "markdown" {
			keys := entityDependencies(unit)
			err = r.projectionKeys(ctx, tx, syncv1.Unit{Rule: unit.Rule, Changes: []syncv1.Change{row}}, keys)
			if err == nil && len(keys) != len(unit.Transaction.Dependencies) {
				err = ErrForbidden
			}
		} else {
			err = r.validateProjection(ctx, tx, unit, nil)
		}
	}
	if err == nil && result.State == "merged" {
		err = r.markTransaction(ctx, tx, unit.Transaction.ID, "applied")
	}
	if err == nil && result.State == "conflict" {
		err = r.markTransaction(ctx, tx, unit.Transaction.ID, "conflict")
	}
	if err == nil && (result.State == "merged" || result.State == "conflict") {
		err = saveGraphValue(ctx, tx, key, dependencyHead{Writer: heads[0], Readers: heads[1:]})
	}
	projected.Original = &unit
	return projected, result, domains, kind == "markdown" && len(projected.Changes) > 0, err
}

func (r *Root) signedMarkdownVersion(unit syncv1.Unit, row syncv1.Change, head fileControl) (syncv1.TextRef, []byte, error) {
	var ref syncv1.TextRef
	if syncv1.Decode(row.Fields["body"].Value, &ref) != nil || ref.BaseSHA256 == nil || !syncv1.ValidDigest(*ref.BaseSHA256) || ref.Bytes > syncv1.MaxMarkdownBytes || row.Blobs[0] != (syncv1.BlobRef{SHA256: ref.SHA256, Bytes: ref.Bytes}) {
		return ref, nil, ErrTypedRow
	}
	var object, version map[string]any
	owners := map[string]string{}
	for _, change := range unit.Changes {
		if change.EntityKey == row.EntityKey {
			continue
		}
		if change.Domain != "platform" || change.BaseRevision != nil {
			return ref, nil, ErrForbidden
		}
		fields, err := r.syncProjectionRow(change)
		if err != nil {
			return ref, nil, err
		}
		switch change.Type {
		case "managed-file-version":
			if fields["file_id"] != row.ID || fields["request_id"] != unit.Transaction.RequestID {
				return ref, nil, ErrForbidden
			}
			version = fields
		case "file-object":
			if !slices.Equal(row.Blobs, change.Blobs) {
				return ref, nil, ErrTypedRow
			}
			object = fields
		case "entity-ownership":
			if fields["owner_domain_key"] != "platform" || fields["data_class"] != "platform" || fields["container_entity_id"] != nil || fields["purged_at"] != nil {
				return ref, nil, ErrForbidden
			}
			owners[change.ID], _ = fields["entity_type_key"].(string)
		default:
			return ref, nil, ErrForbidden
		}
	}
	control, err := controlFromVersion(map[string]any{"module_key": unit.Rule, "file_id": row.ID, "file_extension": "md", "logical_path": head.RelativePath}, version, object)
	var revision int64
	if err != nil || json.Unmarshal(row.Fields["revision"].Value, &revision) != nil || control.ExpectedRevision+1 != revision || control.ContentDeleted || control.ContentHash != ref.SHA256 || control.Size != int64(ref.Bytes) || owners[control.VersionID] != "managed-file-version" || owners[control.ObjectID] != "file-object" || object["object_id"] != control.ObjectID {
		return ref, nil, ErrTypedRow
	}
	source, err := r.fileObjectBytes(&control)
	return ref, source, err
}

func (r *Root) projectMarkdownBranches(ctx context.Context, tx *sql.Tx, unit syncv1.Unit, row syncv1.Change, heads []string) (syncv1.CommittedUnit, syncv1.Result, error) {
	result := syncv1.Result{State: "merged", Entities: []syncv1.EntityVersion{}, ConflictIDs: []string{}}
	projected := syncv1.CommittedUnit{Kind: unit.Kind, Rule: unit.Rule}
	current, err := readSyncEntity(ctx, tx, row.EntityKey)
	if err != nil || current == nil || current.Deleted || len(current.Conflicts) != 0 {
		return projected, result, errors.Join(ErrConflict, err)
	}
	head, err := r.managedFileRecord(ctx, tx, unit.Rule, "f.file_id=? AND v.revision=f.revision", row.ID)
	if err != nil || head.control.Extension != "md" || head.control.ContentDeleted {
		return projected, result, errors.Join(ErrForbidden, err)
	}
	incoming, _, err := r.signedMarkdownVersion(unit, row, head.control)
	if err != nil {
		return projected, result, err
	}
	ancestor, err := r.managedFileRecord(ctx, tx, unit.Rule, "f.file_id=? AND o.content_hash=? AND v.content_deleted=0 ORDER BY v.revision DESC LIMIT 1", row.ID, *incoming.BaseSHA256)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return projected, result, err
	}
	var base []byte
	if ancestor != nil && ancestor.control.Size <= syncv1.MaxMarkdownBytes {
		base, err = r.fileObjectBytes(&ancestor.control)
		if err != nil {
			return projected, result, err
		}
	}
	var bodies [][]byte
	var newest syncv1.Stamp
	var branches []syncv1.Conflict
	parallel := ancestor != nil && ancestor.control.Size <= syncv1.MaxMarkdownBytes
	for _, id := range heads {
		var signed transactionRecord
		found, err := graphValue(ctx, tx, "v2tx:"+id, &signed)
		if err != nil || !found {
			return projected, result, errors.Join(ErrIncompatible, err)
		}
		other, kind := r.editableRow(signed.Unit)
		if kind != "markdown" || other.ID != row.ID {
			return projected, result, ErrForbidden
		}
		ref, body, err := r.signedMarkdownVersion(signed.Unit, other, head.control)
		if err != nil {
			return projected, result, err
		}
		parallel = parallel && *incoming.BaseSHA256 == *ref.BaseSHA256 && slices.Equal(mobileHomeDependencies(unit, row.ID), mobileHomeDependencies(signed.Unit, row.ID))
		stamp := syncv1.Stamp{TimeStamp: other.Fields["body"].Clock, Writer: signed.Unit.Transaction.WriterID}
		if int64(stamp.Millis) > time.Now().UnixMilli()+5000 {
			return projected, result, ErrForbidden
		}
		if stamp.After(newest) {
			newest = stamp
		}
		bodies = append(bodies, body)
		branches = append(branches, syncv1.Conflict{ID: signed.Unit.Transaction.RequestID, Kind: "markdown", BaseRevision: other.BaseRevision, Theirs: maps.Clone(other.Fields), Blobs: other.Blobs})
	}
	var merged []byte
	err = syncv1.ErrTextConflict
	if parallel {
		merged, err = syncv1.MergeMarkdownBranches(ctx, base, bodies)
	}
	if err != nil {
		if !errors.Is(err, syncv1.ErrTextConflict) && !errors.Is(err, syncv1.ErrMarkdownLimit) {
			return projected, result, err
		}
		result.State, result.ConflictIDs = "conflict", heads
		binding, err := r.readSyncBinding(ctx)
		if err != nil {
			return projected, result, err
		}
		if binding == nil && parallel {
			merged = base
		}
	}
	if result.State == "merged" || merged != nil {
		control := head.control
		control.ExpectedRevision++
		control.ExpectedState = nil
		control.ContentHash, control.Size = digest(merged), int64(len(merged))
		assignProjectionIDs(&control, strings.Join(heads, ""), newest.Millis)
		if err = control.validate(); err != nil {
			return projected, result, err
		}
		if err = r.publishBatchObject(ctx, unit.Rule, control.ObjectID, merged); err != nil {
			return projected, result, err
		}
		files := &Session{root: r, owner: unit.Rule, installation: r.localDeviceID}
		var inputs []journalRow
		if err = files.writeFileMutationAt(ctx, tx, control, head, &inputs, int64(newest.Millis)/1000); err != nil {
			return projected, result, err
		}
		_, projected, err = r.buildWriterSyncUnit(ctx, tx, unit.Rule, newest.Writer, newest.TimeStamp, inputs)
		if err != nil {
			return projected, result, err
		}
		if result.State == "merged" {
			for _, change := range projected.Changes {
				if change.EntityKey != row.EntityKey {
					continue
				}
				updated := change.Fields["updatedAt"]
				if newest.After(updated.Clock) {
					updated.Clock = newest
					change.Fields["updatedAt"] = updated
					err = writeSyncEntity(ctx, tx, change.Entity)
				}
				return projected, result, err
			}
			return projected, result, ErrIncompatible
		}
		current, err = readSyncEntity(ctx, tx, row.EntityKey)
		if err != nil || current == nil {
			return projected, result, errors.Join(ErrIncompatible, err)
		}
	}
	current.Conflicts = branches
	if err := writeSyncEntity(ctx, tx, *current); err != nil {
		return projected, result, err
	}
	if len(projected.Changes) == 0 {
		projected.Changes = []syncv1.CommittedChange{{Entity: *current, Op: "upsert"}}
	} else {
		for i, change := range projected.Changes {
			if change.EntityKey == row.EntityKey {
				projected.Changes[i].Entity = *current
			}
		}
	}
	return projected, result, nil
}
