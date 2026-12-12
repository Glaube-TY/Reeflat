package storage

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"database/sql"
	"encoding/base64"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type localSyncMaterial struct {
	public, sealed []byte
	protector      string
}

func validSecretProtector(kind string) bool {
	return kind == "windows-dpapi" || kind == "aes256-gcm" || kind == "android-keystore"
}
func (r *Root) readLocalSyncMaterial(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) (*localSyncMaterial, error) {
	var space, device string
	var public, sealed []byte
	var kind sql.NullString
	var present int
	err := db.QueryRowContext(ctx, "SELECT data_space_id,device_id,CASE WHEN typeof(signing_public_key)='blob' AND length(signing_public_key)=32 THEN signing_public_key END,signing_protector,CASE WHEN typeof(signing_secret)='blob' AND length(signing_secret) BETWEEN 60 AND 16384 THEN signing_secret END,CASE WHEN signing_public_key IS NULL AND signing_protector IS NULL AND signing_secret IS NULL THEN 0 ELSE 1 END FROM local_device_identity WHERE singleton_key='local'").Scan(&space, &device, &public, &kind, &sealed, &present)
	if err != nil || space != r.spaceID || device != r.localDeviceID {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if present == 0 {
		return nil, nil
	}
	if present != 1 || len(public) != ed25519.PublicKeySize || !kind.Valid || !validSecretProtector(kind.String) || len(sealed) < 60 || len(sealed) > 16384 {
		return nil, ErrIncompatible
	}
	return &localSyncMaterial{public, sealed, kind.String}, nil
}
func (r *Root) localSyncSecretScope() string {
	return "sync-signing:" + r.coreID + ":" + r.spaceID + ":" + r.localDeviceID
}
func (r *Root) proveSyncIdentity(ctx context.Context, material *localSyncMaterial, protector platform.SecretProtector, challenge string) (*contract.SyncDeviceIdentity, error) {
	if protector == nil || protector.Kind() != material.protector {
		return nil, platform.ErrUnavailable
	}
	seed, err := protector.Unprotect(ctx, material.sealed, r.localSyncSecretScope())
	defer clear(seed)
	if err != nil {
		return nil, errors.Join(platform.ErrUnavailable, err)
	}
	if len(seed) != ed25519.SeedSize {
		return nil, ErrIncompatible
	}
	private := ed25519.NewKeyFromSeed(seed)
	defer clear(private)
	if !bytes.Equal(private[ed25519.SeedSize:], material.public) {
		return nil, ErrIncompatible
	}
	result := &contract.SyncDeviceIdentity{Format: 1, Kind: "device-identity", Algorithm: "Ed25519", DataSpaceID: r.spaceID, DeviceID: r.localDeviceID, PublicKey: base64.RawURLEncoding.EncodeToString(material.public), ChallengeID: challenge}
	body, err := result.SigningBytes()
	if err != nil {
		return nil, err
	}
	result.Signature = base64.RawURLEncoding.EncodeToString(ed25519.Sign(private, body))
	if err := result.Verify(); err != nil {
		return nil, ErrIncompatible
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return result, nil
}

// SyncDeviceIdentity is trusted host composition; it never returns a seed, secret or signing capability.
func (r *Root) SyncDeviceIdentity(ctx context.Context, protector platform.SecretProtector, challenge string, create bool) (_ *contract.SyncDeviceIdentity, resultErr error) {
	if r.recoveryOffline {
		return nil, ErrForbidden
	}
	if create && contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	if !contract.IsID(challenge) {
		return nil, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	material, err := r.readLocalSyncMaterial(ctx, r.db["core"])
	if err != nil {
		return nil, err
	}
	if material != nil {
		proof, err := r.proveSyncIdentity(ctx, material, protector, challenge)
		if err != nil {
			return nil, err
		}
		if err := r.pluginRegistryCurrent(); err != nil {
			return nil, err
		}
		if err := r.guardState(ctx, r.db["state"]); err != nil {
			return nil, err
		}
		return proof, nil
	}
	if !create {
		return nil, nil
	}
	if protector == nil || !validSecretProtector(protector.Kind()) {
		return nil, platform.ErrUnavailable
	}
	public, private, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, platform.ErrUnavailable
	}
	defer clear(private)
	seed := private.Seed()
	defer clear(seed)
	sealed, err := protector.Protect(ctx, seed, r.localSyncSecretScope())
	if err != nil {
		return nil, errors.Join(platform.ErrUnavailable, err)
	}
	defer clear(sealed)
	if len(sealed) < 60 || len(sealed) > 16384 || bytes.Contains(sealed, seed) {
		return nil, ErrIncompatible
	}
	material = &localSyncMaterial{public, sealed, protector.Kind()}
	proof, err := r.proveSyncIdentity(ctx, material, protector, challenge)
	if err != nil {
		return nil, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	update, err := tx.ExecContext(ctx, "UPDATE local_device_identity SET signing_public_key=?,signing_protector=?,signing_secret=? WHERE singleton_key='local' AND data_space_id=? AND device_id=? AND signing_public_key IS NULL AND signing_protector IS NULL AND signing_secret IS NULL", public, material.protector, sealed, r.spaceID, r.localDeviceID)
	if err != nil {
		return nil, err
	}
	if count, err := update.RowsAffected(); err != nil || count != 1 {
		return nil, errors.Join(ErrConflict, err)
	}
	saved, err := r.readLocalSyncMaterial(ctx, tx)
	if err != nil || saved == nil || saved.protector != material.protector || !bytes.Equal(saved.public, public) || !bytes.Equal(saved.sealed, sealed) {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if err := requireOpenStore(tx); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-sync-identity-commit") != nil {
		return nil, ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-sync-identity-commit") != nil {
		return nil, ErrUnknown
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return proof, nil
}
