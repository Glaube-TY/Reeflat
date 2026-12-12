package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var ErrSpaceNotEmpty = errors.New("space_not_empty")

const (
	spaceJoinTransfers = "files/.platform/transfers"
	spaceJoinJournal   = spaceJoinTransfers + "/space-join.pending"
	spaceJoinStage     = spaceJoinTransfers + "/space-join-stage"
	spaceJoinPrevious  = spaceJoinTransfers + "/space-join-previous"
)

type spaceJoinPlan struct {
	SpaceID  string
	DeviceID string
	Origin   string
	Binding  SyncBinding
}

func (r *Root) SpaceJoinPending() bool {
	_, err := r.dir.Lstat(spaceJoinJournal)
	return err == nil
}

func (r *Root) CheckEmptyForSpaceJoin(ctx context.Context) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.checkEmptyForSpaceJoinLocked(ctx)
}

func (r *Root) checkEmptyForSpaceJoinLocked(ctx context.Context) error {
	if r.closed.Load() {
		return ErrForbidden
	}
	if r.syncSwitch.Load() != nil {
		return ErrSpaceNotEmpty
	}
	if binding, err := r.readSyncBinding(ctx); err != nil {
		return err
	} else if binding != nil && binding.Role != "client" {
		return ErrSpaceNotEmpty
	}
	if binding, err := readPeerBinding(ctx, r.db["state"], r.spaceID); err != nil {
		return err
	} else if binding != nil {
		return ErrSpaceNotEmpty
	}
	prefs, err := readWorkspacePreferences(ctx, r.db["state"])
	if err != nil {
		return err
	}
	defaultPreferences := prefs.ID != nil && prefs.GlobalThemeKey == "reeflat-default" &&
		prefs.WorkspaceSidebarVisible && prefs.PanelHeadersVisible
	for wire, adapter := range r.sharedRows {
		if wire == "platform:schema-identity" || defaultPreferences && wire == "platform:user-preferences" {
			continue
		}
		rows := adapter.source()
		var parameters []any
		if defaultPreferences && adapter.table == "entity_ownerships" {
			rows += " WHERE entity_id<>? OR data_class<>'platform' OR owner_domain_key<>'platform' OR entity_type_key<>'user-preferences' OR container_entity_id IS NOT NULL OR purged_at IS NOT NULL"
			parameters = append(parameters, *prefs.ID)
		}
		var used bool
		if err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM "+rows+")", parameters...).Scan(&used); err != nil {
			return err
		}
		if used {
			return ErrSpaceNotEmpty
		}
	}
	for store, queries := range map[string][]string{
		"state": {
			"sync_outbox", "hub_sync_log", "sync_entity_clock", "hub_sync_checkpoint WHERE checkpoint_seq>0",
		},
		"runtime": {
			"editor_recovery_drafts", "plugin_dialog_drafts", "plugin_data_write_intents",
			"plugin_file_write_intents", "platform_command_intents", "plugin_file_uploads",
		},
	} {
		for _, query := range queries {
			var used bool
			if err := r.db[store].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM "+query+")").Scan(&used); err != nil {
				return err
			}
			if used {
				return ErrSpaceNotEmpty
			}
		}
	}
	for _, parent := range []string{"files", "plugins", "themes"} {
		entries, err := fs.ReadDir(r.dir.FS(), parent)
		if err != nil {
			return err
		}
		for _, entry := range entries {
			if entry.Name() == ".nosync" && entry.Type().IsRegular() || parent == "files" && entry.Name() == ".platform" && entry.IsDir() {
				continue
			}
			return ErrSpaceNotEmpty
		}
	}
	return nil
}

func (r *Root) spaceJoinScope() string {
	return "space-join:" + r.coreID + ":" + r.spaceID + ":" + r.localDeviceID
}

func (r *Root) validSpaceJoin(plan spaceJoinPlan) bool {
	origin, err := account.NormalizeOrigin(plan.Origin)
	return err == nil && origin == plan.Origin && contract.IsID(plan.SpaceID) && contract.IsID(plan.DeviceID) &&
		plan.SpaceID != plan.DeviceID && plan.SpaceID != r.spaceID && plan.DeviceID != r.localDeviceID &&
		validSyncBinding(plan.Binding) && plan.Binding.Role == "client"
}

