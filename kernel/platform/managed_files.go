package platform

import "context"

// ManagedFile is private native dispatch evidence, never a plugin-supplied filesystem path.
type ManagedFile struct {
	Path        string `json:"path"`
	ContentHash string `json:"contentHash"`
	Size        int64  `json:"size"`
}

type ManagedFileOpener interface {
	OpenManagedFile(context.Context, ManagedFile) error
}
