package contract

import (
	"crypto/ed25519"
	"encoding/base64"
	"errors"
)

var ErrSyncIdentity = errors.New("invalid_sync_device_identity")

type SyncDeviceIdentity struct {
	Format      int    `json:"format"`
	Kind        string `json:"kind"`
	Algorithm   string `json:"algorithm"`
	DataSpaceID string `json:"dataSpaceId"`
	DeviceID    string `json:"deviceId"`
	PublicKey   string `json:"publicKey"`
	ChallengeID string `json:"challengeId"`
	Signature   string `json:"signature"`
}

func (value SyncDeviceIdentity) SigningBytes() ([]byte, error) {
	if len(value.PublicKey) != 43 {
		return nil, ErrSyncIdentity
	}
	public, err := base64.RawURLEncoding.Strict().DecodeString(value.PublicKey)
	if err != nil || len(public) != ed25519.PublicKeySize || base64.RawURLEncoding.EncodeToString(public) != value.PublicKey || value.Format != 1 || value.Kind != "device-identity" || value.Algorithm != "Ed25519" || !IsID(value.DataSpaceID) || !IsID(value.DeviceID) || value.DataSpaceID == value.DeviceID || !IsID(value.ChallengeID) {
		return nil, ErrSyncIdentity
	}
	body, err := CanonicalJSON(map[string]any{"format": 1, "kind": value.Kind, "algorithm": value.Algorithm, "dataSpaceId": value.DataSpaceID, "deviceId": value.DeviceID, "publicKey": value.PublicKey, "challengeId": value.ChallengeID})
	if err != nil {
		return nil, err
	}
	return append([]byte("Reeflat synchronization device identity 1\n"), body...), nil
}

// Verify proves possession of a key; membership and account authorization are separate checks.
func (value SyncDeviceIdentity) Verify() error {
	if len(value.Signature) != 86 {
		return ErrSyncIdentity
	}
	body, err := value.SigningBytes()
	signature, signatureErr := base64.RawURLEncoding.Strict().DecodeString(value.Signature)
	if err != nil || signatureErr != nil || len(signature) != ed25519.SignatureSize || base64.RawURLEncoding.EncodeToString(signature) != value.Signature {
		return ErrSyncIdentity
	}
	public, _ := base64.RawURLEncoding.Strict().DecodeString(value.PublicKey)
	if !ed25519.Verify(public, body, signature) {
		return ErrSyncIdentity
	}
	return nil
}