func (r *Root) AdoptEmptySpace(ctx context.Context, spaceID, deviceID, origin string, binding SyncBinding) error {
	plan := spaceJoinPlan{spaceID, deviceID, origin, binding}
	if r.recoveryOffline || contract.IsReadOnly(ctx) || r.nativeSecrets == nil || !r.validSpaceJoin(plan) {
		return ErrForbidden
	}
	r.peerWork.Lock()
	defer r.peerWork.Unlock()
	if err := r.lockSharedWrites(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.checkEmptyForSpaceJoinLocked(ctx); err != nil {
		return err
	}
	if _, err := r.dir.Lstat(spaceJoinJournal); !errors.Is(err, os.ErrNotExist) {
		if err != nil {
			return err
		}
		return ErrConflict
	}
	body, err := json.Marshal(plan)
	if err != nil {
		return err
	}
	sealed, err := r.nativeSecrets.Protect(ctx, body, r.spaceJoinScope())
	if err != nil {
		return err
	}
	nonce, err := contract.NewID()
	if err != nil {
		return err
	}
	staged := spaceJoinTransfers + "/space-join-" + nonce
	defer r.dir.Remove(staged)
	if err := r.exclusiveWrite(staged, sealed); err != nil {
		return err
	}
	if err := r.dir.Rename(staged, spaceJoinJournal); err != nil {
		return err
	}
	if err := r.synchronizeDirectory(spaceJoinTransfers); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

func (r *Root) SignSpaceJoinProbe(ctx context.Context, probe syncv1.SpaceJoinProbe, serverKey string) (string, error) {
	if contract.IsReadOnly(ctx) || probe.DeviceID != r.localDeviceID || probe.SpaceID != r.spaceID {
		return "", ErrForbidden
	}
	body, err := probe.SigningBytes(serverKey)
	if err != nil {
		return "", err
	}
	signature, err := r.signSyncBytes(ctx, body)
	return base64.RawURLEncoding.EncodeToString(signature), err
}

func (r *Root) rollbackInterruptedSpaceJoin() error {
	if _, err := r.dir.Lstat(spaceJoinPrevious); errors.Is(err, os.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	if _, err := r.dir.Lstat(spaceJoinJournal); errors.Is(err, os.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	if err := r.check(spaceJoinPrevious, false); err != nil {
		return err
	}
	if _, err := r.dir.Lstat("database"); err == nil {
		if err := r.check(spaceJoinStage, false); err != nil {
			return err
		}
		if err := r.dir.Rename("database", spaceJoinStage+"/database"); err != nil {
			return err
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if err := r.dir.Rename(spaceJoinPrevious, "database"); err != nil {
		return err
	}
	return errors.Join(r.synchronizeDirectory("."), r.synchronizeDirectory(spaceJoinTransfers))
}

func (r *Root) applyPendingSpaceJoin(ctx context.Context, modules ...*ModulePlan) error {
	if _, err := r.dir.Lstat(spaceJoinJournal); errors.Is(err, os.ErrNotExist) {
		if _, err := r.dir.Lstat(spaceJoinPrevious); err == nil {
			return r.cleanSpaceJoin()
		} else if !errors.Is(err, os.ErrNotExist) {
			return err
		}
		return nil
	} else if err != nil {
		return err
	}
	sealed, err := r.read(spaceJoinJournal, 16384)
	if err != nil {
		return err
	}
	if r.nativeSecrets == nil {
		return ErrForbidden
	}
	if r.generation != nil && r.generation.JoinReceipt == digest(sealed) {
		if err := r.removeSpaceJoinJournal(); err != nil {
			return err
		}
		return r.cleanSpaceJoin()
	}
	body, err := r.nativeSecrets.Unprotect(ctx, sealed, r.spaceJoinScope())
	var plan spaceJoinPlan
	if err != nil || contract.Decode(body, &plan) != nil || !r.validSpaceJoin(plan) {
		return errors.Join(ErrIncompatible, err)
	}
	if err := r.CheckEmptyForSpaceJoin(ctx); err != nil {
		if errors.Is(err, ErrSpaceNotEmpty) {
			return r.removeSpaceJoinJournal()
		}
		return err
	}
	saved, err := r.ReadAccountSession(ctx, r.nativeSecrets, plan.Origin)
	if err != nil {
		return err
	}
	if saved.Session == nil || saved.Session.AccountID() != plan.Binding.AccountID {
		return r.removeSpaceJoinJournal()
	}
	if err := r.check(spaceJoinStage, true); err != nil {
		return err
	}
	if err := r.dir.RemoveAll(spaceJoinStage); err != nil {
		return err
	}
	stagePath := filepath.Join(r.path, filepath.FromSlash(spaceJoinStage))
	candidate, err := openRootWithOptions(stagePath, r.nativeSecrets, rootOpenOptions{create: true, identity: &plan, universal: r.generation != nil}, modules...)
	if err != nil {
		return err
	}
	defer candidate.Close()
	if _, err := candidate.StoreAccountSession(ctx, r.nativeSecrets, plan.Origin, "", saved.Session); err != nil {
		return err
	}
	if _, err := candidate.SyncDeviceIdentity(ctx, r.nativeSecrets, plan.DeviceID, true); err != nil {
		return err
	}
	if err := candidate.ConfigureSyncBinding(ctx, plan.Binding); err != nil {
		return err
	}
	if err := r.copySpaceJoinPreferences(ctx, candidate); err != nil {
		return err
	}
	if err := candidate.admitPlatform(); err != nil {
		return err
	}
	if err := candidate.Close(); err != nil {
		return err
	}
	if err := r.synchronizeDirectory(spaceJoinStage + "/database"); err != nil {
		return err
	}
	if err := r.closeSpaceJoinStores(); err != nil {
		return err
	}
	if r.generation != nil {
		if err := r.installJoinedGeneration(candidate, sealed); err != nil {
			if errors.Is(err, ErrUnknown) {
				return err
			}
			return errors.Join(err, r.closeSpaceJoinStores(), r.removeSpaceJoinJournal(), r.cleanSpaceJoin())
		}
		if err := r.removeSpaceJoinJournal(); err != nil {
			return err
		}
		return r.cleanSpaceJoin()
	}
	if err := r.dir.Rename("database", spaceJoinPrevious); err != nil {
		return err
	}
	swap := r.installSpaceJoinStores()
	if swap != nil {
		closeErr := r.closeSpaceJoinStores()
		recovery := r.rollbackInterruptedSpaceJoin()
		if recovery != nil || closeErr != nil {
			return errors.Join(swap, recovery, closeErr)
		}
		if err := r.removeSpaceJoinJournal(); err != nil {
			return errors.Join(swap, err)
		}
		return errors.Join(swap, r.cleanSpaceJoin())
	}
	if err := r.removeSpaceJoinJournal(); err != nil {
		return err
	}
	return r.cleanSpaceJoin()
}

func (r *Root) installSpaceJoinStores() error {
	if err := errors.Join(r.synchronizeDirectory("."), r.synchronizeDirectory(spaceJoinTransfers)); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("before-space-join-promote"); err != nil {
			return err
		}
	}
	if err := r.dir.Rename(spaceJoinStage+"/database", "database"); err != nil {
		return err
	}
	if err := errors.Join(r.synchronizeDirectory("."), r.synchronizeDirectory(spaceJoinStage)); err != nil {
		return err
	}
	if err := r.openJoinedStores(); err != nil {
		return err
	}
	return r.inspectManifest()
}

func (r *Root) installJoinedGeneration(candidate *Root, journal []byte) error {
	previous, err := r.read("reeflat.json", 4096)
	if err != nil {
		return err
	}
	if err := r.chooseGeneration(previous); err != nil {
		return err
	}
	candidate.generation.JoinReceipt = digest(journal)
	next, err := candidate.encodeGeneration()
	if err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("before-space-join-promote"); err != nil {
			return err
		}
	}
	name := candidate.storeDirectory()
	if err := r.dir.Rename(spaceJoinStage+"/"+name, name); err != nil {
		return err
	}
	if err := errors.Join(r.synchronizeDirectory(generationFolder), r.synchronizeDirectory(spaceJoinStage+"/"+generationFolder)); err != nil {
		return err
	}
	r.generation = nil
	if err := r.chooseGeneration(next); err != nil {
		return err
	}
	if err := r.openJoinedStores(); err != nil {
		return err
	}
	return r.publishGeneration(previous, next)
}

func (r *Root) openJoinedStores() error {
	if err := r.pinStores(); err != nil {
		return err
	}
	r.startupAdmission = &startupAdmission{}
	if err := r.inspectDatabases(); err != nil {
		return err
	}
	if err := r.acquireDeviceUse(); err != nil {
		return err
	}
	for _, name := range []string{"core", "state", "index", "runtime"} {
		if err := r.openDatabase(name, false); err != nil {
			return err
		}
	}
	return r.admitPlatformStores()
}

func (r *Root) closeSpaceJoinStores() error {
	var failure error
	for _, store := range r.db {
		failure = errors.Join(failure, store.Close())
	}
	r.db = make(map[string]*sql.DB)
	if r.databasePin != nil {
		failure = errors.Join(failure, r.databasePin.close())
		r.databasePin = nil
	}
	if r.deviceUse != nil {
		failure = errors.Join(failure, r.deviceUse.Close())
		r.deviceUse = nil
	}
	return failure
}

func (r *Root) removeSpaceJoinJournal() error {
	if err := r.dir.Remove(spaceJoinJournal); err != nil {
		return err
	}
	return r.synchronizeDirectory(spaceJoinTransfers)
}

func (r *Root) cleanSpaceJoin() error {
	for _, path := range []string{spaceJoinStage, spaceJoinPrevious} {
		if err := r.check(path, true); err != nil {
			return err
		}
		if err := r.dir.RemoveAll(path); err != nil {
			return err
		}
	}
	return r.synchronizeDirectory(spaceJoinTransfers)
}

func (r *Root) copySpaceJoinPreferences(ctx context.Context, candidate *Root) error {
	rows, err := r.db["core"].QueryContext(ctx, "SELECT setting_key,value_json,updated_at FROM app_settings WHERE scope=? AND setting_key IN ('icon-pack','mobile-navigation','sidebar-widths')", "device:"+r.localDeviceID)
	if err != nil {
		return err
	}
	defer rows.Close()
	for rows.Next() {
		var key, value string
		var updated int64
		if err := rows.Scan(&key, &value, &updated); err != nil {
			return err
		}
		if _, err := candidate.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)", "device:"+candidate.localDeviceID, key, value, updated); err != nil {
			return err
		}
	}
	return rows.Err()
}
