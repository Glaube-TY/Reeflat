package storage

import (
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrUpgradeFailed = errors.New("workspace_upgrade_failed")

type workspaceFormat string

const (
	formatCurrent     workspaceFormat = "current"
	formatMigratable  workspaceFormat = "migratable"
	formatFuture      workspaceFormat = "future"
	formatUnsupported workspaceFormat = "legacy_unsupported"
	formatCorrupt     workspaceFormat = "corrupt"
)

var workspaceMigrations = map[int64]func(*Root) error{}

func classifyManifest(manifest []byte) workspaceFormat {
	var value map[string]any
	if contract.Decode(manifest, &value) != nil || value["format"] == nil {
		return formatCorrupt
	}
	if value["format"] != rootFormat {
		return formatUnsupported
	}
	if _, exists := value["formatVersion"]; !exists {
		return formatCorrupt
	}
	number, ok := value["formatVersion"].(json.Number)
	version, err := number.Int64()
	if !ok || err != nil || version < 1 {
		return formatUnsupported
	}
	if version > currentFormat {
		return formatFuture
	}
	if features, present := value["requiredFeatures"]; present {
		if list, valid := features.([]any); !valid || len(list) > 1 || len(list) == 1 && list[0] != sparseFeature {
			return formatFuture
		}
	}
	created, _ := value["createdAt"].(string)
	if _, err := time.Parse(time.RFC3339Nano, created); err != nil {
		return formatCorrupt
	}
	if version == currentFormat {
		if list, valid := value["requiredFeatures"].([]any); !valid || len(list) != 1 {
			return formatUnsupported
		}
		return formatCurrent
	}
	if workspaceMigrations[version] != nil {
		return formatMigratable
	}
	return formatUnsupported
}

func validateManifest(manifest []byte) error {
	switch classifyManifest(manifest) {
	case formatCurrent:
		return nil
	case formatCorrupt:
		return ErrIncompatible
	default:
		return ErrUnsupportedFormat
	}
}
