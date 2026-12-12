package storage

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

var (
	ErrIdentityLost  = fmt.Errorf("workspace_identity_lost: %w", ErrIncompatible)
	ErrGroupUnproven = fmt.Errorf("workspace_group_unproven: %w", ErrIncompatible)
	ErrNameConflict  = fmt.Errorf("workspace_name_conflict: %w", ErrIncompatible)
	errStateLayout   = fmt.Errorf("state_layout: %w", ErrIncompatible)
)

func WorkspaceErrorCode(err error) string {
	switch {
	case errors.Is(err, ErrInsufficientStorage):
		return "insufficient_storage"
	case errors.Is(err, ErrUpgradeFailed):
		return "workspace_upgrade_failed"
	case errors.Is(err, ErrIdentityLost):
		return "workspace_identity_lost"
	case errors.Is(err, ErrGroupUnproven):
		return "workspace_group_unproven"
	case errors.Is(err, ErrNameConflict):
		return "workspace_name_conflict"
	case errors.Is(err, ErrExternal):
		return "workspace_changed"
	case errors.Is(err, ErrDirectoryConfirmationRequired):
		return "directory_confirmation_required"
	case errors.Is(err, ErrUnsupportedFormat):
		return "unsupported_format"
	case errors.Is(err, ErrUnsafePath):
		return "unsafe_path"
	case errors.Is(err, ErrRootInUse):
		return "root_in_use"
	case errors.Is(err, ErrIncompatible), errors.Is(err, os.ErrNotExist):
		return "workspace_incomplete"
	default:
		return "workspace_unavailable"
	}
}

type WorkspaceIntent struct {
	AllowLegacyFallback bool
	Selected            bool
	Initialize          bool
	ExpectedID          string
	Confirm             func(string) bool
	ServerKey           []byte
	Welcome             bool
}

type WorkspaceProbe struct {
	Empty    bool
	Missing  bool
	Manifest bool
	Database bool
}

func ProbeWorkspace(directory string) (WorkspaceProbe, error) {
	var probe WorkspaceProbe
	absolute, err := filepath.Abs(directory)
	if err != nil {
		return probe, err
	}
	for current := absolute; ; current = filepath.Dir(current) {
		info, err := os.Lstat(current)
		if current == absolute && errors.Is(err, os.ErrNotExist) {
			probe.Missing = true
		} else if err != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return probe, ErrUnsafePath
		}
		if current != absolute {
			if _, err := os.Lstat(filepath.Join(current, "reeflat.json")); !errors.Is(err, os.ErrNotExist) {
				return probe, ErrUnsafePath
			}
		}
		if filepath.Dir(current) == current {
			break
		}
	}
	if probe.Missing {
		return probe, nil
	}
	entries, err := os.ReadDir(absolute)
	if err != nil {
		return probe, err
	}
	probe.Empty = len(entries) == 0
	for _, entry := range entries {
		switch entry.Name() {
		case "reeflat.json":
			probe.Manifest = true
		case "database":
			probe.Database = true
		}
	}
	return probe, nil
}

func OpenWorkspace(directory string, secrets platform.SecretProtector, intent WorkspaceIntent) (*Root, error) {
	probe, err := ProbeWorkspace(directory)
	if err != nil {
		return nil, err
	}
	if intent.ExpectedID != "" && (!contract.IsID(intent.ExpectedID) || !probe.Database) {
		return nil, ErrIdentityLost
	}
	create := intent.Initialize || intent.Selected && !probe.Manifest && !probe.Database
	if create && (intent.ExpectedID != "" || probe.Manifest || probe.Database) {
		return nil, ErrIdentityLost
	}
	if !create && (probe.Missing || probe.Empty) {
		return nil, ErrIdentityLost
	}
	options := rootOpenOptions{create: create, workspace: &intent}
	var plans []*ModulePlan
	if !create && !probe.Manifest && intent.Welcome {
		plans, err = formatTwoPlans()
		if err != nil {
			return nil, err
		}
	}
	root, err := openRootWithOptions(directory, secrets, options, plans...)
	if !create && !errors.Is(err, ErrUpgradeFailed) && (errors.Is(err, errStateLayout) || intent.Selected && errors.Is(err, ErrGroupUnproven)) {
		if len(plans) == 0 {
			plans, err = formatTwoPlans()
			if err != nil {
				return nil, err
			}
		} else {
			plans = nil
		}
		root, err = openRootWithOptions(directory, secrets, options, plans...)
	}
	if err != nil {
		return nil, err
	}
	if !create {
		return root.readyWorkspace()
	}
	space, device := root.SpaceID(), root.DeviceID()
	if err := root.Close(); err != nil {
		return nil, err
	}
	reopen := WorkspaceIntent{ExpectedID: space}
	root, err = openRootWithOptions(directory, secrets, rootOpenOptions{workspace: &reopen}, plans...)
	if err != nil {
		return nil, err
	}
	if root.DeviceID() != device {
		return nil, errors.Join(ErrIdentityLost, root.Close())
	}
	return root.readyWorkspace()
}

