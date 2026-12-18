package syncpeer

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const OfflineWindow = 7 * 24 * time.Hour
const leaseLifetime = 2 * time.Minute

type Trust struct {
	authority *account.Client
	Scope
	AccountID      string                 `json:"accountId"`
	Issuer         string                 `json:"issuer"`
	EntitlementKey account.EntitlementKey `json:"entitlementKey"`
	Administrator  ed25519.PublicKey      `json:"administrator"`
}

// WithEntitlementAuthority attaches the issuer verifier without changing the binding.
func (trust Trust) WithEntitlementAuthority(authority *account.Client) Trust {
	trust.authority = authority
	return trust
}

type Member struct {
	Scope
	AccountID  string            `json:"accountId"`
	DeviceID   string            `json:"deviceId"`
	StreamID   string            `json:"streamId"`
	Generation string            `json:"generation"`
	PublicKey  ed25519.PublicKey `json:"publicKey"`
	Revision   syncv1.Sequence   `json:"revision"`
	Revoked    bool              `json:"revoked"`
}

type SignedMember struct {
	Member
	Signature []byte `json:"signature"`
}

type OfflineProof struct {
	Credential []byte `json:"credential"`
	VerifiedAt int64  `json:"verifiedAt"`
	Denied     bool   `json:"denied"`
}

func (trust Trust) verifyProof(deviceID string, credential []byte, now time.Time) (account.EntitlementClaims, error) {
	var proof *account.Proof
	var err error
	if trust.authority != nil {
		proof, err = trust.authority.RestoreTrustedPeerProof(credential, trust.Issuer, trust.AccountID, deviceID, trust.SpaceID, now, trust.EntitlementKey)
	} else if trust.Issuer != "api.reeflat.cn" {
		proof, err = account.RestoreProof(credential, trust.AccountID, deviceID, trust.SpaceID, now)
	} else {
		err = account.ErrUnavailable
	}
	if err != nil {
		return account.EntitlementClaims{}, errors.Join(ErrEntitlement, err)
	}
	claims := proof.Claims()
	if (trust.authority == nil && proof.TrustedKey() != trust.EntitlementKey) || claims.Issuer != trust.Issuer || claims.IssuedAt < 1 {
		return account.EntitlementClaims{}, ErrEntitlement
	}
	return claims, nil
}

func (trust Trust) Refresh(deviceID string, previous OfflineProof, proof *account.Proof, onlineErr error, now time.Time) (OfflineProof, error) {
	if errors.Is(onlineErr, account.ErrAuthentication) || errors.Is(onlineErr, account.ErrEntitlement) {
		previous.Denied = true
		return previous, ErrEntitlement
	}
	if onlineErr != nil {
		return previous, onlineErr
	}
	if proof == nil {
		return previous, ErrEntitlement
	}
	credential, err := proof.EncodeCredential()
	if err != nil {
		return previous, err
	}
	claims, err := trust.verifyProof(deviceID, credential, now)
	if err != nil {
		return previous, err
	}
	issued := time.Unix(claims.IssuedAt, 0)
	if now.Sub(issued) > leaseLifetime || claims.IssuedAt < previous.VerifiedAt ||
		previous.Denied && claims.IssuedAt <= previous.VerifiedAt {
		return previous, ErrEntitlement
	}
	return OfflineProof{Credential: credential, VerifiedAt: claims.IssuedAt}, nil
}

func (trust Trust) Offline(deviceID string, proof OfflineProof, now time.Time) error {
	if proof.Denied || proof.VerifiedAt < 1 || now.After(time.Unix(proof.VerifiedAt, 0).Add(OfflineWindow)) {
		return ErrEntitlement
	}
	claims, err := trust.verifyProof(deviceID, proof.Credential, now)
	if err != nil {
		return err
	}
	if claims.IssuedAt != proof.VerifiedAt {
		return ErrEntitlement
	}
	return nil
}

func (trust Trust) validMember(member Member) bool {
	return trust.Scope.Valid() && member.Scope == trust.Scope && trust.AccountID != "" && member.AccountID == trust.AccountID &&
		len(trust.Administrator) == ed25519.PublicKeySize && len(member.PublicKey) == ed25519.PublicKeySize &&
		contract.IsID(member.DeviceID) && contract.IsID(member.StreamID) && contract.IsID(member.Generation) &&
		member.StreamID != member.DeviceID && member.StreamID != member.SpaceID && member.Revision > 0
}

