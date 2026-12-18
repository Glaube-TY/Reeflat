package storage

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type StoredAccountSession struct {
	Session  *account.Session
	Revision string
}
type accountEnvelope struct {
	Format    int    `json:"format"`
	Revision  int64  `json:"revision"`
	Origin    string `json:"origin"`
	Protector string `json:"protector"`
	Sealed    string `json:"sealed"`
}

func accountOriginKey(origin string) string {
	sum := sha256.Sum256([]byte(origin))
	return hex.EncodeToString(sum[:])
}
func decodeAccountEnvelope(raw string) (*accountEnvelope, error) {
	if len(raw) > 131072 {
		return nil, ErrIncompatible
	}
	var envelope accountEnvelope
	if contract.Decode([]byte(raw), &envelope) != nil || envelope.Format != 1 || envelope.Revision < 1 || envelope.Revision > maxSafeInteger || !validSecretProtector(envelope.Protector) || len(envelope.Sealed) < 1 || len(envelope.Sealed) > 87382 {
		return nil, ErrIncompatible
	}
	origin, err := account.NormalizeOrigin(envelope.Origin)
	if err != nil || origin != envelope.Origin {
		return nil, ErrIncompatible
	}
	sealed, err := base64.RawURLEncoding.Strict().DecodeString(envelope.Sealed)
	if err != nil || len(sealed) < 29 || len(sealed) > 65536 || base64.RawURLEncoding.EncodeToString(sealed) != envelope.Sealed {
		return nil, ErrIncompatible
	}
	canonical, err := canonicalStoredJSON(envelope, 131072)
	if err != nil || !bytes.Equal(canonical, []byte(raw)) {
		return nil, ErrIncompatible
	}
	return &envelope, nil
}
func validateAccountSessionEnvelopes(db sqlQueryer, device string) error {
	rows, err := schemaRows(db, "SELECT scope,setting_key,CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END AS value_json,updated_at FROM app_settings WHERE scope LIKE 'account-session:%' LIMIT 17")
	if err != nil || len(rows) > 16 {
		return errors.Join(ErrIncompatible, err)
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		source, ok := row["value_json"].(string)
		stamp, valid := sqlInteger(row["updated_at"])
		if !ok || !valid || stamp < 0 || stamp > maxSQLTime || row["scope"] != "account-session:"+device {
			return ErrIncompatible
		}
		envelope, err := decodeAccountEnvelope(source)
		if err != nil || row["setting_key"] != accountOriginKey(envelope.Origin) {
			return errors.Join(ErrIncompatible, err)
		}
	}
	return nil
}
func readAccountEnvelope(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, device, origin string) (*accountEnvelope, string, error) {
	var raw sql.NullString
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "account-session:"+device, accountOriginKey(origin)).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, "", nil
	}
	if err != nil || !raw.Valid {
		return nil, "", errors.Join(ErrIncompatible, err)
	}
	envelope, err := decodeAccountEnvelope(raw.String)
	if err != nil || envelope.Origin != origin {
		return nil, "", errors.Join(ErrIncompatible, err)
	}
	return envelope, raw.String, nil
}
func (r *Root) accountSecretScope(origin string) string {
	return "account-session:" + r.coreID + ":" + r.spaceID + ":" + r.localDeviceID + ":" + accountOriginKey(origin)
}
func (r *Root) ReadAccountSession(ctx context.Context, protector platform.SecretProtector, origin string) (StoredAccountSession, error) {
	normalized, err := account.NormalizeOrigin(origin)
	if err != nil || normalized != origin {
		return StoredAccountSession{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return StoredAccountSession{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return StoredAccountSession{}, err
	}
	envelope, raw, err := readAccountEnvelope(ctx, r.db["core"], r.localDeviceID, origin)
	if err != nil {
		return StoredAccountSession{}, err
	}
	if envelope == nil {
		return StoredAccountSession{}, nil
	}
	if protector == nil || protector.Kind() != envelope.Protector {
		return StoredAccountSession{}, platform.ErrUnavailable
	}
	sealed, _ := base64.RawURLEncoding.Strict().DecodeString(envelope.Sealed)
	plain, err := protector.Unprotect(ctx, sealed, r.accountSecretScope(origin))
	defer clear(plain)
	if err != nil {
		return StoredAccountSession{}, errors.Join(platform.ErrUnavailable, err)
	}
	if len(plain) > 32768 {
		return StoredAccountSession{}, ErrIncompatible
	}
	var session *account.Session
	if !bytes.Equal(plain, []byte("null")) {
		session, err = account.DecodeStoredSession(plain)
		if err != nil {
			return StoredAccountSession{}, errors.Join(ErrIncompatible, err)
		}
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return StoredAccountSession{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return StoredAccountSession{}, err
	}
	return StoredAccountSession{session, digest([]byte(raw))}, nil
}
func (r *Root) StoreAccountSession(ctx context.Context, protector platform.SecretProtector, origin, expected string, session *account.Session) (_ StoredAccountSession, resultErr error) {
	if contract.IsReadOnly(ctx) {
		return StoredAccountSession{}, ErrForbidden
	}
	normalized, err := account.NormalizeOrigin(origin)
	if err != nil || normalized != origin || expected != "" && !bareHashPattern.MatchString(expected) {
		return StoredAccountSession{}, errors.New("invalid_argument")
	}
	if protector == nil || !validSecretProtector(protector.Kind()) {
		return StoredAccountSession{}, platform.ErrUnavailable
	}
	plain, err := session.EncodeSecret()
	if err != nil {
		return StoredAccountSession{}, err
	}
	defer clear(plain)
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return StoredAccountSession{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return StoredAccountSession{}, err
	}
	old, previous, err := readAccountEnvelope(ctx, r.db["core"], r.localDeviceID, origin)
	if err != nil {
		return StoredAccountSession{}, err
	}
	revision := int64(1)
	if old != nil {
		revision = old.Revision + 1
	}
	if old != nil && digest([]byte(previous)) != expected || old == nil && expected != "" || revision > maxSafeInteger {
		return StoredAccountSession{}, ErrConflict
	}
	sealed, err := protector.Protect(ctx, plain, r.accountSecretScope(origin))
	if err != nil {
		return StoredAccountSession{}, err
	}
	if len(sealed) < 29 || len(sealed) > 65536 || bytes.Contains(sealed, plain) && len(plain) >= 16 {
		return StoredAccountSession{}, ErrIncompatible
	}
	checked, err := protector.Unprotect(ctx, sealed, r.accountSecretScope(origin))
	defer clear(checked)
	if err != nil || !bytes.Equal(checked, plain) {
		return StoredAccountSession{}, errors.Join(ErrIncompatible, err)
	}
	envelope := accountEnvelope{1, revision, origin, protector.Kind(), base64.RawURLEncoding.EncodeToString(sealed)}
	encoded, err := canonicalStoredJSON(envelope, 131072)
	if err != nil {
		return StoredAccountSession{}, err
	}
	if _, err := decodeAccountEnvelope(string(encoded)); err != nil {
		return StoredAccountSession{}, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return StoredAccountSession{}, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	if err := validateAccountSessionEnvelopes(tx, r.localDeviceID); err != nil {
		return StoredAccountSession{}, err
	}
	scope, key := "account-session:"+r.localDeviceID, accountOriginKey(origin)
	var changed sql.Result
	if old == nil {
		changed, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?) AND (SELECT count(*) FROM app_settings WHERE scope LIKE 'account-session:%')<16", scope, key, string(encoded), time.Now().Unix(), scope, key)
	} else {
		changed, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(encoded), time.Now().Unix(), scope, key, previous)
	}
	if err != nil {
		return StoredAccountSession{}, err
	}
	if count, err := changed.RowsAffected(); err != nil || count != 1 {
		return StoredAccountSession{}, errors.Join(ErrConflict, err)
	}
	_, saved, err := readAccountEnvelope(ctx, tx, r.localDeviceID, origin)
	if err != nil || saved != string(encoded) {
		return StoredAccountSession{}, errors.Join(ErrIncompatible, err)
	}
	if err := requireOpenStore(tx); err != nil {
		return StoredAccountSession{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return StoredAccountSession{}, err
	}
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-account-session-commit") != nil {
		return StoredAccountSession{}, ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return StoredAccountSession{}, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-account-session-commit") != nil {
		return StoredAccountSession{}, ErrUnknown
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return StoredAccountSession{}, errors.Join(ErrUnknown, err)
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return StoredAccountSession{}, errors.Join(ErrUnknown, err)
	}
	return StoredAccountSession{session, digest(encoded)}, nil
}
