//go:build !windows

package platform

// The application must supply Android Keystore or an explicit server key; no plaintext fallback.
func NewSecretProtector() SecretProtector { return nil }
