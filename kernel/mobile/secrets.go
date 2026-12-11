package mobile

import (
	"context"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

// Secrets is implemented by the app's Android Keystore adapter; it is not a plugin API.
type Secrets interface {
	Kind() string
	Protect(plain []byte, scope string) ([]byte, error)
	Unprotect(sealed []byte, scope string) ([]byte, error)
}

type nativeSecrets struct{ Secrets }

func validScope(scope string) bool {
	if len(scope) < 1 || len(scope) > 4096 || !utf8.ValidString(scope) {
		return false
	}
	for _, r := range scope {
		if r < 32 || r == 127 {
			return false
		}
	}
	return true
}

func (s nativeSecrets) Protect(ctx context.Context, plain []byte, scope string) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !validScope(scope) || len(plain) < 1 || len(plain) > 65536 {
		return nil, platform.ErrInvalid
	}
	sealed, err := s.Secrets.Protect(plain, scope)
	if err != nil {
		return nil, platform.ErrUnavailable
	}
	if err := ctx.Err(); err != nil {
		clear(sealed)
		return nil, err
	}
	return sealed, nil
}

func (s nativeSecrets) Unprotect(ctx context.Context, sealed []byte, scope string) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !validScope(scope) || len(sealed) < 29 || len(sealed) > 65564 {
		return nil, platform.ErrInvalid
	}
	plain, err := s.Secrets.Unprotect(sealed, scope)
	if err != nil {
		return nil, platform.ErrUnavailable
	}
	if err := ctx.Err(); err != nil {
		clear(plain)
		return nil, err
	}
	return plain, nil
}
