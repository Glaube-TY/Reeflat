package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type coldObject struct {
	name    string
	ref     syncv1.BlobRef
	content []byte
}

func coldObjectFor(unit *syncv1.Unit, refs []syncv1.BlobRef) (coldObject, bool) {
	if len(refs) == 0 {
		return coldObject{}, true
	}
	if len(refs) != 1 || !refs[0].Valid() || refs[0].Bytes > 4<<20 {
		return coldObject{}, false
	}
	for _, change := range unit.Changes {
		if change.Wire() != "platform:file-object" || len(change.Blobs) != 1 || change.Blobs[0] != refs[0] {
			continue
		}
		relative, err := syncObjectLocation(change)
		if err != nil || !strings.HasPrefix(relative, transactionOwner(*unit)+"/") {
			return coldObject{}, false
		}
		return coldObject{name: "files/" + relative, ref: refs[0]}, true
	}
	return coldObject{}, false
}

func (r *Root) writeColdObjects(ctx context.Context, objects []coldObject) error {
	parents := map[string]bool{}
	for _, object := range objects {
		parent := path.Dir(object.name)
		if parents[parent] {
			continue
		}
		parents[parent] = true
		if strings.HasSuffix(parent, "/.reeflat/versions") {
			module, _, _ := strings.Cut(strings.TrimPrefix(parent, "files/"), "/")
			if err := r.ensureManagedObjectDirectory(module); err != nil {
				return err
			}
		} else if _, err := r.ensurePresentedParent(object.name); err != nil {
			return err
		}
	}
	return r.stageObjects(ctx, len(objects), true, func(work context.Context, i int) error {
		object := objects[i]
		if err := r.check(object.name, true); err != nil {
			return err
		}
		file, err := r.dir.OpenFile(object.name, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
		if err != nil {
			return err
		}
		info, err := file.Stat()
		if err == nil {
			err = singleLink(file)
		}
		if err == nil {
			var n int
			n, err = file.Write(object.content)
			if err == nil && n != len(object.content) {
				err = io.ErrShortWrite
			}
		}
		if err == nil {
			err = syncv1.Timed(work, "file.sync", file.Sync)
		}
		if err = errors.Join(err, file.Close(), work.Err()); err != nil {
			return err
		}
		current, err := r.dir.Lstat(object.name)
		if err != nil || !os.SameFile(info, current) || current.Size() != int64(len(object.content)) {
			return errors.Join(ErrExternal, err)
		}
		return r.syncObjectParent(work, path.Dir(object.name))
	})
}

func (r *Root) publishColdCreations(ctx context.Context, tx *sql.Tx, units []syncv1.CommittedUnit, objects []coldObject) error {
	byPath := map[string]coldObject{}
	for _, object := range objects {
		byPath[object.name] = object
	}
	var projections []projectionChange
	var visible []coldObject
	sessions := map[string]*Session{}
	paused := map[string]bool{}
	defer syncv1.Measure(ctx, "publishFiles")()
	for _, unit := range units {
		for _, change := range unit.Changes {
			if change.Wire() != "platform:managed-file" {
				continue
			}
			var module string
			if json.Unmarshal(change.Fields["moduleKey"].Value, &module) != nil || module == "platform" {
				return ErrForbidden
			}
			record, err := r.managedFileRecord(ctx, tx, module, "f.file_id=? AND v.revision=f.revision", change.ID)
			if err != nil {
				return err
			}
			c := &record.control
			if c.ContentDeleted || c.ExpectedRevision != 0 || record.previous != nil {
				return ErrConflict
			}
			if err := r.checkExtensionProjection(ctx, tx, module, paused); err != nil {
				return err
			}
			if paused[module] {
				if err := r.deferExtensionFile(ctx, module, change.ID); err != nil {
					return err
				}
				continue
			}
			session := sessions[module]
			if session == nil {
				installations, err := r.pluginInstallations(ctx, r.localDeviceID)
				if err != nil {
					return err
				}
				var installation string
				for _, value := range installations {
					if value.Key() == module {
						installation = value.ID()
						break
					}
				}
				if installation == "" {
					installation, err = r.admitExtensionForSyncProjection(ctx, module)
					if err != nil {
						return err
					}
				}
				session = &Session{root: r, installation: installation, owner: module, read: true, write: true}
				sessions[module] = session
			}
			location := c.RelativePath
			if location == "" {
				location = fileDataPath(c)
			}
			projection := &fileProjection{installation: session.installation, module: module, fileID: c.FileID, revision: 1, phase: "ready", baseline: c, location: location}
			if err := projection.validate(); err != nil {
				return err
			}
			object, ok := byPath["files/"+objectRelativePath(module, c.ObjectID)]
			if !ok || object.ref.SHA256 != c.ContentHash || int64(object.ref.Bytes) != c.Size {
				return ErrIncompatible
			}
			visible = append(visible, coldObject{name: "files/" + module + "/" + location, content: object.content})
			projections = append(projections, projectionChange{session: session, after: projection})
		}
	}
	if len(visible) == 0 {
		return nil
	}
	if err := r.writeColdObjects(ctx, visible); err != nil {
		return err
	}
	if err := r.fileWriteCheckpoint(ctx, "cold-visible"); err != nil {
		return err
	}
	if err := r.saveProjections(ctx, projections); err != nil {
		return err
	}
	syncv1.Count(ctx, "publication.groups", 1)
	syncv1.Count(ctx, "publication.files", len(visible))
	if len(visible) > 1 {
		syncv1.Count(ctx, "publication.grouped", len(visible))
	}
	return nil
}
