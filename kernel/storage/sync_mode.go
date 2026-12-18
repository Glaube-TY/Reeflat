package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const syncSwitchKey = "sync-mode-switch"

var ErrSyncSwitchPending = errors.New("sync_switch_pending")
var ErrSyncSwitchUnsettled = errors.New("sync_switch_unsettled")

type SyncSwitchReview struct {
	Mode      string `json:"mode"`
	Epoch     string `json:"epoch"`
	Pending   int    `json:"pending"`
	Unknown   int    `json:"unknown"`
	Conflicts int    `json:"conflicts"`
	Drafts    int    `json:"drafts"`
}

type SyncSwitchPlan struct {
	ID             string                 `json:"id"`
	Target         string                 `json:"target"`
	Stage          string                 `json:"stage"`
	Review         SyncSwitchReview       `json:"review"`
	Hub            *SyncBinding           `json:"hub,omitempty"`
	HubPreferences *HubHostPreferences    `json:"hubPreferences,omitempty"`
	HubPublicKey   string                 `json:"hubPublicKey,omitempty"`
	HubPlatform    string                 `json:"hubPlatform,omitempty"`
	Trust          *syncpeer.Trust        `json:"trust,omitempty"`
	Member         *syncpeer.SignedMember `json:"member,omitempty"`
	Proof          syncpeer.OfflineProof  `json:"proof,omitempty"`
	Settings       json.RawMessage        `json:"settings"`
	SealPending    bool                   `json:"sealPending"`
}

func (r *Root) syncDeviceScope() string { return "device:" + r.localDeviceID }

func (r *Root) loadSyncSwitch(ctx context.Context) error {
	var fenced bool
	if err := r.db["core"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key='sync-mode-generation')", r.syncDeviceScope()).Scan(&fenced); err != nil {
		return err
	}
	r.syncModeChanged.Store(fenced)
	var raw string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", r.syncDeviceScope(), syncSwitchKey).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil
	}
	if err != nil {
		return err
	}
	var plan SyncSwitchPlan
	if len(raw) > 65536 || contract.Decode([]byte(raw), &plan) != nil || !plan.valid() ||
		plan.Stage != "sealed" && plan.Stage != "prepared" {
		return ErrIncompatible
	}
	r.syncSwitch.Store(&plan)
	return nil
}

func (r *Root) guardSyncEpoch(ctx context.Context, epoch string) error {
	if r.recoveryOffline {
		return ErrForbidden
	}
	if r.syncSwitch.Load() != nil {
		return ErrSyncSwitchPending
	}
	if !r.syncModeChanged.Load() {
		return nil
	}
	binding, err := r.readSyncBinding(ctx)
	if err != nil {
		return err
	}
	if binding == nil || binding.Epoch != epoch {
		return &syncv1.ProtocolError{Status: 409, Code: "epoch_mismatch"}
	}
	return nil
}

func (plan SyncSwitchPlan) valid() bool {
	if !contract.IsID(plan.ID) || !json.Valid(plan.Settings) {
		return false
	}
	switch plan.Target {
	case "none":
		return plan.Hub == nil && plan.Trust == nil && plan.Member == nil
	case "hub":
		public, err := base64.RawURLEncoding.Strict().DecodeString(plan.HubPublicKey)
		return err == nil && len(public) == 32 && plan.Trust == nil && plan.Member == nil && plan.Hub != nil && plan.Hub.Role == "hub" && plan.Hub.Epoch == plan.ID && validSyncBinding(*plan.Hub)
	case "hub-client":
		return plan.Review.Mode == "hub" && contract.IsID(plan.Review.Epoch) && plan.Hub != nil && plan.Hub.Role == "client" &&
			!plan.Hub.Paused && validSyncBinding(*plan.Hub) && plan.HubPreferences == nil && plan.Trust == nil && plan.Member == nil
	case "s3":
		return plan.Hub == nil && plan.Trust != nil && plan.Member != nil && plan.Trust.ModeEpoch == plan.ID && plan.Trust.IsAdministrator(*plan.Member)
	}
	return false
}

func (r *Root) ActiveSyncSwitch() (string, string) {
	if plan := r.syncSwitch.Load(); plan != nil {
		return plan.Target, plan.Stage
	}
	return "", ""
}

func (r *Root) SyncSwitchReview(ctx context.Context) (SyncSwitchReview, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.syncSwitchReview(ctx)
}

