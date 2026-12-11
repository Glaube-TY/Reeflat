package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type peerFile struct {
	control  fileControl
	previous string
	entity   syncv1.Entity
	stamp    int64
}

func peerManagedContent(rows map[syncv1.EntityKey]syncv1.Entity, file syncv1.Entity) (syncv1.BlobRef, *string, error) {
	revision, err := peerJSONField[int64](file, "revision")
	if err != nil {
		return syncv1.BlobRef{}, nil, err
	}
	var selected syncv1.Entity
	for key, row := range rows {
		if key.Wire() != "platform:managed-file-version" || row.Deleted {
			continue
		}
		id, _ := peerJSONField[string](row, "fileId")
		version, _ := peerJSONField[int64](row, "revision")
		if id != file.ID || version != revision {
			continue
		}
		if selected.ID != "" {
			return syncv1.BlobRef{}, nil, syncpeer.ErrConstraint
		}
		selected = row
	}
	if selected.ID == "" {
		return syncv1.BlobRef{}, nil, syncpeer.ErrWaiting
	}
	id, err := peerJSONField[string](selected, "objectId")
	if err != nil {
		return syncv1.BlobRef{}, nil, err
	}
	object := rows[syncv1.EntityKey{Domain: "platform", Type: "file-object", ID: id}]
	if len(object.Blobs) != 1 {
		return syncv1.BlobRef{}, nil, syncpeer.ErrWaiting
	}
	mime, err := peerJSONField[*string](object, "mime")
	return object.Blobs[0], mime, err
}

func (peer *PeerSync) prepareFile(ctx context.Context, entity syncv1.Entity, projection syncpeer.Projection) (*peerFile, error) {
	owner, err := peerJSONField[string](entity, "moduleKey")
	if err != nil || !contract.PluginKey(owner) {
		return nil, syncpeer.ErrInvalid
	}
	r := peer.root
	current, err := r.managedFileRecord(ctx, r.db["state"], owner, "f.file_id=? AND v.revision=f.revision", entity.ID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return nil, err
	}
	var control fileControl
	var previous string
	var source []byte
	if current != nil {
		control = current.control
		control.ExpectedRevision++
		control.ExpectedState = nil
		previous = control.VersionID
	}
	if entity.Deleted {
		if current == nil || control.ContentDeleted {
			return nil, nil
		}
		control.ContentDeleted = true
	} else {
		path, first := peerJSONField[string](entity, "path")
		extension, second := peerJSONField[string](entity, "fileExtension")
		if first != nil || second != nil {
			return nil, syncpeer.ErrInvalid
		}
		if current != nil && (control.RelativePath != path || control.Extension != extension) {
			return nil, ErrForbidden
		}
		control.ModuleKey, control.FileID, control.RelativePath, control.Extension = owner, entity.ID, path, extension
		var reference syncv1.BlobRef
		if note, exists := projection.Notes[entity.ID]; exists {
			if owner != "notes" || extension != "md" || note.Body == nil {
				return nil, syncpeer.ErrInvalid
			}
			reference = *note.Body
			source = note.Contents
			parent := syncBlobDirectory + "/durable"
			if _, err := r.dir.Lstat(parent + "/" + reference.SHA256); errors.Is(err, os.ErrNotExist) {
				if _, err := r.receiveSyncBlob(ctx, parent, parent+"/"+reference.SHA256, reference, bytes.NewReader(source)); err != nil {
					return nil, err
				}
			} else if err != nil {
				return nil, err
			}
			mime := "text/markdown"
			control.MIME = &mime
		} else {
			var mime *string
			reference, mime, err = peerManagedContent(projection.Entities, entity)
			if err != nil {
				return nil, err
			}
			control.MIME = mime
			source, err = peer.readBlob(ctx, reference)
			if err != nil {
				return nil, err
			}
		}
		if current != nil && current.control.ContentHash == reference.SHA256 && !current.control.ContentDeleted && sameText(current.control.MIME, control.MIME) {
			return nil, nil
		}
		control.ContentDeleted = false
		control.ContentHash, control.Size = reference.SHA256, int64(reference.Bytes)
		if control.ObjectID, err = contract.NewID(); err != nil {
			return nil, err
		}
	}
	if control.VersionID, err = contract.NewID(); err != nil {
		return nil, err
	}
	if control.RequestID, err = contract.NewID(); err != nil {
		return nil, err
	}
	if err := control.validate(); err != nil {
		return nil, err
	}
	if control.Size > managedProjectionLimit(&control) {
		return nil, ErrBodyTooLarge
	}
	if !control.ContentDeleted {
		if owner == "calendar" {
			if err := validateSyncCalendar(control, source); err != nil {
				return nil, syncpeer.ErrConstraint
			}
		}
		if err := r.publishBatchObject(ctx, owner, control.ObjectID, source); err != nil {
			return nil, err
		}
	}
	var stamp syncv1.Sequence
	for _, field := range entity.Fields {
		stamp = max(stamp, field.Clock.Millis)
	}
	if entity.Tombstone != nil {
		stamp = max(stamp, entity.Tombstone.Millis)
	}
	return &peerFile{control: control, previous: previous, entity: entity, stamp: int64(stamp) / 1000}, nil
}

