package platform

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"unicode/utf8"
)

// SecretProtector is injected by the trusted host; no SDK operation exposes it.
type SecretProtector interface {
	Kind() string
	Protect(context.Context, []byte, string) ([]byte, error)
	Unprotect(context.Context, []byte, string) ([]byte, error)
}

func validSecretScope(scope string) bool {
	if scope == "" || len(scope) > 4096 || !utf8.ValidString(scope) {
		return false
	}
	for _, r := range scope {
		if r < 32 || r == 127 {
			return false
		}
	}
	return true
}

type aesSecretProtector struct{ cipher cipher.AEAD }

// NewAESSecretProtector requires an explicit host-owned key, never a key from a plugin or synced data.
func NewAESSecretProtector(key []byte) (SecretProtector, error) {
	if len(key) != 32 {
		return nil, ErrInvalid
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, ErrUnavailable
	}
	aead, err := cipher.NewGCMWithRandomNonce(block)
	if err != nil {
		return nil, ErrUnavailable
	}
	// shortcut: rotate the host key before 2^32 total seals; automatic key rotation is not implemented.
	return &aesSecretProtector{aead}, nil
}
func (*aesSecretProtector) Kind() string { return "aes256-gcm" }
func (p *aesSecretProtector) Protect(ctx context.Context, plain []byte, scope string) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !validSecretScope(scope) || len(plain) < 1 || len(plain) > 65536 {
		return nil, ErrInvalid
	}
	sealed := p.cipher.Seal(nil, nil, plain, []byte("Reeflat local secret 1\n"+scope))
	if err := ctx.Err(); err != nil {
		clear(sealed)
		return nil, err
	}
	return sealed, nil
}
func (p *aesSecretProtector) Unprotect(ctx context.Context, sealed []byte, scope string) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !validSecretScope(scope) || len(sealed) < p.cipher.Overhead()+1 || len(sealed) > 65536+p.cipher.Overhead() {
		return nil, ErrInvalid
	}
	plain, err := p.cipher.Open(nil, nil, sealed, []byte("Reeflat local secret 1\n"+scope))
	if err != nil {
		return nil, ErrUnavailable
	}
	if err := ctx.Err(); err != nil {
		clear(plain)
		return nil, err
	}
	return plain, nil
}