func (r *Root) syncSwitchReview(ctx context.Context) (SyncSwitchReview, error) {
	review := SyncSwitchReview{Mode: "none"}
	binding, err := r.readSyncBinding(ctx)
	if err != nil {
		return review, err
	}
	peer, err := readPeerBinding(ctx, r.db["state"], r.spaceID)
	if err != nil {
		return review, err
	}
	state, runtime := r.db["state"], r.db["runtime"]
	if binding != nil {
		review.Mode, review.Epoch = "hub", binding.Epoch
		if err := state.QueryRowContext(ctx, "SELECT count(*) FILTER (WHERE status IN ('queued','blocked')),count(*) FILTER (WHERE status='sent') FROM sync_outbox WHERE epoch=?", binding.Epoch).Scan(&review.Pending, &review.Unknown); err != nil {
			return review, err
		}
		if err := state.QueryRowContext(ctx, "SELECT count(*) FROM sync_cursor WHERE epoch=? AND (pending_entry IS NOT NULL OR held_entries IS NOT NULL AND CAST(held_entries AS TEXT) NOT IN ('[]','null'))", binding.Epoch).Scan(&review.Conflicts); err != nil {
			return review, err
		}
		var unpublished, conflicts int
		if err := state.QueryRowContext(ctx, "SELECT (SELECT count(*) FROM hub_sync_log WHERE published=0),(SELECT count(*) FROM sync_entity_clock WHERE json_array_length(CAST(conflicts AS TEXT))>0)").Scan(&unpublished, &conflicts); err != nil {
			return review, err
		}
		review.Unknown += unpublished
		review.Conflicts += conflicts
	}
	if peer != nil {
		review.Mode, review.Epoch = "peer", peer.Trust.ModeEpoch
		query := `SELECT count(*) FILTER (WHERE type IN (?,?)),
			count(*) FILTER (WHERE type='publication' OR type GLOB 'batch:*' AND CAST(entity_id AS INTEGER)>COALESCE(
				(SELECT CAST(json_extract(h.body,'$.sequence') AS INTEGER) FROM hub_sync_checkpoint h WHERE h.checkpoint_seq=0 AND h.domain=p.domain AND h.type='head' AND h.entity_id=substr(p.type,7)),0)),
			count(*) FILTER (WHERE type='waiting' OR type='decision' AND json_extract(body,'$.state')='needs_attention' OR type='head' AND json_extract(body,'$.paused')=1)
			FROM hub_sync_checkpoint p WHERE checkpoint_seq=0 AND domain=?`
		if err := state.QueryRowContext(ctx, query, peer.draftKind(), "outbox:"+peer.Local.StreamID, "peer:"+peer.Trust.ModeEpoch).Scan(&review.Pending, &review.Unknown, &review.Conflicts); err != nil {
			return review, err
		}
		if !peer.Trust.Current() {
			review.Unknown++
		}
	}
	var localUnknown int
	if err := runtime.QueryRowContext(ctx, "SELECT (SELECT count(*) FROM editor_recovery_drafts)+(SELECT count(*) FROM plugin_dialog_drafts WHERE phase='waiting'),(SELECT count(*) FROM plugin_data_write_intents WHERE outcome='unknown')+(SELECT count(*) FROM plugin_file_write_intents)+(SELECT count(*) FROM plugin_dialog_drafts WHERE phase IN ('submitting','unknown'))+(SELECT count(*) FROM platform_command_intents)").Scan(&review.Drafts, &localUnknown); err != nil {
		return review, err
	}
	review.Unknown += localUnknown
	return review, nil
}

func (r *Root) saveSyncSwitch(ctx context.Context, plan SyncSwitchPlan) error {
	raw, err := json.Marshal(plan)
	if err != nil || len(raw) > 65536 {
		return ErrBodyTooLarge
	}
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", r.syncDeviceScope(), syncSwitchKey, string(raw), time.Now().Unix())
	if err == nil {
		r.syncSwitch.Store(&plan)
	}
	return err
}

