package contract

import (
	"encoding/base64"
	"errors"
	"regexp"
	"strings"
)

// Key purposes are separate trust domains. A key set belongs to exactly one purpose.
const (
	WindowsUpdatePurpose    = "windows-update"
	EntitlementPurpose      = "account-entitlement"
	MarketIndexPurpose      = "market-index"
	PackagePublisherPurpose = "package-publisher"
)

var ErrTrustKey = errors.New("untrusted key set or key identifier")
var trustID = regexp.MustCompile(`^[A-Za-z0-9@+._:-]{1,128}$`)

func ValidTrustID(s string) bool { return trustID.MatchString(s) }

type TrustKey struct {
	Purpose    string `json:"purpose"`
	KeyID      string `json:"keyId"`
	Algorithm  string `json:"algorithm"`
	PublicKey  string `json:"publicKey"`
	Status     string `json:"status"`
	Generation int    `json:"generation"`
}

func PurposeAlgorithm(p string) string {
	switch p {
	case WindowsUpdatePurpose:
		return "minisign"
	case EntitlementPurpose, MarketIndexPurpose, PackagePublisherPurpose:
		return "Ed25519"
	}
	return ""
}

// Validate the wire representation before accepting an entry, including inactive entries.
func keyMaterial(k TrustKey) string {
	if len(k.PublicKey) > 2048 {
		return ""
	}
	if k.Algorithm == "Ed25519" {
		wire, err := base64.RawURLEncoding.Strict().DecodeString(k.PublicKey)
		if err != nil || len(wire) != 32 || base64.RawURLEncoding.EncodeToString(wire) != k.PublicKey {
			return ""
		}
		return k.PublicKey
	}
	wire, err := base64.StdEncoding.Strict().DecodeString(k.PublicKey)
	if err != nil || base64.StdEncoding.EncodeToString(wire) != k.PublicKey {
		return ""
	}
	parts := strings.Split(strings.TrimSuffix(strings.ReplaceAll(string(wire), "\r\n", "\n"), "\n"), "\n")
	if len(parts) != 2 || !strings.HasPrefix(parts[0], "untrusted comment:") {
		return ""
	}
	packet, err := base64.StdEncoding.Strict().DecodeString(parts[1])
	if err != nil || len(packet) != 42 || string(packet[:2]) != "Ed" || base64.StdEncoding.EncodeToString(packet) != parts[1] {
		return ""
	}
	return parts[1]
}
func SelectTrustKey(keys []TrustKey, purpose, keyID string, minGeneration int) (TrustKey, error) {
	var chosen TrustKey
	if len(keys) == 0 || len(keys) > 32 || !ValidTrustID(keyID) || minGeneration < 1 || PurposeAlgorithm(purpose) == "" {
		return chosen, ErrTrustKey
	}
	ids, materials := map[string]bool{}, map[string]bool{}
	for _, k := range keys {
		material := keyMaterial(k)
		if k.Purpose != purpose || k.Algorithm != PurposeAlgorithm(purpose) || !ValidTrustID(k.KeyID) || k.Generation < 1 || k.Generation > 2147483647 || material == "" || ids[k.KeyID] || materials[material] || (k.Status != "active" && k.Status != "revoked") {
			return TrustKey{}, ErrTrustKey
		}
		ids[k.KeyID] = true
		materials[material] = true
		if k.KeyID == keyID && k.Status == "active" && k.Generation >= minGeneration {
			chosen = k
		}
	}
	if chosen.KeyID == "" {
		return TrustKey{}, ErrTrustKey
	}
	return chosen, nil
}