func (r *Root) readyWorkspace() (*Root, error) {
	if err := r.ensureMobileHome(context.Background()); err != nil {
		return nil, errors.Join(err, r.Close())
	}
	r.startSnapshots()
	return r, nil
}

func (r *Root) newDirectorySnapshot(selected bool) (string, error) {
	entries, err := fs.ReadDir(r.dir.FS(), ".")
	if err != nil {
		return "", err
	}
	var scan strings.Builder
	for _, entry := range entries {
		if r.lock != nil && entry.Name() == ".kernel.lock" {
			continue
		}
		if !selected {
			return "", ErrIncompatible
		}
		name := strings.ToLower(entry.Name())
		switch name {
		case "database", "files", "plugins", "themes", "icons", ".kernel.lock", "core.sqlite", "state.sqlite", "runtime.sqlite", "index.sqlite":
			return "", fmt.Errorf("%w: %s", ErrNameConflict, name)
		}
		if strings.HasPrefix(name, ".reeflat") || strings.HasPrefix(name, "reeflat.json") || strings.Contains(name, ".sqlite-") {
			return "", ErrNameConflict
		}
		info, err := entry.Info()
		if err != nil || !info.Mode().IsRegular() && !info.IsDir() {
			return "", ErrUnsafePath
		}
		fmt.Fprintf(&scan, "%q %d %d %d\n", entry.Name(), info.Mode(), info.Size(), info.ModTime().UnixNano())
	}
	if scan.Len() == 0 {
		return "", nil
	}
	return digest([]byte(scan.String())), nil
}

func (r *Root) approve(intent *WorkspaceIntent, reason string) error {
	if intent == nil || !intent.Selected || intent.Confirm == nil {
		return ErrDirectoryConfirmationRequired
	}
	deadline := time.Now().Add(2 * time.Minute)
	if !intent.Confirm(reason) || time.Now().After(deadline) {
		return ErrDirectoryConfirmationRequired
	}
	return r.verifyDirectoryPins()
}

func (r *Root) recoverManifest(intent *WorkspaceIntent) error {
	if intent == nil || !intent.Selected || r.nativeSecrets == nil {
		return ErrGroupUnproven
	}
	for _, name := range []string{spaceJoinPrevious, spaceJoinJournal, spaceJoinStage, ".reeflat-creating"} {
		if _, err := r.dir.Lstat(name); !errors.Is(err, os.ErrNotExist) {
			return ErrGroupUnproven
		}
	}
	admission, _, ok := r.cleanProof()
	if !ok || len(admission.Original) == 0 || digest(admission.Original) != admission.Manifest || validateManifest(admission.Original) != nil {
		return ErrGroupUnproven
	}
	if err := r.inspectDatabases(); err != nil {
		return err
	}
	if r.spaceID != admission.SpaceID || r.localDeviceID != admission.DeviceID || r.coreID != admission.CoreID || r.stateID != admission.StateID || intent.ExpectedID != "" && intent.ExpectedID != r.spaceID {
		return ErrGroupUnproven
	}
	if err := r.approve(intent, "restore_manifest"); err != nil {
		return err
	}
	id, err := contract.NewID()
	if err != nil {
		return err
	}
	backup := "files/.platform/recovery/manifest-" + id
	if err := r.dir.Mkdir(backup, 0700); err != nil {
		return err
	}
	for index, name := range databaseNames {
		proof, err := r.copyInspectionFile(r.dir, r.storeFile(name), backup+"/"+name+".sqlite", maxSQLiteInspectionBytes)
		if err != nil || proof.SHA256 != admission.Digests[index] {
			return errors.Join(ErrExternal, err)
		}
	}
	if err := r.exclusiveWrite(backup+"/reeflat.json", admission.Original); err != nil {
		return err
	}
	latest, _, ok := r.cleanProof()
	if !ok || latest.Digests != admission.Digests || !bytes.Equal(latest.Original, admission.Original) {
		return ErrExternal
	}
	return r.exclusiveWrite("reeflat.json", admission.Original)
}

func (r *Root) installServerKey(key []byte) error {
	if len(key) != 32 {
		return ErrIdentityLost
	}
	if err := r.exclusiveWrite("files/.platform/server.key", key); err != nil {
		return err
	}
	stored, err := r.read("files/.platform/server.key", 32)
	defer clear(stored)
	if err != nil || !bytes.Equal(key, stored) {
		return ErrIdentityLost
	}
	return nil
}
