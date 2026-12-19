package storage

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"errors"
	"io"
	"io/fs"
	"log"
	"os"
	"path/filepath"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type coldStage string

func (stage *coldStage) begin(next coldStage) {
	if stage == nil {
		return
	}
	stage.finish(nil)
	*stage = next
	log.Printf("cold stage=%s status=start", next)
}

func (stage coldStage) finish(err error) {
	if stage == "" {
		return
	}
	if err == nil {
		log.Printf("cold stage=%s status=ok", stage)
		return
	}
	reason := "internal"
	for _, cause := range []error{context.Canceled, context.DeadlineExceeded, ErrForbidden, ErrExternal, ErrUnsafePath, ErrGroupUnproven, ErrInsufficientStorage, ErrConflict, ErrIncompatible, ErrUnknown} {
		if errors.Is(err, cause) {
			reason = cause.Error()
			break
		}
	}
	log.Printf("cold stage=%s status=failed cause=%s", stage, reason)
}

func (r *Root) coldAdmission(ctx context.Context, epoch string) error {
	if _, err := r.dir.Lstat(spaceJoinPrevious); !errors.Is(err, os.ErrNotExist) {
		return ErrGroupUnproven
	}
	if r.recoveryOffline || r.nativeSecrets == nil || r.SpaceJoinPending() || r.generation == nil || r.generation.JoinReceipt == "" || contract.IsReadOnly(ctx) {
		return ErrSpaceNotEmpty
	}
	binding, err := r.readSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "client" || binding.Epoch != epoch || binding.Paused {
		return errors.Join(ErrSpaceNotEmpty, err)
	}
	var ready bool
	err = r.db["state"].QueryRowContext(ctx, "SELECT last_applied_seq=0 AND pending_entry IS NULL AND held_entries IS NULL FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&ready)
	if err != nil || !ready {
		return errors.Join(ErrSpaceNotEmpty, err)
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	var dirty bool
	if err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*')").Scan(&dirty); err != nil || dirty {
		return errors.Join(ErrSpaceNotEmpty, err)
	}
	return r.checkEmptyForSpaceJoinLocked(ctx)
}

func (r *Root) ColdEligible(ctx context.Context, epoch string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.coldAdmission(ctx, epoch)
}

func (r *Root) cloneEmpty(ctx context.Context, c *Root) error {
	generation, err := newGeneration()
	if err != nil {
		return err
	}
	generation.Space, generation.Device, generation.Core, generation.State, generation.Created = r.spaceID, r.localDeviceID, r.coreID, r.stateID, r.generation.Created
	c.generation = generation
	c.spaceID, c.localDeviceID, c.coreID, c.stateID = r.spaceID, r.localDeviceID, r.coreID, r.stateID
	c.projection.Store(r.projection.Load())
	c.extensionRescue.Store(r.extensionRescue.Load())
	c.nativeSecrets = r.nativeSecrets
	c.fail = r.fail
	c.rootPin, err = pinDirectory(c.path, true)
	if err != nil {
		return err
	}
	if err := c.useSchema(r.definition); err != nil {
		return err
	}
	for _, folder := range []string{"database", "files", "files/.platform", "files/.platform/recovery", spaceJoinTransfers, "plugins", "themes"} {
		if err := c.ensureDirectory(folder); err != nil {
			return err
		}
	}
	if err := c.newGenerationDirectory(); err != nil {
		return err
	}
	if err := c.pinStores(); err != nil {
		return err
	}
	for _, name := range databaseNames {
		if err := r.generation.verify(r.db[name], name); err != nil {
			return err
		}
		if err := r.backupDatabase(ctx, c.path, name, func(_ string, src io.Reader) error {
			dst, err := c.dir.OpenFile(c.storeFile(name), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
			if err != nil {
				return err
			}
			_, copyErr := io.Copy(dst, src)
			return errors.Join(copyErr, dst.Sync(), dst.Close())
		}); err != nil {
			return err
		}
		if err := c.openDatabase(name, false); err != nil {
			return err
		}
		db := c.db[name]
		if err := r.generation.verify(db, name); err != nil {
			return err
		}
		if err := requireOne(db.ExecContext(ctx, "UPDATE store_generation SET generation=?,store_group_id=? WHERE role=? AND generation=?", generation.Generation, generation.Group, name, r.generation.Generation)); err != nil {
			return err
		}
		if err := generation.verify(db, name); err != nil {
			return err
		}
		if err := c.fileWriteCheckpoint(ctx, "cold-store-"+name); err != nil {
			return err
		}
	}
	if err := c.synchronizeDirectory(c.storeDirectory()); err != nil {
		return err
	}
	return c.admitPlatformStores()
}

func (r *Root) coldMove(stage, name string) error {
	if err := r.check(stage+"/"+name, false); err != nil {
		return err
	}
	if err := r.check(name, true); err != nil {
		return err
	}
	if _, err := r.dir.Lstat(name); !errors.Is(err, os.ErrNotExist) {
		return ErrExternal
	}
	if err := r.dir.Rename(stage+"/"+name, name); err != nil {
		return err
	}
	parent := filepath.ToSlash(filepath.Dir(name))
	return errors.Join(r.synchronizeDirectory(parent), r.synchronizeDirectory(stage+"/"+parent))
}

type coldProgressKey struct{}

func WithColdProgress(ctx context.Context, update func(string, int64, int64)) context.Context {
	return context.WithValue(ctx, coldProgressKey{}, update)
}

func coldProgress(ctx context.Context, stage string, records int64) {
	if update, ok := ctx.Value(coldProgressKey{}).(func(string, int64, int64)); ok {
		update(stage, 0, records)
	}
}

func (r *Root) publishCold(ctx context.Context, c *Root, stage string, identity fs.FileInfo, previous []byte, cut syncv1.ColdCut, phase *coldStage) error {
	phase.begin("admission")
	if err := r.coldAdmission(ctx, cut.Epoch); err != nil {
		return err
	}
	if err := r.admitPlatform(); err != nil {
		return err
	}
	phase.begin("seal")
	if err := c.verifyDirectoryPins(); err != nil {
		return err
	}
	next, err := c.encodeGeneration()
	if err != nil {
		return err
	}
	if err := c.Close(); err != nil {
		return err
	}
	if err := r.fileWriteCheckpoint(ctx, "cold-sealed"); err != nil {
		return err
	}
	current, err := r.dir.Lstat(stage)
	if err != nil || !os.SameFile(current, identity) || r.check(stage, false) != nil {
		return ErrExternal
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	coldProgress(ctx, "publish", 0)
	if err := ctx.Err(); err != nil {
		return err
	}
	phase.begin("marker")
	if err := r.exclusiveWrite(spaceJoinPrevious, next); err != nil {
		return err
	}
	ctx = context.WithoutCancel(ctx)
	r.sealOnClose = false
	phase.begin("move")
	for _, folder := range []string{"files", "files/.platform", "plugins", "themes"} {
		entries, err := fs.ReadDir(r.dir.FS(), stage+"/"+folder)
		if err != nil {
			return err
		}
		for _, entry := range entries {
			name := folder + "/" + entry.Name()
			if name == "files/.platform" || name == spaceJoinTransfers || name == "files/.platform/recovery" {
				continue
			}
			if !entry.IsDir() {
				return ErrUnsafePath
			}
			if err := r.coldMove(stage, name); err != nil {
				return err
			}
			if err := r.fileWriteCheckpoint(ctx, "cold-files"); err != nil {
				return err
			}
		}
	}
	if err := r.coldMove(stage, c.storeDirectory()); err != nil {
		return err
	}
	if err := r.fileWriteCheckpoint(ctx, "cold-before-switch"); err != nil {
		return err
	}
	phase.begin("reopen")
	for _, db := range r.db {
		if err := db.Close(); err != nil {
			return err
		}
	}
	if err := r.databasePin.close(); err != nil {
		return err
	}
	r.databasePin = nil
	r.db = make(map[string]*sql.DB)
	r.generation = nil
	if err := r.chooseGeneration(next); err != nil {
		return err
	}
	if err := r.pinStores(); err != nil {
		return err
	}
	for _, name := range databaseNames {
		if err := r.openDatabase(name, false); err != nil {
			return err
		}
		if err := r.generation.verify(r.db[name], name); err != nil {
			return err
		}
	}
	r.fileIndex = nil
	r.managedGraphCookie = nil
	r.projectionQuota.Store(nil)
	r.installations.Store(nil)
	r.stateGeneration++
	phase.begin("verify")
	if err := r.verifyCold(ctx, cut); err != nil {
		return err
	}
	phase.begin("manifest")
	if err := r.publishGeneration(previous, next, phase); err != nil {
		return err
	}
	phase.begin("clear_marker")
	if err := r.fileWriteCheckpoint(ctx, "cold-after-switch"); err != nil {
		return err
	}
	if err := r.dir.Remove(spaceJoinPrevious); err != nil {
		return err
	}
	if err := r.synchronizeDirectory(spaceJoinTransfers); err != nil {
		return err
	}
	r.sealOnClose = true
	return r.fileWriteCheckpoint(ctx, "cold-ready")
}

func (r *Root) coldFence(ctx context.Context) ([8]int64, error) {
	var result [8]int64
	for index, name := range databaseNames {
		if err := r.db[name].QueryRowContext(ctx, "SELECT total_changes(),data_version FROM pragma_data_version").Scan(&result[index*2], &result[index*2+1]); err != nil {
			return result, err
		}
	}
	return result, nil
}

func (r *Root) prepareColdStage(ctx context.Context, stage string) error {
	if err := r.check(stage, true); err != nil {
		return err
	}
	scope := "cold-import:" + r.generation.Generation
	owner := stage + "/owner"
	if identity, err := r.dir.Lstat(stage); err == nil {
		sealed, err := r.read(owner, 4096)
		if err != nil {
			return ErrExternal
		}
		path, err := r.nativeSecrets.Unprotect(ctx, sealed, scope)
		if err != nil || string(path) != stage {
			return ErrExternal
		}
		current, err := r.dir.Lstat(stage)
		if err != nil || !os.SameFile(identity, current) || r.check(stage, false) != nil {
			return ErrExternal
		}
		if err := r.dir.RemoveAll(stage); err != nil {
			return err
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	sealed, err := r.nativeSecrets.Protect(ctx, []byte(stage), scope)
	if err != nil {
		return err
	}
	if err := r.dir.Mkdir(stage, 0700); err != nil {
		return err
	}
	return r.exclusiveWrite(owner, sealed)
}

func (r *Root) ImportCold(ctx context.Context, cut syncv1.ColdCut, domains map[string]int, src io.Reader, confirm func(context.Context, *Root) (syncv1.ColdCut, error)) (result error) {
	if cut.Space != r.spaceID || cut.Receiver != r.localDeviceID || domains["platform"] != 1 || domains["content"] != 1 || confirm == nil {
		return ErrForbidden
	}
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	r.peerWork.Lock()
	defer r.peerWork.Unlock()
	if err := r.ColdEligible(ctx, cut.Epoch); err != nil {
		return err
	}
	stage := spaceJoinTransfers + "/cold-" + r.generation.Generation
	if err := r.check(spaceJoinTransfers, false); err != nil {
		return err
	}
	if err := r.prepareColdStage(ctx, stage); err != nil {
		return err
	}
	identity, err := r.dir.Lstat(stage)
	if err != nil {
		return err
	}
	defer func() {
		if _, err := r.dir.Lstat(spaceJoinPrevious); !errors.Is(err, os.ErrNotExist) {
			return
		}
		current, err := r.dir.Lstat(stage)
		if err != nil || !os.SameFile(identity, current) || r.check(stage, false) != nil {
			result = errors.Join(result, ErrExternal)
			return
		}
		result = errors.Join(result, r.dir.RemoveAll(stage), r.synchronizeDirectory(spaceJoinTransfers))
	}()
	dir, err := r.dir.OpenRoot(stage)
	if err != nil {
		return err
	}
	c := &Root{dir: dir, path: filepath.Join(r.path, filepath.FromSlash(stage)), db: map[string]*sql.DB{}}
	defer c.Close()
	file, err := dir.OpenFile("pack", os.O_CREATE|os.O_EXCL|os.O_RDWR, 0600)
	if err != nil {
		return err
	}
	defer file.Close()
	received := sha256.New()
	if err := syncv1.Timed(ctx, "cold.download", func() error { return receiveColdPack(ctx, src, cut, io.MultiWriter(file, received)) }); err != nil {
		return err
	}
	if err := errors.Join(file.Sync(), singleLink(file), r.synchronizeDirectory(stage), r.synchronizeDirectory(spaceJoinTransfers)); err != nil {
		return err
	}
	coldProgress(ctx, "verify", 0)
	if err := r.fileWriteCheckpoint(ctx, "cold-blocks"); err != nil {
		return err
	}
	current, err := r.dir.Lstat(stage)
	if err != nil || !os.SameFile(current, identity) || r.check(stage, false) != nil {
		return ErrExternal
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return err
	}
	if err := r.ColdEligible(ctx, cut.Epoch); err != nil {
		return err
	}
	before, err := r.coldFence(ctx)
	if err != nil {
		return err
	}
	previous, err := r.read("reeflat.json", 4096)
	if err != nil {
		return err
	}
	if err := syncv1.Timed(ctx, "cold.stores", func() error { return r.cloneEmpty(ctx, c) }); err != nil {
		return err
	}
	stored := sha256.New()
	if err := syncv1.Timed(ctx, "cold.build", func() error { return c.deriveCold(ctx, cut, io.TeeReader(file, stored), domains) }); err != nil {
		return err
	}
	if !bytes.Equal(received.Sum(nil), stored.Sum(nil)) {
		return ErrExternal
	}
	if err := file.Close(); err != nil {
		return err
	}
	if err := dir.Remove("pack"); err != nil {
		return err
	}
	if err := r.fileWriteCheckpoint(ctx, "cold-tail"); err != nil {
		return err
	}
	var phase coldStage
	phase.begin("authorization")
	defer func() { phase.finish(result) }()
	end, err := confirm(ctx, c)
	if err != nil {
		return err
	}
	if end.LatestSeq < cut.LatestSeq || end.FloorSeq != cut.FloorSeq {
		return ErrConflict
	}
	identityCut := end
	identityCut.LatestSeq, identityCut.State, identityCut.History = cut.LatestSeq, cut.State, cut.History
	if identityCut.ID() != cut.ID() || end.LatestSeq == cut.LatestSeq && end.ID() != cut.ID() {
		return ErrConflict
	}
	phase.begin("fence")
	if end.LatestSeq != cut.LatestSeq {
		if err := c.verifyCold(ctx, end); err != nil {
			return err
		}
	}
	if err := r.lockSharedWrites(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	after, err := r.coldFence(ctx)
	if err != nil || after != before {
		return errors.Join(ErrConflict, err)
	}
	return syncv1.Timed(ctx, "cold.publish", func() error { return r.publishCold(ctx, c, stage, identity, previous, end, &phase) })
}
