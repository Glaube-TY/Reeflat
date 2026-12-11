package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type PluginAPIAccess struct {
	Enabled            bool     `json:"enabled"`
	Disabled           []string `json:"disabledInstallationIds"`
	DisabledOperations []string `json:"disabledOperations,omitempty"`
	PlatformOperations []string `json:"platformOperations,omitempty"`
	State              string   `json:"state"`
}

func (access *PluginAPIAccess) Allows(installationID, operation string) bool {
	if access == nil || !access.Enabled {
		return false
	}
	if installationID == "" {
		return operation != "" && slices.Contains(access.PlatformOperations, operation)
	}
	return !slices.Contains(access.Disabled, installationID) &&
		!slices.Contains(access.DisabledOperations, installationID+"/"+operation)
}

type pluginAPIAccessEnvelope struct {
	Format             int      `json:"format"`
	Enabled            *bool    `json:"enabled"`
	Disabled           []string `json:"disabledInstallationIds"`
	DisabledOperations []string `json:"disabledOperations,omitempty"`
	PlatformOperations []string `json:"platformOperations,omitempty"`
}

func validOperationAccess(ids []string, platformOperations bool) bool {
	if len(ids) > 512 || !slices.IsSorted(ids) {
		return false
	}
	for index, id := range ids {
		if index > 0 && ids[index-1] == id {
			return false
		}
		if platformOperations {
			if !strings.HasPrefix(id, "platform.") || len(id) > 128 {
				return false
			}
			continue
		}
		installation, operation, found := strings.Cut(id, "/")
		if !found || !contract.IsID(installation) || !contract.PluginKey(operation) {
			return false
		}
	}
	return true
}

func validAPIAccessIDs(ids []string) bool {
	if len(ids) > 512 || !slices.IsSorted(ids) {
		return false
	}
	for i, id := range ids {
		if !contract.IsID(id) || i > 0 && ids[i-1] == id {
			return false
		}
	}
	return true
}
func (r *Root) pluginAPIAccess(ctx context.Context, device string) (PluginAPIAccess, error) {
	var body string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='plugin-api-access'", "device:"+device).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return PluginAPIAccess{Enabled: true, Disabled: []string{}, State: digest(nil)}, nil
	}
	if err != nil {
		return PluginAPIAccess{}, err
	}
	var value pluginAPIAccessEnvelope
	if len(body) > 131072 || contract.Decode([]byte(body), &value) != nil || value.Format != 1 || value.Enabled == nil ||
		!validAPIAccessIDs(value.Disabled) || !validOperationAccess(value.DisabledOperations, false) || !validOperationAccess(value.PlatformOperations, true) {
		return PluginAPIAccess{}, ErrIncompatible
	}
	return PluginAPIAccess{Enabled: *value.Enabled, Disabled: value.Disabled, DisabledOperations: value.DisabledOperations, PlatformOperations: value.PlatformOperations, State: digest([]byte(body))}, nil
}
func (r *Root) ReadPluginAPIAccess(ctx context.Context, device string) (PluginAPIAccess, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return PluginAPIAccess{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return PluginAPIAccess{}, err
	}
	return r.pluginAPIAccess(ctx, device)
}
func (r *Root) SetPluginAPIAccess(ctx context.Context, device, state string, access PluginAPIAccess) (PluginAPIAccess, error) {
	slices.Sort(access.Disabled)
	slices.Sort(access.DisabledOperations)
	slices.Sort(access.PlatformOperations)
	if contract.IsReadOnly(ctx) || !validAPIAccessIDs(access.Disabled) ||
		!validOperationAccess(access.DisabledOperations, false) || !validOperationAccess(access.PlatformOperations, true) {
		return PluginAPIAccess{}, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return PluginAPIAccess{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return PluginAPIAccess{}, err
	}
	previous, err := r.pluginAPIAccess(ctx, device)
	if err != nil {
		return PluginAPIAccess{}, err
	}
	if previous.State != state {
		return PluginAPIAccess{}, ErrConflict
	}
	if previous.Enabled == access.Enabled && slices.Equal(previous.Disabled, access.Disabled) &&
		slices.Equal(previous.DisabledOperations, access.DisabledOperations) && slices.Equal(previous.PlatformOperations, access.PlatformOperations) {
		return previous, nil
	}
	body, err := json.Marshal(pluginAPIAccessEnvelope{Format: 1, Enabled: &access.Enabled, Disabled: access.Disabled, DisabledOperations: access.DisabledOperations, PlatformOperations: access.PlatformOperations})
	if err != nil {
		return PluginAPIAccess{}, err
	}
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'plugin-api-access',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(body), time.Now().Unix())
	if err != nil {
		return PluginAPIAccess{}, errors.Join(ErrUnknown, err)
	}
	access.State = digest(body)
	return access, nil
}
