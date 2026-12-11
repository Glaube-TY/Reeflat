//go:build !windows || (!amd64 && !arm64)

package platform

// Device-native operations are unavailable until the application supplies its platform bridge.
func NewSystem() System { return nil }