func (peer *PeerSync) applyFile(ctx context.Context, tx *sql.Tx, file peerFile) (syncv1.CommittedChange, error) {
	control := file.control
	empty := syncv1.CommittedChange{}
	r := peer.root
	current, err := r.managedFileRecord(ctx, tx, control.ModuleKey, "f.file_id=? AND v.revision=f.revision", control.FileID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return empty, err
	}
	if current == nil && file.previous != "" || current != nil && current.control.VersionID != file.previous {
		return empty, ErrConflict
	}
	session := &Session{root: r, owner: control.ModuleKey, installation: r.localDeviceID}
	var inputs []journalRow
	r.managedGraphCookie = nil
	if err := session.writeFileMutationAt(ctx, tx, control, current, &inputs, file.stamp); err != nil {
		return empty, err
	}
	if err := writeSyncEntity(ctx, tx, file.entity); err != nil {
		return empty, err
	}
	op := "upsert"
	if control.ContentDeleted {
		op = "delete"
	}
	return syncv1.CommittedChange{Entity: file.entity, Op: op}, nil
}

func (peer *PeerSync) checkLedger(ctx context.Context, rows map[syncv1.EntityKey]syncv1.Entity) error {
	ledger := &SyncAccountingLedger{root: peer.root, files: map[string]fileControl{}}
	references := map[string]syncv1.BlobRef{}
	for key, row := range rows {
		if row.Deleted || key.Wire() != "platform:managed-file" || string(row.Fields["moduleKey"].Value) != "\"accounting\"" {
			continue
		}
		ref, mime, err := peerManagedContent(rows, row)
		if err != nil {
			return err
		}
		path, first := peerJSONField[string](row, "path")
		extension, second := peerJSONField[string](row, "fileExtension")
		if first != nil || second != nil || extension != "json" {
			return syncpeer.ErrConstraint
		}
		revision, err := peerJSONField[int64](row, "revision")
		if err != nil || revision < 1 {
			return syncpeer.ErrConstraint
		}
		control := fileControl{ModuleKey: "accounting", FileID: key.ID, RelativePath: path, Extension: extension, MIME: mime,
			ExpectedRevision: revision - 1, ContentHash: ref.SHA256, Size: int64(ref.Bytes), VersionID: key.ID}
		ledger.files[key.ID] = control
		references[key.ID] = ref
	}
	if peer.accounting == nil {
		return syncpeer.ErrInvalid
	}
	ledger.ids = slices.Sorted(maps.Keys(ledger.files))
	encoded, _ := json.Marshal(ledger.ids)
	ledger.state = digest(encoded)
	ledger.source = func(control fileControl) ([]byte, error) { return peer.readBlob(ctx, references[control.FileID]) }
	return peer.accounting(ctx, ledger, peer.binding.Trust.StrictBalances)
}
