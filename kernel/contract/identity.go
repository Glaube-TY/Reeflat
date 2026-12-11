package contract

import (
	"strings"

	"github.com/google/uuid"
)

// NewID allocates the permanent opaque UUIDv7; callers retain it across retries.
func NewID() (string, error) {
	id, err := uuid.NewV7()
	if err != nil {
		return "", err
	}
	return id.String(), nil
}

func IsID(value string) bool {
	if len(value) != 36 || value != strings.TrimSpace(value) {
		return false
	}
	id, err := uuid.Parse(value)
	return err == nil && id.Version() == 7 && id.Variant() == uuid.RFC4122
}
