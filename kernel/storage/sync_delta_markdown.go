package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncMarkdownEdit struct {
	head     fileControl
	ancestor *fileControl
	incoming syncv1.TextRef
	merged   *fileControl
}

func (r *Root) prepareSyncMarkdown(ctx context.Context, batch syncv1.Batch) (map[string]syncMarkdownEdit, error) {
	edits := map[string]syncMarkdownEdit{}
	db := r.db["state"]
	for _, unit := range batch.Units {
		for _, change := range unit.Changes {
			field, ok := change.Fields["body"]
			if change.Wire() != "platform:managed-file" || !ok {
				continue
			}
			var incoming syncv1.TextRef
			if syncv1.Decode(field.Value, &incoming) != nil ||
				!slices.Contains(change.Blobs, syncv1.BlobRef{SHA256: incoming.SHA256, Bytes: incoming.Bytes}) ||
				incoming.BaseSHA256 != nil && !syncv1.ValidDigest(*incoming.BaseSHA256) {
				return nil, ErrTypedRow
			}
			head, err := r.managedFileRecord(ctx, db, "notes", "f.file_id=? AND v.revision=f.revision", change.ID)
			if errors.Is(err, ErrNotFound) {
				var owner, extension string
				if incoming.BaseSHA256 != nil ||
					json.Unmarshal(change.Fields["moduleKey"].Value, &owner) != nil || owner != "notes" ||
					json.Unmarshal(change.Fields["fileExtension"].Value, &extension) != nil || extension != "md" {
					return nil, ErrForbidden
				}
				continue
			}
			if err != nil || head.control.Extension != "md" {
				return nil, errors.Join(ErrForbidden, err)
			}
			if incoming.BaseSHA256 != nil && *incoming.BaseSHA256 == head.control.ContentHash && !head.control.ContentDeleted && incoming.Bytes <= syncv1.MaxMarkdownBytes {
				continue
			}
			edit := syncMarkdownEdit{head: head.control, incoming: incoming}
			if incoming.BaseSHA256 != nil {
				ancestor, err := r.managedFileRecord(ctx, db, "notes",
					"f.file_id=? AND o.content_hash=? AND v.content_deleted=0 ORDER BY v.revision DESC LIMIT 1", change.ID, *incoming.BaseSHA256)
				if err == nil {
					edit.ancestor = &ancestor.control
				} else if !errors.Is(err, ErrNotFound) {
					return nil, err
				}
			}
			if edit.ancestor != nil && !edit.head.ContentDeleted {
				if err := r.mergeSyncMarkdownBytes(ctx, &edit); err != nil {
					return nil, err
				}
			}
			edits[change.ID] = edit
		}
	}
	return edits, nil
}

func (r *Root) mergeSyncMarkdownBytes(ctx context.Context, edit *syncMarkdownEdit) error {
	if edit.ancestor.Size > syncv1.MaxMarkdownBytes || edit.head.Size > syncv1.MaxMarkdownBytes || edit.incoming.Bytes > syncv1.MaxMarkdownBytes {
		return nil
	}
	base, err := r.fileObjectBytes(edit.ancestor)
	if err != nil {
		return err
	}
	current, err := r.fileObjectBytes(&edit.head)
	if err != nil {
		return err
	}
	location, _, err := r.syncBlobPath(ctx, edit.incoming.SHA256)
	if errors.Is(err, ErrNotFound) || errors.Is(err, os.ErrNotExist) {
		location, err = syncBlobDirectory+"/durable/"+edit.incoming.SHA256, nil
	}
	if err != nil {
		return err
	}
	incoming, err := r.read(location, int64(edit.incoming.Bytes))
	if err != nil || digest(incoming) != edit.incoming.SHA256 {
		return errors.Join(ErrExternal, err)
	}
	merged, err := syncv1.MergeMarkdown(base, current, incoming, time.Now().Add(100*time.Millisecond))
	if errors.Is(err, syncv1.ErrTextConflict) {
		return nil
	}
	if err != nil {
		return err
	}
	control := edit.head
	control.ExpectedRevision++
	control.ExpectedState = nil
	control.ContentHash, control.Size = digest(merged), int64(len(merged))
	if control.ObjectID, err = contract.NewID(); err != nil {
		return err
	}
	if control.VersionID, err = contract.NewID(); err != nil {
		return err
	}
	if control.RequestID, err = contract.NewID(); err != nil {
		return err
	}
	if err := control.validate(); err != nil {
		return err
	}
	if err := r.publishBatchObject(ctx, "notes", control.ObjectID, merged); err != nil {
		return err
	}
	edit.merged = &control
	return nil
}

func (r *Root) commitSyncMarkdown(ctx context.Context, tx *sql.Tx, epoch string, edit syncMarkdownEdit, change syncv1.Change, current *syncv1.Entity) ([]syncv1.CommittedChange, string, error) {
	head, err := r.managedFileRecord(ctx, tx, "notes", "f.file_id=? AND v.revision=f.revision", change.ID)
	if err != nil {
		return nil, "", err
	}
	if head.control.VersionID != edit.head.VersionID {
		return nil, "", &syncv1.ProtocolError{Status: 503, Code: "retry_current_head", Retryable: true}
	}
	if current == nil {
		return nil, "", ErrIncompatible
	}
	if edit.merged != nil {
		files := &Session{root: r, owner: "notes", installation: r.localDeviceID}
		var inputs []journalRow
		if err := files.writeFileMutation(ctx, tx, *edit.merged, head, &inputs); err != nil {
			return nil, "", err
		}
		clock, err := r.nextSyncClock(ctx, tx, epoch)
		if err != nil {
			return nil, "", err
		}
		_, unit, err := r.buildSyncUnit(ctx, tx, "notes", clock, inputs)
		return unit.Changes, "", err
	}
	if len(current.Conflicts) >= 32 {
		return nil, "", ErrBodyTooLarge
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, "", err
	}
	kind := "markdown"
	if current.Deleted {
		kind = "delete_edit"
	}
	blobs := []syncv1.BlobRef{{SHA256: edit.head.ContentHash, Bytes: syncv1.Sequence(edit.head.Size)},
		{SHA256: edit.incoming.SHA256, Bytes: edit.incoming.Bytes}}
	if edit.ancestor != nil {
		blobs = append(blobs, syncv1.BlobRef{SHA256: edit.ancestor.ContentHash, Bytes: syncv1.Sequence(edit.ancestor.Size)})
	}
	branch := syncv1.Conflict{ID: id, Kind: kind, BaseRevision: change.BaseRevision,
		Mine: maps.Clone(current.Fields), Theirs: maps.Clone(change.Fields), Blobs: blobs}
	current.Conflicts = append(current.Conflicts, branch)
	current.Revision++
	if err := writeSyncEntity(ctx, tx, *current); err != nil {
		return nil, "", err
	}
	op := "upsert"
	if current.Deleted {
		op = "delete"
	}
	return []syncv1.CommittedChange{{Entity: *current, Op: op}}, id, nil
}
