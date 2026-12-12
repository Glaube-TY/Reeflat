package syncpeer

import (
	"crypto/ed25519"
	"net/netip"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type LANAddress struct {
	Address   string `json:"address"`
	ServerKey string `json:"serverKey"`
}

func (location LANAddress) Endpoint() (netip.AddrPort, error) {
	endpoint, err := netip.ParseAddrPort(location.Address)
	if err != nil || !endpoint.Addr().Is4() || !endpoint.Addr().IsPrivate() || endpoint.Port() == 0 || !syncv1.ValidDigest(location.ServerKey) {
		return netip.AddrPort{}, ErrDenied
	}
	return endpoint, nil
}

type LANPresence struct {
	Scope
	LANAddress
	DeviceID   string `json:"deviceId"`
	StreamID   string `json:"streamId"`
	Generation string `json:"generation"`
	ExpiresAt  int64  `json:"expiresAt"`
	Notice     string `json:"notice,omitempty"`
	Signature  []byte `json:"signature"`
}

func (presence LANPresence) signingBytes() ([]byte, error) {
	presence.Signature = nil
	return presence.Scope.signedBytes("lan-presence", presence)
}

func SignPresence(member SignedMember, address LANAddress, notice string, now time.Time, sign func([]byte) ([]byte, error)) (LANPresence, error) {
	if !member.Current() {
		return LANPresence{}, ErrProtocol
	}
	if _, err := address.Endpoint(); err != nil {
		return LANPresence{}, err
	}
	presence := LANPresence{Scope: member.Scope, LANAddress: address, DeviceID: member.DeviceID, StreamID: member.StreamID, Generation: member.Generation, ExpiresAt: now.Add(45 * time.Second).UnixMilli(), Notice: notice}
	source, err := presence.signingBytes()
	if err != nil {
		return LANPresence{}, err
	}
	presence.Signature, err = sign(source)
	return presence, err
}

func (trust Trust) VerifyPresence(presence LANPresence, member SignedMember, now time.Time) error {
	if trust.VerifyMember(member) != nil || member.Revoked || presence.Scope != member.Scope || presence.DeviceID != member.DeviceID ||
		presence.StreamID != member.StreamID || presence.Generation != member.Generation || presence.ExpiresAt <= now.UnixMilli() ||
		presence.ExpiresAt > now.Add(time.Minute).UnixMilli() || presence.Notice != "" && !syncv1.ValidDigest(presence.Notice) {
		return ErrDenied
	}
	if _, err := presence.Endpoint(); err != nil {
		return err
	}
	source, err := presence.signingBytes()
	if err != nil || !ed25519.Verify(member.PublicKey, source, presence.Signature) {
		return ErrDenied
	}
	return nil
}