func (r *Root) SealSyncSwitch(ctx context.Context, plan SyncSwitchPlan) error {
	if r.recoveryOffline {
		return ErrForbidden
	}
	if contract.IsReadOnly(ctx) || !plan.valid() {
		return ErrForbidden
	}
	r.peerWork.Lock()
	defer r.peerWork.Unlock()
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.syncSwitch.Load() != nil {
		return ErrSyncSwitchPending
	}
	review, err := r.syncSwitchReview(ctx)
	if err != nil {
		return err
	}
	if review != plan.Review {
		return ErrConflict
	}
	if review.Unknown > 0 || review.Conflicts > 0 || review.Pending > 0 && !plan.SealPending {
		return ErrSyncSwitchUnsettled
	}
	if plan.Target == "hub-client" {
		current, err := r.readSyncBinding(ctx)
		if err != nil {
			return err
		}
		if current == nil || current.Role != "client" || current.AccountID != plan.Hub.AccountID ||
			current.Epoch == plan.Hub.Epoch && current.ServerKey == plan.Hub.ServerKey {
			return ErrConflict
		}
	}
	if plan.Member != nil && (plan.Member.DeviceID != r.localDeviceID || plan.Trust.SpaceID != r.spaceID || r.withEntitlementAuthority(*plan.Trust).Offline(r.localDeviceID, plan.Proof, time.Now()) != nil) {
		return ErrForbidden
	}
	plan.Stage = "sealed"
	return r.saveSyncSwitch(ctx, plan)
}

func (r *Root) PrepareSyncSwitch(ctx context.Context) error {
	plan := r.syncSwitch.Load()
	if plan == nil || contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	r.peerWork.Lock()
	defer r.peerWork.Unlock()
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if current := r.syncSwitch.Load(); current != plan {
		return ErrConflict
	}
	if plan.Stage == "prepared" {
		return nil
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	scope := "sealed:" + plan.ID
	if plan.Target == "hub-client" {
		if _, err := tx.ExecContext(ctx, `INSERT OR IGNORE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body)
			SELECT 0,?,'hub-cursor',epoch,json_object('after',last_applied_seq,'latest',latest_seq,'visible',visible_seq,'floor',floor_seq,
				'confirmedAt',last_confirmed_at,'hlcMs',hlc_ms,'hlcLogical',hlc_logical)
			FROM sync_cursor WHERE space_id=? AND epoch=?`, scope, r.spaceID, plan.Review.Epoch); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, plan.Review.Epoch); err != nil {
			return err
		}
	}
	if err := peerPut(ctx, tx, scope, "switch", "review", plan.Review); err != nil {
		return err
	}
	if hub, err := r.readSyncBinding(ctx); err != nil {
		return err
	} else if hub != nil {
		if err := peerPut(ctx, tx, scope, "switch", "hub", hub); err != nil {
			return err
		}
	}
	if peer, err := readPeerBinding(ctx, tx, r.spaceID); err != nil {
		return err
	} else if peer != nil {
		if !peer.Trust.Current() {
			return ErrSyncSwitchUnsettled
		}
		if err := peerPut(ctx, tx, scope, "switch", "peer", peer); err != nil {
			return err
		}
		if err := peerRemove(ctx, tx, peerBindingDomain, "space", r.spaceID); err != nil {
			return err
		}
	}
	for _, archive := range []struct{ copy, remove string }{
		{"SELECT 0,?,'hub-checkpoint',printf('%d:%s:%s:%s',checkpoint_seq,domain,type,entity_id),body FROM hub_sync_checkpoint WHERE checkpoint_seq>0", "DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq>0"},
		{"SELECT 0,?,'hub-log',CAST(server_seq AS TEXT),body FROM hub_sync_log", "DELETE FROM hub_sync_log"},
		{"SELECT 0,?,'hub-receipt',writer_id||':'||request_id,json_object('digest',body_sha256,'receipt',json(CAST(result AS TEXT)),'sequence',server_seq) FROM hub_sync_receipts", "DELETE FROM hub_sync_receipts"},
		{"SELECT 0,?,'hub-outbox',request_id,json_object('digest',body_sha256,'status',status,'batch',json(CAST(body AS TEXT)),'sequence',server_seq) FROM sync_outbox", "DELETE FROM sync_outbox"},
	} {
		if _, err := tx.ExecContext(ctx, "INSERT OR IGNORE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) "+archive.copy, scope); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, archive.remove); err != nil {
			return err
		}
	}
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	next := *plan
	next.Stage = "prepared"
	return r.saveSyncSwitch(ctx, next)
}

func (r *Root) signModeBaseline(ctx context.Context, tx *sql.Tx, epoch, digest string) error {
	record := struct {
		Space     string `json:"space"`
		Epoch     string `json:"epoch"`
		Writer    string `json:"writer"`
		Digest    string `json:"digest"`
		Signature []byte `json:"signature,omitempty"`
	}{Space: r.spaceID, Epoch: epoch, Writer: r.localDeviceID, Digest: digest}
	wire, err := json.Marshal(record)
	if err != nil {
		return err
	}
	record.Signature, err = r.signSyncBytes(ctx, wire)
	if err != nil {
		return err
	}
	return peerPut(ctx, tx, "sealed:"+epoch, "switch", "baseline", record)
}

