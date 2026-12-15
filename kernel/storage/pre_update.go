package storage

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const preUpdatePath = snapshotDirectory + "/pre-update.pin.seal"
const preUpdatePurpose = "reeflat-pre-update-pin"

type updatePin struct {
	ID         string `json:"snapshotId"`
	Space      string `json:"spaceId"`
	Device     string `json:"deviceId"`
	Generation string `json:"generation"`
	Created    int64  `json:"createdAt"`
	SHA256     string `json:"sha256"`
	Saved      string `json:"savedAt"`
	Journal    string `json:"journalState"`
	Target     string `json:"targetVersion"`
	Pinned     int64  `json:"pinnedAt"`
}

func (r *Root) updatePin(ctx context.Context) (updatePin, error) {
	var pin updatePin
	sealed, err := r.read(preUpdatePath, 8192)
	if errors.Is(err, os.ErrNotExist) {
		return pin, nil
	}
	if err != nil {
		return pin, err
	}
	if r.nativeSecrets == nil || r.generation == nil {
		return pin, ErrForbidden
	}
	encoded, err := r.nativeSecrets.Unprotect(ctx, sealed, preUpdatePurpose)
	if err != nil || contract.Decode(encoded, &pin) != nil || !contract.IsID(pin.ID) || pin.Space != r.spaceID || pin.Device != r.localDeviceID || pin.Generation != r.generation.Generation || pin.Pinned <= 0 || contract.ReleaseChannel(pin.Target) == "" {
		return updatePin{}, ErrGroupUnproven
	}
	return pin, nil
}

func (p updatePin) matches(item Snapshot) bool {
	return item.Kind == "hot" && p.ID == item.ID && p.Created == item.Created && p.SHA256 == item.SHA256 && p.Space == item.Space && p.Device == item.Device && p.Generation == item.Generation
}

