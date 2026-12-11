package account

import (
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"regexp"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const SelfHostedMultiDevice = "selfHostedMultiDevice"

var claimPattern = regexp.MustCompile(`^[A-Za-z0-9@+._:-]{1,256}$`)

type EntitlementKey struct {
	Algorithm string `json:"algorithm"`
	KeyID     string `json:"keyId"`
	PublicKey string `json:"publicKey"`
}
type EntitlementClaims struct {
	ProofVersion  int    `json:"proofVersion"`
	KeyID         string `json:"keyId"`
	Issuer        string `json:"issuer"`
	EntitlementID string `json:"entitlementId"`
	AccountID     string `json:"accountId"`
	DeviceID      string `json:"deviceId"`
	DataSpaceID   string `json:"dataSpaceId"`
	Capability    string `json:"capability"`
	IssuedAt      int64  `json:"issuedAt"`
}

func DecodeEntitlementKey(source []byte) (EntitlementKey, error) {
	var key EntitlementKey
	if len(source) > 2048 || exactObject(source, []string{"algorithm", "keyId", "publicKey"}, &key) != nil || key.Algorithm != "Ed25519" || !claimPattern.MatchString(key.KeyID) || len(key.PublicKey) != 43 {
		return key, ErrProtocol
	}
	decoded, err := base64.RawURLEncoding.Strict().DecodeString(key.PublicKey)
	if err != nil || len(decoded) != ed25519.PublicKeySize || base64.RawURLEncoding.EncodeToString(decoded) != key.PublicKey {
		return key, ErrProtocol
	}
	return key, nil
}

// VerifyEntitlement validates the issuer's original signed bytes, never a re-encoded approximation.
func VerifyEntitlement(token string, key EntitlementKey, accountID, deviceID, spaceID string, now time.Time) (EntitlementClaims, error) {
	var claims EntitlementClaims
	if key.Algorithm != "Ed25519" || len(key.PublicKey) != 43 || !claimPattern.MatchString(key.KeyID) {
		return claims, ErrProtocol
	}
	keyBytes, err := json.Marshal(key)
	if err != nil {
		return claims, ErrProtocol
	}
	if _, err := DecodeEntitlementKey(keyBytes); err != nil {
		return claims, err
	}
	if len(token) < 1 || len(token) > 16384 || !claimPattern.MatchString(accountID) || !claimPattern.MatchString(deviceID) || !claimPattern.MatchString(spaceID) {
		return claims, ErrProtocol
	}
	parts := strings.Split(token, ".")
	if len(parts) != 2 || len(parts[1]) != 86 {
		return claims, ErrProtocol
	}
	payload, err := base64.RawURLEncoding.Strict().DecodeString(parts[0])
	signature, sigErr := base64.RawURLEncoding.Strict().DecodeString(parts[1])
	if err != nil || sigErr != nil || len(signature) != ed25519.SignatureSize || base64.RawURLEncoding.EncodeToString(payload) != parts[0] || base64.RawURLEncoding.EncodeToString(signature) != parts[1] {
		return claims, ErrProtocol
	}
	public, _ := base64.RawURLEncoding.Strict().DecodeString(key.PublicKey)
	if !ed25519.Verify(public, payload, signature) {
		return claims, ErrProtocol
	}
	fields := []string{"proofVersion", "keyId", "issuer", "entitlementId", "accountId", "deviceId", "dataSpaceId", "capability", "issuedAt"}
	if exactObject(payload, fields, &claims) != nil || claims.ProofVersion != 1 || claims.Capability != SelfHostedMultiDevice || claims.KeyID != key.KeyID || claims.AccountID != accountID || claims.DeviceID != deviceID || claims.DataSpaceID != spaceID || claims.IssuedAt < 0 || claims.IssuedAt > 253402300799 || claims.IssuedAt > now.Add(30*time.Second).Unix() {
		return claims, ErrProtocol
	}
	for _, value := range []string{claims.KeyID, claims.Issuer, claims.EntitlementID, claims.AccountID, claims.DeviceID, claims.DataSpaceID} {
		if !claimPattern.MatchString(value) {
			return claims, ErrProtocol
		}
	}
	// Permanent grants have no synthetic monthly expiry; online admission still checks current authorization.
	return claims, nil
}
func exactObject(source []byte, keys []string, result any) error {
	var fields map[string]json.RawMessage
	if contract.Decode(source, &fields) != nil || fields == nil || len(fields) != len(keys) {
		return ErrProtocol
	}
	for _, key := range keys {
		if _, ok := fields[key]; !ok {
			return ErrProtocol
		}
	}
	if contract.Decode(source, result) != nil {
		return ErrProtocol
	}
	return nil
}
