package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncMemberRecord struct {
	PublicKey   string `json:"publicKey"`
	Generation  string `json:"generation"`
	Platform    string `json:"platform,omitempty"`
	DisplayName string `json:"displayName,omitempty"`
	Revoked     bool   `json:"revoked"`
}

func (r *Root) readSyncMember(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, epoch, device string) (syncMemberRecord, error) {
	var body string
	err := db.QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", "sync-v1-members:"+epoch, device).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return syncMemberRecord{}, ErrNotFound
	}
	if err != nil {
		return syncMemberRecord{}, err
	}
	var record syncMemberRecord
	if contract.Decode([]byte(body), &record) != nil || !contract.IsID(record.Generation) {
		return syncMemberRecord{}, ErrIncompatible
	}
	return record, nil
}

func (r *Root) SyncMember(ctx context.Context, device string) (syncv1.Member, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return syncv1.Member{}, err
	}
	if binding == nil || binding.Role != "hub" || !contract.IsID(device) {
		return syncv1.Member{}, ErrForbidden
	}
	record, err := r.readSyncMember(ctx, r.db["core"], binding.Epoch, device)
	if errors.Is(err, ErrNotFound) {
		return syncv1.Member{}, errors.Join(ErrNotFound, syncv1.ErrMemberUnapproved)
	}
	if err != nil {
		return syncv1.Member{}, err
	}
	if record.Revoked {
		return syncv1.Member{}, errors.Join(ErrForbidden, syncv1.ErrMemberRevoked)
	}
	key, err := base64.RawURLEncoding.Strict().DecodeString(record.PublicKey)
	if err != nil || len(key) != ed25519.PublicKeySize {
		return syncv1.Member{}, ErrIncompatible
	}
	return syncv1.Member{PublicKey: key, Generation: record.Generation, Platform: record.Platform}, nil
}

type SyncMemberView struct {
	DeviceID    string `json:"deviceId"`
	Generation  string `json:"generation"`
	Current     bool   `json:"current"`
	Platform    string `json:"platform"`
	DisplayName string `json:"displayName,omitempty"`
	Revoked     bool   `json:"revoked"`
}

func (r *Root) SyncMembers(ctx context.Context, epoch string) ([]SyncMemberView, error) {
	rows, err := r.db["core"].QueryContext(ctx, "SELECT setting_key,value_json FROM app_settings WHERE scope=? ORDER BY setting_key LIMIT 129", "sync-v1-members:"+epoch)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	members := []SyncMemberView{}
	for rows.Next() {
		var id, raw string
		var record syncMemberRecord
		if err := rows.Scan(&id, &raw); err != nil {
			return nil, err
		}
		if !contract.IsID(id) || contract.Decode([]byte(raw), &record) != nil || !contract.IsID(record.Generation) || len(members) >= 128 {
			return nil, ErrIncompatible
		}
		members = append(members, SyncMemberView{DeviceID: id, Generation: record.Generation, Current: id == r.localDeviceID, Platform: record.Platform, DisplayName: record.DisplayName, Revoked: record.Revoked})
	}
	return members, rows.Err()
}

func (r *Root) RenameSyncMember(ctx context.Context, epoch, device, name string) error {
	if contract.IsReadOnly(ctx) || !contract.IsID(epoch) || !contract.IsID(device) {
		return ErrForbidden
	}
	name = strings.TrimSpace(name)
	if !utf8.ValidString(name) || utf8.RuneCountInString(name) > 64 || strings.IndexFunc(name, unicode.IsControl) >= 0 {
		return errors.New("invalid_argument")
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return err
	}
	if binding == nil || binding.Role != "hub" || binding.Epoch != epoch {
		return ErrForbidden
	}
	result, err := r.db["core"].ExecContext(ctx, "UPDATE app_settings SET value_json=json_set(value_json,'$.displayName',?),updated_at=? WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.revoked')=0", name, time.Now().Unix(), "sync-v1-members:"+epoch, device)
	if err != nil {
		return err
	}
	updated, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if updated != 1 {
		return ErrNotFound
	}
	return nil
}

func (r *Root) RecordSyncMemberPlatform(ctx context.Context, epoch, device, generation, platform string) error {
	_, err := r.db["core"].ExecContext(ctx, "UPDATE app_settings SET value_json=json_set(value_json,'$.platform',?),updated_at=? WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.generation')=?", platform, time.Now().Unix(), "sync-v1-members:"+epoch, device, generation)
	return err
}

func (r *Root) AdmitSyncMember(ctx context.Context, epoch, device string, candidate syncv1.ApprovalCandidate) (syncv1.Member, error) {
	if !contract.IsID(epoch) {
		return syncv1.Member{}, ErrForbidden
	}
	record, err := r.setSyncMember(ctx, device, candidate, false, epoch, "")
	if err != nil {
		return syncv1.Member{}, err
	}
	publicKey, err := base64.RawURLEncoding.Strict().DecodeString(record.PublicKey)
	if err != nil || len(publicKey) != ed25519.PublicKeySize {
		return syncv1.Member{}, ErrIncompatible
	}
	return syncv1.Member{PublicKey: publicKey, Generation: record.Generation, Platform: record.Platform}, nil
}

func (r *Root) SetSyncMember(ctx context.Context, device string, candidate syncv1.ApprovalCandidate, revoke bool) error {
	_, err := r.setSyncMember(ctx, device, candidate, revoke, "", "")
	return err
}

