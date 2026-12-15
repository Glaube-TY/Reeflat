package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SharedSettingResolution struct {
	Heads       []string `json:"heads"`
	Fingerprint string   `json:"fingerprint"`
}

type SharedSettingBranch struct {
	Head      string          `json:"head"`
	WriterID  string          `json:"writerId"`
	RequestID string          `json:"requestId"`
	Value     json.RawMessage `json:"value"`
}

type SharedSettingConflict struct {
	SharedSettingResolution
	Branches []SharedSettingBranch `json:"branches"`
}

type mobileHomeBasis struct{}

func mobileHomeFingerprint(heads []string) string {
	return digest([]byte("mobile-home\x00" + strings.Join(heads, "\x00")))
}

func (resolution SharedSettingResolution) valid(state string) bool {
	if len(resolution.Heads) < 2 || resolution.Fingerprint != state || mobileHomeFingerprint(resolution.Heads) != state {
		return false
	}
	for index, head := range resolution.Heads {
		if !syncv1.ValidDigest(head) || index > 0 && head <= resolution.Heads[index-1] {
			return false
		}
	}
	return true
}

func mobileHomeDependency(fileID string) string {
	return "platform:managed-file/" + fileID
}

func (control fileControl) isMobileHome() bool {
	return control.ModuleKey == "platform" && strings.EqualFold(control.RelativePath, mobileHomePath)
}

func mobileHomeFileID(unit syncv1.Unit) string {
	if unit.Rule == "platform" {
		for _, change := range unit.Changes {
			var path string
			if change.Wire() == "platform:managed-file" && json.Unmarshal(change.Fields["path"].Value, &path) == nil && path == mobileHomePath {
				return change.ID
			}
		}
	}
	return ""
}

func mobileHomeParents(dep syncv1.Dependency) []string {
	if dep.Head == "" {
		return nil
	}
	return append([]string{dep.Head}, dep.Readers...)
}

func mobileHomeDependencies(unit syncv1.Unit, fileID string) []string {
	for _, dep := range unit.Transaction.Dependencies {
		if dep.Key == mobileHomeDependency(fileID) {
			return mobileHomeParents(dep)
		}
	}
	return nil
}

func mobileHomeHeads(ctx context.Context, db stateReader, epoch, fileID string) ([]string, error) {
	var head dependencyHead
	if _, err := graphValue(ctx, db, headName(epoch, mobileHomeDependency(fileID)), &head); err != nil {
		return nil, err
	}
	return mobileHomeParents(syncv1.Dependency{Head: head.Writer, Readers: head.Readers}), nil
}

func (r *Root) mobileHomeWriteContext(ctx context.Context, control fileControl, change SharedSettingChange) (context.Context, error) {
	snapshot, err := r.mobileHomeSnapshot(ctx, control)
	if err != nil {
		return ctx, err
	}
	if snapshot.State != change.State || (snapshot.Conflict == nil) != (change.Resolution == nil) ||
		change.Resolution != nil && !slices.Equal(snapshot.Conflict.Heads, change.Resolution.Heads) {
		return ctx, ErrConflict
	}
	if snapshot.Conflict != nil {
		for _, branch := range snapshot.Conflict.Branches {
			if branch.RequestID == change.RequestID {
				return ctx, ErrConflict
			}
		}
	}
	return context.WithValue(ctx, mobileHomeBasis{}, snapshot.State), nil
}

func (r *Root) mobileHomeSnapshot(ctx context.Context, control fileControl) (SharedSetting, error) {
	snapshot, err := r.sharedSettingValue(control)
	if err != nil || validateMobileHome(snapshot.Value) != nil {
		return SharedSetting{}, errors.Join(ErrIncompatible, err)
	}
	snapshot.FileID = control.FileID
	binding, err := r.readSyncBinding(ctx)
	if err != nil {
		return SharedSetting{}, err
	}
	space, epoch := r.spaceID, ""
	db := r.db["state"]
	if binding != nil {
		epoch = binding.Epoch
	} else if peer, err := readPeerBinding(ctx, db, r.spaceID); err != nil {
		return SharedSetting{}, err
	} else if peer != nil {
		epoch, space = peer.Trust.ModeEpoch, peer.Trust.SpaceID
	}
	if epoch == "" {
		return snapshot, nil
	}
	heads, err := mobileHomeHeads(ctx, db, epoch, control.FileID)
	if err != nil || len(heads) < 2 {
		return snapshot, err
	}
	snapshot.State = mobileHomeFingerprint(heads)
	conflict := &SharedSettingConflict{SharedSettingResolution: SharedSettingResolution{Heads: heads, Fingerprint: snapshot.State}}
	divergent := false
	for _, head := range heads {
		unit, err := r.mobileHomeTransaction(ctx, db, space, epoch, control.FileID, head)
		if err != nil {
			return SharedSetting{}, err
		}
		candidate, err := r.mobileHomeCandidate(unit, control.FileID)
		if err != nil {
			return SharedSetting{}, err
		}
		if len(conflict.Branches) > 0 && !bytes.Equal(conflict.Branches[0].Value, candidate.value) {
			divergent = true
		}
		conflict.Branches = append(conflict.Branches, SharedSettingBranch{Head: head, WriterID: unit.Transaction.WriterID, RequestID: unit.Transaction.RequestID, Value: candidate.value})
	}
	if !divergent {
		snapshot.Value = conflict.Branches[0].Value
		return snapshot, nil
	}
	snapshot.Conflict = conflict
	snapshot.Value, err = r.mobileHomeCommonValue(ctx, space, epoch, control.FileID, heads)
	return snapshot, err
}

