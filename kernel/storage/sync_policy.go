package storage

import (
	"bytes"
	"errors"
	"os"
)

const noSyncMarker = "Reeflat device-local storage; excluded from synchronization.\n"

// Markers describe the policy. Only registered Shared Codec records and their referenced objects enter transport.
func (r *Root) markDeviceLocal(directory string) error {
	name := directory + "/.nosync"
	body, err := r.read(name, 256)
	if err == nil {
		if !bytes.Equal(body, []byte(noSyncMarker)) {
			return ErrIncompatible
		}
		return nil
	}
	if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return r.exclusiveWrite(name, []byte(noSyncMarker))
}

func (r *Root) unmarkSharedDirectory(directory string) error {
	name := directory + "/.nosync"
	body, err := r.read(name, 256)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil || !bytes.Equal(body, []byte(noSyncMarker)) {
		return errors.Join(ErrIncompatible, err)
	}
	if err := r.dir.Remove(name); err != nil {
		return err
	}
	return r.synchronizeDirectory(directory)
}

func SyncStoragePolicy() map[string]any {
	return map[string]any{
		"format":      1,
		"selection":   "shared-codec-and-referenced-objects",
		"shared":      []string{"state:registered-shared-records", "files/<pluginKey>:managed-files", "files/<pluginKey>/.reeflat/versions:referenced-versions", "plugins/themes:verified-packages-and-shared-selection"},
		"deviceLocal": []string{"database:physical-database-files", "core:device-settings-and-secrets", "index:rebuildable-indexes", "runtime:protected-inputs-and-runtime", "files/.platform", "files/<pluginKey>/.local", "external:authorized-folders"},
		"marker":      ".nosync",
		"snapshots":   "comparison-snapshots-are-local; remote-recovery-baselines-remain-protocol-objects",
	}
}
