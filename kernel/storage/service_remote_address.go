package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (r *Root) ServiceRemoteAddress(ctx context.Context, device string, expected *string, address string) (string, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil || expected != nil && contract.IsReadOnly(ctx) {
		return "", ErrForbidden
	}
	db := r.db["core"]
	if err := requireOpenStore(db); err != nil {
		return "", err
	}
	scope := "device:" + device
	var stored, current string
	err := db.QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='service-remote-address'", scope).Scan(&stored)
	switch {
	case errors.Is(err, sql.ErrNoRows):
	case err != nil:
		return "", err
	case len(stored) > 1024 || json.Unmarshal([]byte(stored), &current) != nil || !contract.ValidServiceOrigin(current):
		return "", ErrIncompatible
	}
	if expected == nil {
		return current, nil
	}
	if address != "" && !contract.ValidServiceOrigin(address) {
		return "", errors.New("invalid_argument")
	}
	if current == address {
		return current, nil
	}
	if current != *expected {
		return "", ErrConflict
	}
	if address == "" {
		_, err = db.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key='service-remote-address'", scope)
	} else {
		encoded, _ := json.Marshal(address)
		_, err = db.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'service-remote-address',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, string(encoded), time.Now().Unix())
	}
	if err != nil {
		return "", errors.Join(ErrUnknown, err)
	}
	return address, nil
}
