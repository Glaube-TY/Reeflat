package account

import (
	"encoding/base64"
	"encoding/json"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// keyDocument comes from the configured issuer's validated HTTPS endpoint, never from the token.
// The unauthenticated hint selects a candidate only; VerifyEntitlement checks the original bytes.
func selectEntitlementKey(keyDocument []byte, token string, minGeneration int) (EntitlementKey, error) {
	var zero EntitlementKey
	if len(token) > 16384 || len(keyDocument) > 65536 || minGeneration < 1 {
		return zero, ErrProtocol
	}
	payload, _, ok := strings.Cut(token, ".")
	if !ok {
		return zero, ErrProtocol
	}
	raw, err := base64.RawURLEncoding.Strict().DecodeString(payload)
	if err != nil {
		return zero, ErrProtocol
	}
	var hint map[string]any
	if contract.Decode(raw, &hint) != nil {
		return zero, ErrProtocol
	}
	id, ok := hint["keyId"].(string)
	if !ok || !contract.ValidTrustID(id) {
		return zero, ErrProtocol
	}
	if old, err := DecodeEntitlementKey(keyDocument); err == nil {
		if minGeneration != 1 || old.KeyID != id {
			return zero, ErrProtocol
		}
		return old, nil
	}
	var header map[string]json.RawMessage
	if contract.Decode(keyDocument, &header) != nil {
		return zero, ErrProtocol
	}
	fields := []string{"keys"}
	if _, ok := header["minGeneration"]; ok {
		fields = append(fields, "minGeneration")
	}
	var envelope struct {
		MinGeneration *int              `json:"minGeneration"`
		Keys          []json.RawMessage `json:"keys"`
	}
	if exactObject(keyDocument, fields, &envelope) != nil || len(envelope.Keys) == 0 || len(envelope.Keys) > 32 {
		return zero, ErrProtocol
	}
	if len(fields) == 2 {
		if envelope.MinGeneration == nil || *envelope.MinGeneration < minGeneration || *envelope.MinGeneration > 2147483647 {
			return zero, ErrProtocol
		}
		minGeneration = *envelope.MinGeneration
	}
	keys := make([]contract.TrustKey, 0, len(envelope.Keys))
	for _, row := range envelope.Keys {
		var k contract.TrustKey
		if exactObject(row, []string{"purpose", "keyId", "algorithm", "publicKey", "status", "generation"}, &k) != nil {
			return zero, ErrProtocol
		}
		keys = append(keys, k)
	}
	chosen, err := contract.SelectTrustKey(keys, contract.EntitlementPurpose, id, minGeneration)
	if err != nil {
		return zero, ErrProtocol
	}
	return EntitlementKey{chosen.Algorithm, chosen.KeyID, chosen.PublicKey}, nil
}
