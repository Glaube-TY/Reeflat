package storage

import (
	"archive/zip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const recoveryMarker = "files/.platform/recovery/offline-snapshot"

type snapshotRestore struct {
	record     *Snapshot
	verifyOnly bool
}

func (s snapshotRestore) matches(root *Root) bool {
	if s.record == nil {
		return true
	}
	if root.spaceID != s.record.Space || root.localDeviceID != s.record.Device {
		return false
	}
	if root.generation == nil {
		return s.record.Kind == "cold" && s.record.Generation == ""
	}
	return s.record.Kind == "hot" && s.record.Generation == root.generation.Generation
}

func (r *Root) RecoveryOffline() bool { return r.recoveryOffline }

const snapshotDirectory = "database/snapshots"
const snapshotPeriod = 15 * time.Minute
const snapshotRetention = 3

type snapshotRotation struct {
	mu          sync.Mutex
	cancel      context.CancelFunc
	stopped     chan struct{}
	writes      atomic.Uint64
	saved       uint64
	proven      string
	releaseID   string
	lastFailure atomic.Int64
}

type Snapshot struct {
	ID            string `json:"id"`
	Kind          string `json:"kind"`
	Created       int64  `json:"createdAt"`
	Space         string `json:"spaceId"`
	Device        string `json:"deviceId"`
	Generation    string `json:"generation"`
	LegacyModules bool   `json:"legacyModules"`
	SHA256        string `json:"sha256"`
}

func snapshotPath(id string) string { return snapshotDirectory + "/" + id }

func (r *Root) archiveHash(id string) (string, error) {
	name := snapshotPath(id) + ".zip"
	if err := r.check(name, false); err != nil {
		return "", err
	}
	file, err := r.dir.Open(name)
	if err != nil {
		return "", err
	}
	sum := sha256.New()
	_, err = io.Copy(sum, file)
	if err = errors.Join(err, file.Close()); err != nil {
		return "", err
	}
	return hex.EncodeToString(sum.Sum(nil)), nil
}

func (r *Root) readSnapshot(id string, verify bool) (Snapshot, error) {
	var snapshot Snapshot
	if !contract.IsID(id) || r.nativeSecrets == nil {
		return snapshot, ErrForbidden
	}
	sealed, err := r.read(snapshotPath(id)+".seal", 8192)
	if err != nil {
		return snapshot, err
	}
	encoded, err := r.nativeSecrets.Unprotect(context.Background(), sealed, "reeflat-snapshot:"+id)
	if err != nil || contract.Decode(encoded, &snapshot) != nil || snapshot.ID != id || snapshot.Space != r.spaceID || snapshot.Device != r.localDeviceID || snapshot.Created <= 0 ||
		snapshot.Kind != "cold" && snapshot.Kind != "hot" || snapshot.Kind == "hot" && (r.generation == nil || snapshot.Generation != r.generation.Generation) {
		return Snapshot{}, ErrGroupUnproven
	}
	if verify {
		hash, err := r.archiveHash(id)
		if err != nil || hash != snapshot.SHA256 {
			return Snapshot{}, errors.Join(ErrIncompatible, err)
		}
	}
	return snapshot, nil
}

func (r *Root) verifiedSnapshots(verify bool) ([]Snapshot, error) {
	list := []Snapshot{}
	if err := r.check(snapshotDirectory, true); err != nil {
		return nil, err
	}
	entries, err := fs.ReadDir(r.dir.FS(), snapshotDirectory)
	if errors.Is(err, os.ErrNotExist) {
		return list, nil
	}
	if err != nil {
		return nil, err
	}
	for _, entry := range entries {
		if !entry.Type().IsRegular() || !strings.HasSuffix(entry.Name(), ".seal") {
			continue
		}
		id := strings.TrimSuffix(entry.Name(), ".seal")
		if !contract.IsID(id) {
			continue
		}
		item, err := r.readSnapshot(id, verify)
		if err == nil {
			list = append(list, item)
		} else if verify {
			r.rotation.lastFailure.CompareAndSwap(0, time.Now().Unix())
		}
	}
	slices.SortFunc(list, func(a, b Snapshot) int {
		if a.Created > b.Created {
			return -1
		}
		if a.Created < b.Created {
			return 1
		}
		return strings.Compare(b.ID, a.ID)
	})
	return list, nil
}

func (r *Root) PinnedSnapshot(ctx context.Context) (Snapshot, error) {
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	if r.closed.Load() {
		return Snapshot{}, ErrConflict
	}
	pin, err := r.updatePin(ctx)
	if err != nil || pin.ID == "" {
		return Snapshot{}, err
	}
	item, err := r.readSnapshot(pin.ID, false)
	if err != nil || !pin.matches(item) {
		return Snapshot{}, ErrGroupUnproven
	}
	return item, nil
}

func (r *Root) Snapshots() ([]Snapshot, int64, error) {
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	if r.closed.Load() {
		return nil, 0, ErrConflict
	}
	list, err := r.verifiedSnapshots(true)
	return list, r.rotation.lastFailure.Load(), err
}

func (r *Root) extractSnapshot(ctx context.Context, record Snapshot, destination string, verifyOnly bool) error {
	var plans []*ModulePlan
	var err error
	if record.LegacyModules {
		plans, err = formatTwoPlans()
		if err != nil {
			return err
		}
	}
	name := snapshotPath(record.ID) + ".zip"
	if err = r.check(name, false); err != nil {
		return err
	}
	file, err := r.dir.Open(name)
	if err != nil {
		return err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return err
	}
	sum := sha256.New()
	if _, err := io.Copy(sum, file); err != nil || hex.EncodeToString(sum.Sum(nil)) != record.SHA256 {
		return errors.Join(ErrIncompatible, err)
	}
	archive, err := zip.NewReader(file, info.Size())
	if err != nil {
		return err
	}
	var key []byte
	if !verifyOnly {
		key, err = r.restoreServerKey()
		if err != nil {
			return err
		}
		defer clear(key)
	}
	_, err = prepareBackupRestoreArchive(ctx, archive, destination, r.nativeSecrets, key, snapshotRestore{record: &record, verifyOnly: verifyOnly}, plans...)
	return err
}

func (r *Root) RestoreSnapshot(ctx context.Context, id string, created int64) (string, error) {
	if contract.IsReadOnly(ctx) {
		return "", ErrForbidden
	}
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	if r.closed.Load() {
		return "", ErrConflict
	}
	record, err := r.readSnapshot(id, true)
	if err != nil || record.Created != created {
		return "", errors.Join(ErrConflict, err)
	}
	request, err := contract.NewID()
	if err != nil {
		return "", err
	}
	target := filepath.Join(filepath.Dir(r.path), "reeflat-restored-"+request)
	if err := r.extractSnapshot(ctx, record, target, false); err != nil {
		return "", err
	}
	return target, nil
}

func (r *Root) captureSnapshot(ctx context.Context, target string) (Snapshot, error) {
	var record Snapshot
	if r.nativeSecrets == nil {
		return record, ErrForbidden
	}
	if err := r.ensureDirectory(snapshotDirectory); err != nil {
		return record, err
	}
	id, err := contract.NewID()
	if err != nil {
		return record, err
	}
	name := snapshotPath(id)
	version := r.rotation.writes.Load()
	meta, err := r.createBackup(ctx, filepath.Join(r.path, name+".zip"), true)
	if err != nil {
		return record, err
	}
	promoted := false
	defer func() {
		if !promoted && r.check(name+".zip", false) == nil {
			r.dir.Remove(name + ".zip")
		}
	}()
	if r.rotation.writes.Load() != version {
		return record, ErrConflict
	}
	record = Snapshot{ID: id, Space: r.spaceID, Device: r.localDeviceID, Created: meta.CreatedAt, Kind: "cold"}
	if r.generation != nil {
		record.Generation = r.generation.Generation
		record.Kind = "hot"
	} else {
		record.LegacyModules = len(r.definition.modules) > 0
	}
	record.SHA256, err = r.archiveHash(id)
	if err != nil {
		return record, err
	}
	if r.fail != nil {
		if err := r.fail("verify-snapshot"); err != nil {
			return record, err
		}
	}
	if err := r.extractSnapshot(ctx, record, target, true); err != nil {
		return record, err
	}
	if err := ctx.Err(); err != nil {
		return record, err
	}
	encoded, err := json.Marshal(record)
	if err != nil {
		return record, err
	}
	sealed, err := r.nativeSecrets.Protect(ctx, encoded, "reeflat-snapshot:"+id)
	if err != nil {
		return record, err
	}
	if err := r.exclusiveWrite(name+".seal", sealed); err != nil {
		return record, err
	}
	actual, err := r.readSnapshot(id, true)
	if err != nil || actual != record {
		return record, errors.Join(ErrIncompatible, err)
	}
	promoted = true
	return record, nil
}

func (r *Root) rotateSnapshots(ctx context.Context) error {
	_, done := r.UpdateGate.Enter(ctx, false)
	if done == nil {
		return nil
	}
	defer done()
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	version := r.rotation.writes.Load()
	if version == r.rotation.saved {
		return nil
	}
	path, err := os.MkdirTemp("", "reeflat-verify-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(path)
	if r.SpaceJoinPending() || r.syncSwitch.Load() != nil {
		return ErrConflict
	}
	pin, err := r.updatePin(ctx)
	if err != nil {
		return err
	}
	record, err := r.captureSnapshot(ctx, filepath.Join(path, "verified"))
	if err != nil {
		return err
	}
	if pin.ID != "" && pin.ID == r.rotation.releaseID && record.Created > pin.Pinned {
		if err := r.unpinUpdate(); err != nil {
			return err
		}
		pin.ID = ""
	}
	if err := r.trimSnapshots(ctx, record.ID, pin.ID); err != nil {
		return err
	}
	r.rotation.saved = version
	return nil
}

func (r *Root) trimSnapshots(ctx context.Context, newest, pinned string) error {
	list, err := r.verifiedSnapshots(true)
	if err != nil {
		return err
	}
	retained := 0
	if newest != "" {
		retained++
	}
	for _, item := range list {
		if item.Kind != "hot" || item.ID == pinned || item.ID == newest {
			continue
		}
		retained++
		if retained <= snapshotRetention {
			continue
		}
		if err := ctx.Err(); err != nil {
			return err
		}
		name := snapshotPath(item.ID)
		if err := r.dir.Remove(name + ".seal"); err != nil {
			return err
		}
		if err := r.dir.Remove(name + ".zip"); err != nil {
			return err
		}
	}
	return r.synchronizeDirectory(snapshotDirectory)
}

func (r *Root) startSnapshots() {
	if r.generation == nil || r.nativeSecrets == nil {
		return
	}
	if seal, ok := r.readCleanSeal(); !ok || seal.SnapshotPending || seal.SpaceID != r.spaceID || seal.DeviceID != r.localDeviceID {
		r.rotation.writes.Add(1)
	}
	ctx, cancel := context.WithCancel(context.Background())
	r.rotation.cancel = cancel
	r.rotation.stopped = make(chan struct{})
	go func() {
		defer close(r.rotation.stopped)
		ticker := time.NewTicker(snapshotPeriod)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case tick := <-ticker.C:
				if err := r.rotateSnapshots(ctx); err != nil {
					r.rotation.lastFailure.Store(tick.Unix())
				} else {
					r.rotation.lastFailure.Store(0)
				}
			}
		}
	}()
}
