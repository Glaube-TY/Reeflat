package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type AccountProofOutcome struct {
	RequestID       string                     `json:"requestId"`
	AccountID       string                     `json:"accountId"`
	DeviceID        string                     `json:"deviceId"`
	DataSpaceID     string                     `json:"dataSpaceId"`
	DevicePublicKey string                     `json:"devicePublicKey"`
	CreatedAt       int64                      `json:"createdAt"`
	Outcome         string                     `json:"outcome"`
	Error           *string                    `json:"error"`
	Claims          *account.EntitlementClaims `json:"claims"`
}
type accountProofRecord struct {
	RequestID       string          `json:"requestId"`
	AccountID       string          `json:"accountId"`
	DeviceID        string          `json:"deviceId"`
	DataSpaceID     string          `json:"dataSpaceId"`
	DevicePublicKey string          `json:"devicePublicKey"`
	SessionRevision string          `json:"sessionRevision"`
	CreatedAt       int64           `json:"createdAt"`
	Outcome         string          `json:"outcome"`
	Error           *string         `json:"error"`
	Credential      json.RawMessage `json:"credential"`
}

func validProofError(value string) bool {
	if len(value) == 0 || len(value) > 64 || value == "unknown" || value[0] < 'a' || value[0] > 'z' {
		return false
	}
	for _, c := range value {
		if c != '_' && (c < 'a' || c > 'z') && (c < '0' || c > '9') {
			return false
		}
	}
	return true
}
func validateAccountProofEnvelopes(db sqlQueryer, device string) error {
	rows, err := schemaRows(db, "SELECT scope,setting_key,CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END AS value_json,updated_at FROM app_settings WHERE scope LIKE 'account-proof:%' LIMIT 65")
	if err != nil || len(rows) > 64 {
		return errors.Join(ErrIncompatible, err)
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		request, ok := row["setting_key"].(string)
		source, valid := row["value_json"].(string)
		stamp, validStamp := sqlInteger(row["updated_at"])
		if !ok || !contract.IsID(request) || !valid || !validStamp || stamp < 0 || stamp > maxSQLTime || row["scope"] != "account-proof:"+device {
			return ErrIncompatible
		}
		if _, err := decodeAccountEnvelope(source); err != nil {
			return err
		}
	}
	return nil
}
func (r *Root) accountProofScope(origin, request string) string {
	return r.accountSecretScope(origin) + ":proof:" + request
}
func (r *Root) decodeAccountProof(ctx context.Context, p platform.SecretProtector, request, origin, source string) (*accountProofRecord, *account.Proof, error) {
	envelope, err := decodeAccountEnvelope(source)
	if err != nil {
		return nil, nil, err
	}
	if envelope.Origin != origin {
		return nil, nil, ErrConflict
	}
	if p == nil || p.Kind() != envelope.Protector {
		return nil, nil, platform.ErrUnavailable
	}
	sealed, _ := base64.RawURLEncoding.Strict().DecodeString(envelope.Sealed)
	plain, err := p.Unprotect(ctx, sealed, r.accountProofScope(origin, request))
	defer clear(plain)
	if err != nil {
		return nil, nil, errors.Join(platform.ErrUnavailable, err)
	}
	var record accountProofRecord
	if len(plain) > 32768 || contract.Decode(plain, &record) != nil {
		return nil, nil, ErrIncompatible
	}
	canonical, err := canonicalStoredJSON(record, 32768)
	if err != nil || !bytes.Equal(plain, canonical) || record.RequestID != request || !contract.IsID(request) || record.DeviceID != r.localDeviceID || record.DataSpaceID != r.spaceID || record.AccountID == "" || len(record.AccountID) > 512 || !bareHashPattern.MatchString(record.SessionRevision) || record.CreatedAt < 0 || record.CreatedAt > maxSQLTime {
		return nil, nil, ErrIncompatible
	}
	public, err := base64.RawURLEncoding.Strict().DecodeString(record.DevicePublicKey)
	if err != nil || len(public) != 32 || base64.RawURLEncoding.EncodeToString(public) != record.DevicePublicKey {
		return nil, nil, ErrIncompatible
	}
	var proof *account.Proof
	switch record.Outcome {
	case "unknown":
		if record.Error != nil || !bytes.Equal(record.Credential, []byte("null")) {
			return nil, nil, ErrIncompatible
		}
	case "rejected":
		if record.Error == nil || !validProofError(*record.Error) || !bytes.Equal(record.Credential, []byte("null")) {
			return nil, nil, ErrIncompatible
		}
	case "confirmed":
		if record.Error != nil {
			return nil, nil, ErrIncompatible
		}
		proof, err = account.RestoreProof(record.Credential, record.AccountID, record.DeviceID, record.DataSpaceID, time.Now().UTC())
		if err != nil {
			return nil, nil, errors.Join(ErrIncompatible, err)
		}
	default:
		return nil, nil, ErrIncompatible
	}
	return &record, proof, nil
}
func accountProofOutcome(record *accountProofRecord, proof *account.Proof) *AccountProofOutcome {
	out := &AccountProofOutcome{RequestID: record.RequestID, AccountID: record.AccountID, DeviceID: record.DeviceID, DataSpaceID: record.DataSpaceID, DevicePublicKey: record.DevicePublicKey, CreatedAt: record.CreatedAt, Outcome: record.Outcome}
	if record.Error != nil {
		value := *record.Error
		out.Error = &value
	}
	if proof != nil {
		claims := proof.Claims()
		out.Claims = &claims
	}
	return out
}
func (r *Root) readAccountProof(ctx context.Context, db *sql.DB, p platform.SecretProtector, origin, request string) (*accountProofRecord, *account.Proof, string, error) {
	var source sql.NullString
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "account-proof:"+r.localDeviceID, request).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil, "", nil
	}
	if err != nil || !source.Valid {
		return nil, nil, "", errors.Join(ErrIncompatible, err)
	}
	record, proof, err := r.decodeAccountProof(ctx, p, request, origin, source.String)
	return record, proof, source.String, err
}
func (r *Root) accountProofGuard(ctx context.Context) error {
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	if err := validateAccountProofEnvelopes(r.db["core"], r.localDeviceID); err != nil {
		return err
	}
	return r.guardState(ctx, r.db["state"])
}
func validProofAddress(origin, request string) bool {
	normalized, err := account.NormalizeOrigin(origin)
	return err == nil && normalized == origin && contract.IsID(request)
}
func (r *Root) AccountProofOutcome(ctx context.Context, p platform.SecretProtector, origin, request string) (*AccountProofOutcome, error) {
	if !validProofAddress(origin, request) {
		return nil, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, err
	}
	record, proof, _, err := r.readAccountProof(ctx, r.db["core"], p, origin, request)
	if err != nil || record == nil {
		return nil, err
	}
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, err
	}
	return accountProofOutcome(record, proof), nil
}
func (r *Root) AccountProofs(ctx context.Context, p platform.SecretProtector, origin string) ([]AccountProofOutcome, error) {
	normalized, err := account.NormalizeOrigin(origin)
	if err != nil || normalized != origin {
		return nil, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["core"], "SELECT setting_key,CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END AS value_json FROM app_settings WHERE scope=? ORDER BY setting_key LIMIT 65", "account-proof:"+r.localDeviceID)
	if err != nil || len(rows) > 64 {
		return nil, errors.Join(ErrIncompatible, err)
	}
	result := make([]AccountProofOutcome, 0, len(rows))
	for _, raw := range rows {
		row := raw.(map[string]any)
		source, ok := row["value_json"].(string)
		request, valid := row["setting_key"].(string)
		if !ok || !valid {
			return nil, ErrIncompatible
		}
		envelope, err := decodeAccountEnvelope(source)
		if err != nil {
			return nil, err
		}
		if envelope.Origin != origin {
			continue
		}
		record, proof, err := r.decodeAccountProof(ctx, p, request, origin, source)
		if err != nil {
			return nil, err
		}
		result = append(result, *accountProofOutcome(record, proof))
	}
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, err
	}
	return result, nil
}

