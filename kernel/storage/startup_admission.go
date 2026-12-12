package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"runtime/debug"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type startupAdmission struct {
	cleanFiles                                   []inspectionFile
	inspectedCore, inspectedState, checkingState string
	checkingDB                                   *sql.DB
	proof                                        journalValidation
	sealed, coreReused                           bool
	writableCoreMatches, writableStateMatches    bool
}

const cleanAdmissionPath = "files/.platform/clean-admission.seal"

type cleanStartupSeal struct {
	CoreID, StateID, SpaceID, DeviceID string
	Digests                            [4]string
	Modified                           [4]int64
	Manifest                           string
	Original                           []byte
	SnapshotPending                    bool `json:",omitempty"`
}

func (r *Root) cleanAdmissionScope() string {
	hash := sha256.New()
	for _, name := range databaseNames {
		hash.Write(r.definition.Stores[name].canonical)
	}
	if build, ok := debug.ReadBuildInfo(); ok {
		io.WriteString(hash, build.String())
	}
	return "reeflat-clean-admission:1:" + digest([]byte(r.path)) + ":" + hex.EncodeToString(hash.Sum(nil))
}

func (r *Root) cleanDatabaseImages() ([]inspectionFile, [4]string, error) {
	var digests [4]string
	files := make([]inspectionFile, 0, len(databaseNames))
	for index, name := range databaseNames {
		path := r.storeFile(name)
		if err := r.check(path, false); err != nil {
			return nil, digests, err
		}
		file, err := r.dir.Open(path)
		if err != nil {
			return nil, digests, err
		}
		before, err := file.Stat()
		if err != nil || !before.Mode().IsRegular() || before.Size() > maxSQLiteInspectionBytes {
			return nil, digests, errors.Join(ErrIncompatible, err, file.Close())
		}
		if err := singleLink(file); err != nil {
			return nil, digests, errors.Join(err, file.Close())
		}
		hash := sha256.New()
		count, readErr := io.Copy(hash, io.LimitReader(file, before.Size()+1))
		after, statErr := r.dir.Lstat(path)
		if err := errors.Join(readErr, statErr, file.Close()); err != nil {
			return nil, digests, err
		}
		if count != before.Size() || !unchangedAdmissionFile(before, after) {
			return nil, digests, ErrExternal
		}
		digests[index] = hex.EncodeToString(hash.Sum(nil))
		files = append(files, inspectionFile{Path: path, info: after})
	}
	return files, digests, nil
}

func unchangedAdmissionFile(before, after os.FileInfo) bool {
	return after.Mode().IsRegular() && os.SameFile(before, after) &&
		before.Size() == after.Size() && before.ModTime().Equal(after.ModTime())
}

func (r *Root) cleanStoreUnchanged(name string, files []inspectionFile) bool {
	path := r.storeFile(name)
	for _, file := range files {
		if file.Path == path {
			info, err := r.dir.Lstat(path)
			return err == nil && unchangedAdmissionFile(file.info, info)
		}
	}
	return false
}

func (r *Root) readCleanSeal() (cleanStartupSeal, bool) {
	var admission cleanStartupSeal
	if r.nativeSecrets == nil {
		return admission, false
	}
	seal, err := r.read(cleanAdmissionPath, 4096)
	if err != nil {
		return admission, false
	}
	plain, err := r.nativeSecrets.Unprotect(context.Background(), seal, r.cleanAdmissionScope())
	defer clear(plain)
	if err != nil || contract.Decode(plain, &admission) != nil ||
		!contract.IsID(admission.CoreID) || !contract.IsID(admission.StateID) ||
		!contract.IsID(admission.SpaceID) || !contract.IsID(admission.DeviceID) {
		return admission, false
	}
	return admission, true
}

func (r *Root) cleanProof() (cleanStartupSeal, []inspectionFile, bool) {
	admission, ok := r.readCleanSeal()
	if !ok {
		return admission, nil, false
	}
	_, dirty, err := r.databaseInspectionFiles()
	if err != nil || dirty {
		return admission, nil, false
	}
	files, digests, err := r.cleanDatabaseImages()
	if err != nil || digests != admission.Digests {
		return admission, nil, false
	}
	for index, file := range files {
		if file.info.ModTime().UnixNano() != admission.Modified[index] {
			return admission, nil, false
		}
	}
	return admission, files, true
}

func (r *Root) consumeCleanAdmission() bool {
	if r.generation != nil {
		if _, dirty, err := r.databaseInspectionFiles(); dirty || err != nil {
			r.rotation.writes.Add(1)
		}
		return false
	}
	admission, files, ok := r.cleanProof()
	if !ok {
		return false
	}
	manifest, err := r.read("reeflat.json", 4096)
	if err != nil || digest(manifest) != admission.Manifest {
		return false
	}
	if _, dirty, err := r.databaseInspectionFiles(); err != nil || dirty {
		return false
	}
	r.coreID, r.stateID = admission.CoreID, admission.StateID
	r.spaceID, r.localDeviceID = admission.SpaceID, admission.DeviceID
	r.startupAdmission.cleanFiles = files
	return true
}

