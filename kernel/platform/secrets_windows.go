//go:build windows

package platform

import (
	"bytes"
	"context"
	"runtime"
	"unsafe"

	"golang.org/x/sys/windows"
)

type windowsSecretProtector struct{}

func NewSecretProtector() SecretProtector    { return &windowsSecretProtector{} }
func (*windowsSecretProtector) Kind() string { return "windows-dpapi" }
func (p *windowsSecretProtector) Protect(ctx context.Context, plain []byte, scope string) ([]byte, error) {
	return p.transform(ctx, plain, scope, true)
}
func (p *windowsSecretProtector) Unprotect(ctx context.Context, sealed []byte, scope string) ([]byte, error) {
	return p.transform(ctx, sealed, scope, false)
}
func (*windowsSecretProtector) transform(ctx context.Context, source []byte, scope string, protect bool) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !validSecretScope(scope) || len(source) < 1 || len(source) > 131072 || protect && len(source) > 65536 {
		return nil, ErrInvalid
	}
	entropy := []byte("Reeflat local secret 1\n" + scope)
	input := windows.DataBlob{Size: uint32(len(source)), Data: &source[0]}
	optional := windows.DataBlob{Size: uint32(len(entropy)), Data: &entropy[0]}
	var output windows.DataBlob
	var err error
	// User scope and UI_FORBIDDEN; a copied Root cannot silently request another account's credentials.
	if protect {
		err = windows.CryptProtectData(&input, nil, &optional, 0, nil, windows.CRYPTPROTECT_UI_FORBIDDEN, &output)
	} else {
		err = windows.CryptUnprotectData(&input, nil, &optional, 0, nil, windows.CRYPTPROTECT_UI_FORBIDDEN, &output)
	}
	runtime.KeepAlive(source)
	runtime.KeepAlive(entropy)
	if output.Data != nil {
		defer windows.LocalFree(windows.Handle(unsafe.Pointer(output.Data)))
	}
	if err != nil || output.Data == nil || output.Size < 1 || output.Size > 131072 || !protect && output.Size > 65536 {
		return nil, ErrUnavailable
	}
	native := unsafe.Slice(output.Data, int(output.Size))
	if !protect {
		defer clear(native)
	}
	result := bytes.Clone(native)
	if err := ctx.Err(); err != nil {
		clear(result)
		return nil, err
	}
	return result, nil
}