func (r *Root) signHubModeBaseline(ctx context.Context, tx *sql.Tx, epoch string) error {
	rows, err := tx.QueryContext(ctx, "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=1 ORDER BY domain,type,entity_id")
	if err != nil {
		return err
	}
	defer rows.Close()
	hash := sha256.New()
	for rows.Next() {
		var raw []byte
		if err := rows.Scan(&raw); err != nil {
			return err
		}
		hash.Write(raw)
		io.WriteString(hash, "\n")
	}
	if err := rows.Err(); err != nil {
		return err
	}
	return r.signModeBaseline(ctx, tx, epoch, hex.EncodeToString(hash.Sum(nil)))
}

func (r *Root) ActivateSyncSwitch(ctx context.Context) error {
	plan := r.syncSwitch.Load()
	if plan == nil || plan.Stage != "prepared" || contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	r.peerWork.Lock()
	defer r.peerWork.Unlock()
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if current := r.syncSwitch.Load(); current != plan {
		return ErrConflict
	}
	if plan.Trust != nil {
		if err := r.withEntitlementAuthority(*plan.Trust).Offline(r.localDeviceID, plan.Proof, time.Now()); err != nil {
			return err
		}
	}
	state, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer state.Rollback()
	if err := r.guardState(ctx, state); err != nil {
		return err
	}
	if plan.Target != "none" {
		epoch := plan.ID
		if plan.Target == "hub-client" {
			epoch = plan.Hub.Epoch
		}
		if _, err := state.ExecContext(ctx, "DELETE FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch); err != nil {
			return err
		}
		if _, err := state.ExecContext(ctx, "INSERT INTO sync_cursor(space_id,epoch) VALUES(?,?)", r.spaceID, epoch); err != nil {
			return err
		}
	}
	if plan.Member != nil {
		peer := &PeerSync{root: r, binding: peerBinding{Trust: r.withEntitlementAuthority(*plan.Trust), Local: *plan.Member}}
		if err := r.seedPeerMode(ctx, state, peer, plan.Proof); err != nil {
			return err
		}
	}
	if plan.Target == "hub" {
		if _, err := state.ExecContext(ctx, "DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq>0"); err != nil {
			return err
		}
		if err := r.seedSyncCheckpoint(ctx, state, plan.ID); err != nil {
			return err
		}
		if err := r.signHubModeBaseline(ctx, state, plan.ID); err != nil {
			return err
		}
	}
	if err := r.commitSharedState(state); err != nil {
		return err
	}
	core, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer core.Rollback()
	scope := r.syncDeviceScope()
	if _, err := core.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'", scope); err != nil {
		return err
	}
	if plan.Hub != nil {
		raw, err := json.Marshal(plan.Hub)
		if err != nil {
			return err
		}
		if _, err := core.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'sync-v1-binding',?,?)", scope, string(raw), time.Now().Unix()); err != nil {
			return err
		}
	}
	if plan.Target == "hub" {
		member, err := json.Marshal(syncMemberRecord{PublicKey: plan.HubPublicKey, Generation: plan.ID, Platform: plan.HubPlatform})
		if err != nil {
			return err
		}
		if _, err := core.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "sync-v1-members:"+plan.ID, r.localDeviceID, string(member), time.Now().Unix()); err != nil {
			return err
		}
	}
	if plan.HubPreferences != nil {
		raw, err := json.Marshal(plan.HubPreferences)
		if err != nil {
			return err
		}
		if _, err := core.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'service-tls-identity',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, string(raw), time.Now().Unix()); err != nil {
			return err
		}
	}
	if _, err := core.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'s3-relay',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, string(plan.Settings), time.Now().Unix()); err != nil {
		return err
	}
	if _, err := core.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key=?", scope, syncSwitchKey); err != nil {
		return err
	}
	generation, err := json.Marshal(plan.ID)
	if err != nil {
		return err
	}
	if _, err := core.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'sync-mode-generation',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, string(generation), time.Now().Unix()); err != nil {
		return err
	}
	if err := core.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	r.syncModeChanged.Store(true)
	r.syncSwitch.Store(nil)
	return nil
}