func (r *Root) prepareCleanAdmission() *cleanStartupSeal {
	if !r.sealOnClose || len(r.db) != len(databaseNames) || r.inspectManifest() != nil {
		return nil
	}
	for _, name := range databaseNames {
		var busy, log, checkpointed int
		db := r.db[name]
		if requireOpenStore(db) != nil || db.QueryRow("PRAGMA wal_checkpoint(TRUNCATE)").Scan(&busy, &log, &checkpointed) != nil ||
			busy != 0 || log != checkpointed {
			return nil
		}
	}
	_, digests, err := r.cleanDatabaseImages()
	if err != nil {
		return nil
	}
	for _, name := range databaseNames {
		db := r.db[name]
		if r.verifyStore(db, name) != nil || r.verifyStoreMetadata(db, name) != nil {
			return nil
		}
	}
	return &cleanStartupSeal{CoreID: r.coreID, StateID: r.stateID, SpaceID: r.spaceID, DeviceID: r.localDeviceID, Digests: digests, SnapshotPending: r.rotation.writes.Load() != r.rotation.saved}
}

func (r *Root) saveCleanAdmission(admission cleanStartupSeal) {
	if _, dirty, err := r.databaseInspectionFiles(); err != nil || dirty {
		return
	}
	files, digests, err := r.cleanDatabaseImages()
	if err != nil || digests != admission.Digests {
		return
	}
	for index, file := range files {
		admission.Modified[index] = file.info.ModTime().UnixNano()
	}
	manifest, err := r.read("reeflat.json", 4096)
	if err != nil {
		return
	}
	admission.Manifest = digest(manifest)
	admission.Original = manifest
	plain, err := json.Marshal(admission)
	if err != nil {
		return
	}
	seal, err := r.nativeSecrets.Protect(context.Background(), plain, r.cleanAdmissionScope())
	clear(plain)
	if err == nil && len(seal) > 0 && len(seal) <= 4096 {
		r.storeAdmissionSeal(cleanAdmissionPath, seal)
	}
}

func (r *Root) inspectedStoreImage(name string) string {
	if r.startupAdmission == nil {
		return ""
	}
	switch name {
	case "core":
		return r.startupAdmission.inspectedCore
	case "state":
		return r.startupAdmission.inspectedState
	}
	return ""
}

const admissionSealPath = "files/.platform/state-admission.seal"

func (r *Root) admissionSealScope() string {
	return "reeflat-state-admission:1:" + r.definition.State.Fingerprint + ":" + r.coreID + ":" + r.stateID + ":" + r.localDeviceID
}

func (r *Root) admitSealedState(db *sql.DB, stateImage string) (bool, error) {
	startup := r.startupAdmission
	if r.nativeSecrets == nil || startup == nil || db == r.db["state"] ||
		startup.inspectedCore == "" || stateImage == "" {
		return false, nil
	}
	seal, err := r.read(admissionSealPath, 4096)
	if err != nil {
		return false, nil
	}
	ctx := context.Background()
	plain, err := r.nativeSecrets.Unprotect(ctx, seal, r.admissionSealScope())
	defer clear(plain)
	if err != nil || string(plain) != startup.inspectedCore+stateImage {
		return false, nil
	}
	return true, r.verifyImmutableFileClosure(db)
}

// Cache only the exact bytes that passed full inspection and matched the writable stores.
func (r *Root) rememberStateAdmission() {
	startup := r.startupAdmission
	if r.nativeSecrets == nil || startup == nil || startup.sealed ||
		!startup.coreReused || startup.inspectedCore == "" || startup.inspectedState == "" ||
		r.managedGraphCookie == nil || *r.managedGraphCookie != startup.proof {
		return
	}
	r.storeStateAdmission(startup.inspectedCore, startup.inspectedState)
}

func (r *Root) storeStateAdmission(coreImage, stateImage string) {
	seal, err := r.nativeSecrets.Protect(context.Background(), []byte(coreImage+stateImage), r.admissionSealScope())
	if err == nil && len(seal) > 0 && len(seal) <= 4096 {
		r.storeAdmissionSeal(admissionSealPath, seal)
	}
}

func (r *Root) storeAdmissionSeal(path string, seal []byte) {
	info, err := r.dir.Lstat(path)
	if err == nil {
		if !info.Mode().IsRegular() {
			return
		}
		if _, err := r.read(path, 4096); err != nil {
			return
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return
	}
	id, err := contract.NewID()
	if err != nil {
		return
	}
	pending := path + "-" + id
	if err := r.exclusiveWrite(pending, seal); err != nil {
		return
	}
	if err := r.dir.Rename(pending, path); err != nil {
		_ = r.dir.Remove(pending)
	}
}