func (r *Root) mobileHomeTransaction(ctx context.Context, db stateReader, space, epoch, fileID, id string) (syncv1.Unit, error) {
	var record transactionRecord
	found, err := graphValue(ctx, db, "v2tx:"+id, &record)
	unit := record.Unit
	t := unit.Transaction
	if err != nil || !found || t == nil || t.ID != id || record.State != "applied" && record.State != "conflict" ||
		mobileHomeFileID(unit) != fileID || r.verifyTransaction(ctx, space, epoch, t.WriterID, t.RequestID, unit) != nil {
		return syncv1.Unit{}, errors.Join(ErrIncompatible, err)
	}
	return unit, nil
}

func (r *Root) mobileHomeCommonValue(ctx context.Context, space, epoch, fileID string, heads []string) (json.RawMessage, error) {
	db := r.db["state"]
	paths := make([]map[string]bool, len(heads))
	counts := map[string]int{}
	search := make([][]string, len(heads))
	checkpoint := ""
	for index, head := range heads {
		paths[index] = map[string]bool{}
		search[index] = []string{head}
	}
	for {
		progress := false
		for index, queue := range search {
			search[index] = nil
			for _, id := range queue {
				if paths[index][id] {
					continue
				}
				progress = true
				paths[index][id] = true
				counts[id]++
				unit, err := r.mobileHomeTransaction(ctx, db, space, epoch, fileID, id)
				if err != nil {
					return nil, err
				}
				if counts[id] == len(heads) {
					common, err := r.mobileHomeCandidate(unit, fileID)
					return common.value, err
				}
				parents := mobileHomeDependencies(unit, fileID)
				if len(parents) == 0 {
					root, err := r.mobileHomeCandidate(unit, fileID)
					if err != nil {
						return nil, err
					}
					if root.previous != nil {
						if checkpoint != "" && checkpoint != *root.previous {
							return nil, ErrIncompatible
						}
						checkpoint = *root.previous
					}
				}
				search[index] = append(search[index], parents...)
			}
		}
		if !progress {
			break
		}
	}
	initial, err := r.managedFileRecord(ctx, db, "platform", "f.file_id=? AND v.version_id=?", fileID, checkpoint)
	if err != nil {
		return nil, err
	}
	value, err := r.sharedSettingValue(initial.control)
	if err != nil || validateMobileHome(value.Value) != nil {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return value.Value, nil
}

func (r *Root) receiveMobileHome(ctx context.Context, tx *sql.Tx, record transactionRecord, fileID string) (string, error) {
	unit := record.Unit
	t := unit.Transaction
	batch := syncv1.Batch{Epoch: t.Epoch, RequestID: t.RequestID, Units: []syncv1.Unit{unit}}
	if len(t.Dependencies) != len(unit.Changes) || batch.Validate() != nil {
		return "", ErrForbidden
	}
	ready := true
	for _, dep := range t.Dependencies {
		if !dep.Write || dep.Key != mobileHomeDependency(fileID) && (dep.Head != "" || len(dep.Readers) != 0) ||
			dep.Head == "" && len(dep.Readers) != 0 {
			return "", ErrForbidden
		}
		parents := mobileHomeParents(dep)
		for index, id := range parents {
			if index > 0 && id <= parents[index-1] {
				return "", ErrForbidden
			}
			var parent transactionRecord
			found, err := graphValue(ctx, tx, "v2tx:"+id, &parent)
			if err != nil {
				return "", err
			}
			if !found || parent.State == "waiting" {
				ready = false
				continue
			}
			if parent.Unit.Transaction == nil || parent.Unit.Transaction.Epoch != t.Epoch || parent.Unit.Transaction.RequestID == t.RequestID || mobileHomeFileID(parent.Unit) != fileID ||
				parent.State != "applied" && parent.State != "conflict" {
				return "", ErrForbidden
			}
		}
	}
	if err := saveGraphValue(ctx, tx, "v2tx:"+t.ID, record); err != nil {
		return "", err
	}
	if !ready {
		return "waiting", nil
	}
	return "ready", nil
}

func saveMobileHomeHeads(ctx context.Context, tx *sql.Tx, incoming transactionRecord, fileID string, heads []string, conflict bool) error {
	t := incoming.Unit.Transaction
	previous := mobileHomeDependencies(incoming.Unit, fileID)
	for _, id := range append(previous, heads...) {
		var record transactionRecord
		if id == t.ID {
			record = incoming
		} else {
			found, err := graphValue(ctx, tx, "v2tx:"+id, &record)
			if err != nil || !found {
				return errors.Join(ErrIncompatible, err)
			}
		}
		record.State, record.Branches = "applied", nil
		if conflict && slices.Contains(heads, id) {
			record.State = "conflict"
			record.Branches = slices.DeleteFunc(slices.Clone(heads), func(other string) bool { return other == id })
		}
		if err := saveGraphValue(ctx, tx, "v2tx:"+id, record); err != nil {
			return err
		}
	}
	return saveGraphValue(ctx, tx, headName(t.Epoch, mobileHomeDependency(fileID)), dependencyHead{Writer: heads[0], Readers: heads[1:]})
}