// BeginAccountProof commits the exact local request before any account-service request.
func (r *Root) BeginAccountProof(ctx context.Context, p platform.SecretProtector, origin, request, sessionRevision string) (*AccountProofOutcome, bool, error) {
	if contract.IsReadOnly(ctx) {
		return nil, false, ErrForbidden
	}
	if !validProofAddress(origin, request) || !bareHashPattern.MatchString(sessionRevision) {
		return nil, false, errors.New("invalid_argument")
	}
	session, err := r.ReadAccountSession(ctx, p, origin)
	if err != nil {
		return nil, false, err
	}
	if session.Session == nil {
		return nil, false, account.ErrAuthentication
	}
	if session.Revision != sessionRevision {
		return nil, false, ErrConflict
	}
	identity, err := r.SyncDeviceIdentity(ctx, p, request, false)
	if err != nil {
		return nil, false, err
	}
	if identity == nil {
		return nil, false, platform.ErrUnavailable
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, false, err
	}
	_, current, err := readAccountEnvelope(ctx, r.db["core"], r.localDeviceID, origin)
	if err != nil || digest([]byte(current)) != sessionRevision {
		return nil, false, errors.Join(ErrConflict, err)
	}
	existing, proof, _, err := r.readAccountProof(ctx, r.db["core"], p, origin, request)
	if err != nil {
		return nil, false, err
	}
	if existing != nil {
		if existing.AccountID != session.Session.AccountID() || existing.DevicePublicKey != identity.PublicKey {
			return nil, false, ErrConflict
		}
		return accountProofOutcome(existing, proof), false, nil
	}
	record := accountProofRecord{RequestID: request, AccountID: session.Session.AccountID(), DeviceID: r.localDeviceID, DataSpaceID: r.spaceID, DevicePublicKey: identity.PublicKey, SessionRevision: sessionRevision, CreatedAt: time.Now().Unix(), Outcome: "unknown", Credential: json.RawMessage("null")}
	if err := r.storeAccountProof(ctx, p, origin, &record, ""); err != nil {
		return nil, false, err
	}
	return accountProofOutcome(&record, nil), true, nil
}
func (r *Root) CompleteAccountProof(ctx context.Context, p platform.SecretProtector, origin, request, sessionRevision string, proof *account.Proof, failure string) (*AccountProofOutcome, error) {
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	if !validProofAddress(origin, request) || !bareHashPattern.MatchString(sessionRevision) || proof == nil && !validProofError(failure) || proof != nil && failure != "" {
		return nil, errors.New("invalid_argument")
	}
	session, err := r.ReadAccountSession(ctx, p, origin)
	if err != nil {
		return nil, err
	}
	if session.Revision != sessionRevision {
		return nil, ErrConflict
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.accountProofGuard(ctx); err != nil {
		return nil, err
	}
	_, current, err := readAccountEnvelope(ctx, r.db["core"], r.localDeviceID, origin)
	if err != nil || digest([]byte(current)) != sessionRevision {
		return nil, errors.Join(ErrConflict, err)
	}
	record, _, previous, err := r.readAccountProof(ctx, r.db["core"], p, origin, request)
	if err != nil {
		return nil, err
	}
	if record == nil {
		return nil, ErrNotFound
	}
	if session.Session == nil || session.Session.AccountID() != record.AccountID {
		return nil, ErrConflict
	}
	if record.Outcome != "unknown" {
		return nil, ErrConflict
	}
	if proof != nil {
		record.Credential, err = proof.EncodeCredential()
		if err != nil {
			return nil, err
		}
		restored, err := account.RestoreProof(record.Credential, record.AccountID, r.localDeviceID, r.spaceID, time.Now().UTC())
		if err != nil {
			return nil, err
		}
		proof = restored
		record.Outcome = "confirmed"
	} else {
		record.Outcome = "rejected"
		record.Error = &failure
	}
	if err := r.storeAccountProof(ctx, p, origin, record, previous); err != nil {
		return nil, err
	}
	return accountProofOutcome(record, proof), nil
}
func (r *Root) storeAccountProof(ctx context.Context, p platform.SecretProtector, origin string, record *accountProofRecord, previous string) (resultErr error) {
	if p == nil || !validSecretProtector(p.Kind()) {
		return platform.ErrUnavailable
	}
	plain, err := canonicalStoredJSON(record, 32768)
	if err != nil {
		return err
	}
	defer clear(plain)
	sealed, err := p.Protect(ctx, plain, r.accountProofScope(origin, record.RequestID))
	if err != nil {
		return err
	}
	if len(sealed) < 29 || len(sealed) > 65536 || bytes.Contains(sealed, plain) {
		return ErrIncompatible
	}
	revision := int64(1)
	if previous != "" {
		old, err := decodeAccountEnvelope(previous)
		if err != nil {
			return err
		}
		revision = old.Revision + 1
	}
	envelope, err := canonicalStoredJSON(accountEnvelope{1, revision, origin, p.Kind(), base64.RawURLEncoding.EncodeToString(sealed)}, 131072)
	if err != nil {
		return err
	}
	if _, _, err := r.decodeAccountProof(ctx, p, record.RequestID, origin, string(envelope)); err != nil {
		return err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	if err := validateAccountProofEnvelopes(tx, r.localDeviceID); err != nil {
		return err
	}
	var changed sql.Result
	if previous == "" {
		// shortcut: retain at most 64 proof attempts; add explicit verified archival before increasing this budget.
		changed, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE (SELECT count(*) FROM app_settings WHERE scope LIKE 'account-proof:%')<64", "account-proof:"+r.localDeviceID, record.RequestID, string(envelope), time.Now().Unix())
	} else {
		changed, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(envelope), time.Now().Unix(), "account-proof:"+r.localDeviceID, record.RequestID, previous)
	}
	if err != nil {
		return err
	}
	if n, e := changed.RowsAffected(); e != nil || n != 1 {
		return errors.Join(ErrConflict, e)
	}
	var saved string
	if err := tx.QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", "account-proof:"+r.localDeviceID, record.RequestID).Scan(&saved); err != nil || saved != string(envelope) {
		return errors.Join(ErrIncompatible, err)
	}
	if err := requireOpenStore(tx); err != nil {
		return err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-account-proof-"+record.Outcome+"-commit") != nil {
		return ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-account-proof-"+record.Outcome+"-commit") != nil {
		return ErrUnknown
	}
	if err := r.accountProofGuard(ctx); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}