func (trust Trust) SignMember(member Member, proof *account.Proof, now time.Time, sign func([]byte) ([]byte, error)) (SignedMember, error) {
	if !trust.Current() {
		return SignedMember{}, ErrProtocol
	}
	if !trust.validMember(member) {
		return SignedMember{}, ErrDenied
	}
	if !member.Revoked {
		if _, err := trust.Refresh(member.DeviceID, OfflineProof{}, proof, nil, now); err != nil {
			return SignedMember{}, err
		}
	}
	body, err := trust.Scope.signedBytes("member", member)
	if err != nil {
		return SignedMember{}, err
	}
	signature, err := sign(body)
	record := SignedMember{Member: member, Signature: signature}
	if err != nil {
		return SignedMember{}, err
	}
	return record, trust.VerifyMember(record)
}

func (trust Trust) VerifyMember(record SignedMember) error {
	body, err := trust.Scope.signedBytes("member", record.Member)
	if err != nil || !trust.validMember(record.Member) || !ed25519.Verify(trust.Administrator, body, record.Signature) {
		return ErrDenied
	}
	return nil
}

func (trust Trust) IsAdministrator(member SignedMember) bool {
	return trust.Current() && !member.Revoked && trust.VerifyMember(member) == nil && bytes.Equal(member.PublicKey, trust.Administrator)
}

func ValidMemberUpdate(previous, next SignedMember) bool {
	if previous.DeviceID == "" {
		return !next.Revoked
	}
	if next.Revision < previous.Revision {
		return false
	}
	sameIdentity := next.StreamID == previous.StreamID && next.Generation == previous.Generation && bytes.Equal(next.PublicKey, previous.PublicKey)
	if next.Revision == previous.Revision {
		return sameIdentity && next.Revoked == previous.Revoked && bytes.Equal(next.Signature, previous.Signature)
	}
	if next.Revoked {
		return sameIdentity
	}
	return previous.Revoked && next.StreamID != previous.StreamID && next.Generation != previous.Generation
}

type Challenge struct {
	Scope
	AccountID  string `json:"accountId"`
	DeviceID   string `json:"deviceId"`
	Generation string `json:"generation"`
	StreamID   string `json:"streamId"`
	Nonce      string `json:"nonce"`
	ExpiresAt  int64  `json:"expiresAt"`
	Audience   string `json:"audience,omitempty"`
	Role       string `json:"role,omitempty"`
}

type PendingChallenge struct {
	challenge Challenge
	used      atomic.Bool
}

type Lease struct{ challenge Challenge }

func (trust Trust) Challenge(record SignedMember, now time.Time) (*PendingChallenge, error) {
	if !trust.Current() || trust.VerifyMember(record) != nil || record.Revoked {
		return nil, ErrDenied
	}
	nonce := make([]byte, 32)
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	return &PendingChallenge{challenge: Challenge{Scope: trust.Scope, AccountID: trust.AccountID, DeviceID: record.DeviceID, Generation: record.Generation,
		StreamID: record.StreamID, Nonce: hex.EncodeToString(nonce), ExpiresAt: now.Add(leaseLifetime).UnixMilli()}}, nil
}

func (pending *PendingChallenge) Record() Challenge { return pending.challenge }

func (pending *PendingChallenge) BindLAN(audience, role string) Challenge {
	pending.challenge.Audience, pending.challenge.Role = audience, role
	return pending.challenge
}

func (challenge Challenge) SigningBytes() ([]byte, error) {
	return challenge.Scope.signedBytes("challenge", challenge)
}

func (trust Trust) Accept(pending *PendingChallenge, record SignedMember, signature []byte, now time.Time) (Lease, error) {
	if pending == nil {
		return Lease{}, ErrDenied
	}
	lease := Lease{challenge: pending.challenge}
	if err := trust.VerifyLease(lease, record, now); err != nil {
		return Lease{}, err
	}
	body, err := pending.challenge.SigningBytes()
	if err != nil || !ed25519.Verify(record.PublicKey, body, signature) || pending.used.Swap(true) {
		return Lease{}, ErrDenied
	}
	return lease, nil
}

func (trust Trust) VerifyLease(lease Lease, record SignedMember, now time.Time) error {
	value := lease.challenge
	if trust.VerifyMember(record) != nil || record.Revoked || value.Scope != trust.Scope || value.AccountID != trust.AccountID ||
		value.DeviceID != record.DeviceID || value.StreamID != record.StreamID || value.Generation != record.Generation ||
		now.UnixMilli() >= value.ExpiresAt || value.ExpiresAt > now.Add(leaseLifetime).UnixMilli() {
		return ErrDenied
	}
	return nil
}