func (r *Root) snapshotWatermark(ctx context.Context) (string, uint64, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	journal, err := r.journalValidationState(ctx, r.db["state"])
	if err != nil {
		return "", 0, err
	}
	sum := sha256.New()
	fmt.Fprintf(sum, "%v:%d:%s", journal, r.rotation.writes.Load(), r.SavedAt())
	var size uint64
	add := func(name string, optional bool) error {
		if err := r.check(name, optional); err != nil {
			return err
		}
		file, err := r.dir.Open(name)
		if optional && errors.Is(err, os.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		defer file.Close()
		before, err := file.Stat()
		if err != nil || !before.Mode().IsRegular() {
			return ErrUnsafePath
		}
		fmt.Fprintf(sum, "%q:%d:%d:", name, before.Size(), before.ModTime().UnixNano())
		count, err := io.Copy(sum, backupReader{ctx, file})
		if err != nil {
			return err
		}
		after, err := r.dir.Lstat(name)
		if err != nil || !unchangedAdmissionFile(before, after) || count != before.Size() {
			return ErrExternal
		}
		size += uint64(count) + 4096 + uint64(len(name))*2
		return nil
	}
	for _, store := range databaseNames {
		name := r.storeFile(store)
		if err := add(name, false); err != nil {
			return "", 0, err
		}
		if err := add(name+"-wal", true); err != nil {
			return "", 0, err
		}
	}
	if err := add("reeflat.json", false); err != nil {
		return "", 0, err
	}
	if err := add("database/manifest.json", true); err != nil {
		return "", 0, err
	}
	for _, dir := range []string{"files", "plugins", "themes", "icons"} {
		if _, err := r.dir.Lstat(dir); errors.Is(err, os.ErrNotExist) && dir != "files" {
			continue
		}
		err := fs.WalkDir(r.dir.FS(), dir, func(name string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if entry.IsDir() || strings.EqualFold(name, serverKeyPath) {
				return nil
			}
			if !entry.Type().IsRegular() {
				return ErrUnsafePath
			}
			return add(name, false)
		})
		if err != nil {
			return "", 0, err
		}
	}
	return hex.EncodeToString(sum.Sum(nil)), size, nil
}

func snapshotBudget(root string, size uint64) error {
	work, err := availableStorage(root)
	if err != nil {
		return err
	}
	verify, err := availableStorage(os.TempDir())
	if err != nil {
		return err
	}
	same, err := sameStorageVolume(root, os.TempDir())
	if err != nil {
		return err
	}
	required := 2*size + 64<<20
	if work < required || verify < required || same && min(work, verify) < 2*required {
		return ErrInsufficientStorage
	}
	return nil
}

func (r *Root) EnsurePreUpdateSnapshot(ctx context.Context, target string) (Snapshot, error) {
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	var item Snapshot
	if contract.IsReadOnly(ctx) || r.nativeSecrets == nil || r.generation == nil || contract.ReleaseChannel(target) == "" {
		return item, ErrForbidden
	}
	if r.closed.Load() || r.SpaceJoinPending() || r.syncSwitch.Load() != nil {
		return item, ErrConflict
	}
	pin, err := r.updatePin(ctx)
	if err != nil {
		return item, err
	}
	version := r.rotation.writes.Load()
	before, size, err := r.snapshotWatermark(ctx)
	if err != nil {
		return item, err
	}
	if pin.ID != "" && pin.ID == r.rotation.proven && pin.Journal == before && pin.Saved == r.SavedAt() && version == r.rotation.saved {
		list, err := r.verifiedSnapshots(false)
		if err != nil {
			return item, err
		}
		for _, candidate := range list {
			if candidate.Kind != "hot" {
				continue
			}
			if pin.matches(candidate) {
				if valid, err := r.readSnapshot(candidate.ID, true); err == nil && valid == candidate {
					item = valid
				}
			}
			break
		}
	}
	if item.ID == "" {
		if err := snapshotBudget(r.path, size); err != nil {
			return item, err
		}
		path, err := os.MkdirTemp("", "reeflat-verify-")
		if err != nil {
			return item, err
		}
		defer os.RemoveAll(path)
		item, err = r.captureSnapshot(ctx, filepath.Join(path, "verified"))
		if err != nil {
			return Snapshot{}, err
		}
	}
	after, _, err := r.snapshotWatermark(ctx)
	if err != nil || before != after || version != r.rotation.writes.Load() || r.SpaceJoinPending() || r.syncSwitch.Load() != nil {
		return Snapshot{}, errors.Join(ErrConflict, err)
	}
	pin = updatePin{item.ID, item.Space, item.Device, item.Generation, item.Created, item.SHA256, r.SavedAt(), before, target, time.Now().Unix()}
	encoded, err := json.Marshal(pin)
	if err != nil {
		return Snapshot{}, err
	}
	sealed, err := r.nativeSecrets.Protect(ctx, encoded, preUpdatePurpose)
	if err != nil {
		return Snapshot{}, err
	}
	id, err := contract.NewID()
	if err != nil {
		return Snapshot{}, err
	}
	staged := snapshotPath(id) + ".pin"
	if err := r.exclusiveWrite(staged, sealed); err != nil {
		return Snapshot{}, err
	}
	defer r.dir.Remove(staged)
	if ctx.Err() != nil || version != r.rotation.writes.Load() || pin.Saved != r.SavedAt() {
		return Snapshot{}, ErrConflict
	}
	if err := r.dir.Rename(staged, preUpdatePath); err != nil {
		return Snapshot{}, err
	}
	if err := r.synchronizeDirectory(snapshotDirectory); err != nil {
		return Snapshot{}, err
	}
	if actual, err := r.updatePin(ctx); err != nil || actual != pin {
		return Snapshot{}, errors.Join(ErrGroupUnproven, err)
	}
	r.rotation.releaseID = ""
	r.rotation.proven = item.ID
	r.rotation.saved = version
	return item, r.trimSnapshots(ctx, "", item.ID)
}

func (r *Root) ReleasePreUpdateSnapshot(ctx context.Context) error {
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	if contract.IsReadOnly(ctx) || r.closed.Load() {
		return ErrForbidden
	}
	pin, err := r.updatePin(ctx)
	if err != nil || pin.ID == "" {
		return err
	}
	if pin.Target != contract.CurrentAppVersion() {
		return ErrConflict
	}
	list, err := r.verifiedSnapshots(true)
	if err != nil {
		return err
	}
	for _, item := range list {
		if item.Kind == "hot" && item.ID != pin.ID && item.Created > pin.Pinned {
			if err := r.unpinUpdate(); err != nil {
				return err
			}
			return r.trimSnapshots(ctx, "", "")
		}
	}
	r.rotation.releaseID = pin.ID
	return ErrConflict
}

func (r *Root) unpinUpdate() error {
	if err := r.dir.Remove(preUpdatePath); err != nil {
		return err
	}
	r.rotation.proven = ""
	r.rotation.releaseID = ""
	return r.synchronizeDirectory(snapshotDirectory)
}