func (r *Root) ReapproveSyncMember(ctx context.Context, epoch, device, generation string) error {
	if !contract.IsID(epoch) || !contract.IsID(generation) || device == r.localDeviceID {
		return ErrForbidden
	}
	_, err := r.setSyncMember(ctx, device, syncv1.ApprovalCandidate{}, false, epoch, generation)
	return err
}

func (r *Root) setSyncMember(ctx context.Context, device string, candidate syncv1.ApprovalCandidate, revoke bool, expectedEpoch, expectedGeneration string) (syncMemberRecord, error) {
	if contract.IsReadOnly(ctx) || !contract.IsID(device) || device == r.localDeviceID && revoke {
		return syncMemberRecord{}, ErrForbidden
	}
	if !revoke && expectedGeneration == "" {
		key, err := base64.RawURLEncoding.Strict().DecodeString(candidate.PublicKey)
		if err != nil || len(key) != ed25519.PublicKeySize || candidate.Platform != "" && !contract.PluginKey(candidate.Platform) {
			return syncMemberRecord{}, ErrForbidden
		}
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return syncMemberRecord{}, err
	}
	if binding == nil || binding.Role != "hub" {
		return syncMemberRecord{}, errors.Join(ErrForbidden, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"})
	}
	if expectedEpoch != "" && binding.Epoch != expectedEpoch {
		return syncMemberRecord{}, errors.Join(ErrConflict, &syncv1.ProtocolError{Status: 409, Code: "epoch_mismatch"})
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return syncMemberRecord{}, err
	}
	defer tx.Rollback()
	scope := "sync-v1-members:" + binding.Epoch
	previous, err := r.readSyncMember(ctx, tx, binding.Epoch, device)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return syncMemberRecord{}, err
	}
	switch {
	case expectedGeneration != "":
		if err != nil || !previous.Revoked || previous.Generation != expectedGeneration {
			return syncMemberRecord{}, ErrConflict
		}
		key, err := base64.RawURLEncoding.Strict().DecodeString(previous.PublicKey)
		if err != nil || len(key) != ed25519.PublicKeySize {
			return syncMemberRecord{}, ErrIncompatible
		}
		candidate = syncv1.ApprovalCandidate{PublicKey: previous.PublicKey, Platform: previous.Platform}
	case revoke:
		if err != nil || previous.Revoked {
			return previous, err
		}
		candidate = syncv1.ApprovalCandidate{PublicKey: previous.PublicKey, Platform: previous.Platform}
	case err == nil:
		if previous.Revoked {
			return syncMemberRecord{}, errors.Join(ErrForbidden, syncv1.ErrMemberRevoked)
		}
		if candidate.PublicKey != previous.PublicKey {
			return syncMemberRecord{}, errors.Join(ErrConflict, &syncv1.ProtocolError{Status: 401, Code: "unauthenticated"})
		}
		return previous, nil
	default:
		var members int
		if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM app_settings WHERE scope=?", scope).Scan(&members); err != nil {
			return syncMemberRecord{}, err
		}
		if members >= 128 {
			return syncMemberRecord{}, errors.Join(ErrForbidden, &syncv1.ProtocolError{Status: 403, Code: "scope_denied"})
		}
	}
	generation, err := contract.NewID()
	if err != nil {
		return syncMemberRecord{}, err
	}
	record := syncMemberRecord{PublicKey: candidate.PublicKey, Generation: generation, Platform: candidate.Platform, DisplayName: previous.DisplayName, Revoked: revoke}
	body, err := json.Marshal(record)
	if err != nil {
		return syncMemberRecord{}, err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, device, string(body), time.Now().Unix())
	if err != nil {
		return syncMemberRecord{}, err
	}
	return record, tx.Commit()
}

func (r *Root) SignSyncHandshake(ctx context.Context, request syncv1.Handshake, serverKey string) (string, error) {
	if r.nativeSecrets == nil || request.DeviceID != r.localDeviceID || request.SpaceID != r.spaceID {
		return "", ErrForbidden
	}
	if _, err := r.SyncDeviceIdentity(ctx, r.nativeSecrets, request.Nonce, true); err != nil {
		return "", err
	}
	body, err := request.SigningBytes(serverKey)
	if err != nil {
		return "", err
	}
	signature, err := r.signSyncBytes(ctx, body)
	if err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(signature), nil
}

func (r *Root) signSyncBytes(ctx context.Context, body []byte) ([]byte, error) {
	if r.recoveryOffline {
		return nil, ErrForbidden
	}
	if r.nativeSecrets == nil {
		return nil, ErrForbidden
	}
	material, err := r.readLocalSyncMaterial(ctx, r.db["core"])
	if err != nil {
		return nil, err
	}
	if material == nil || r.nativeSecrets.Kind() != material.protector {
		return nil, ErrForbidden
	}
	seed, err := r.nativeSecrets.Unprotect(ctx, material.sealed, r.localSyncSecretScope())
	defer clear(seed)
	if err != nil || len(seed) != ed25519.SeedSize {
		return nil, errors.Join(ErrIncompatible, err)
	}
	private := ed25519.NewKeyFromSeed(seed)
	defer clear(private)
	if !bytes.Equal(material.public, private[ed25519.SeedSize:]) {
		return nil, ErrIncompatible
	}
	return ed25519.Sign(private, body), nil
}
