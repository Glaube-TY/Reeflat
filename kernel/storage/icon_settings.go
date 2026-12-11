package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type IconSettings struct {
	Key   string `json:"key"`
	State string `json:"state"`
}

func (r *Root) iconSettings(ctx context.Context, db stateReader, device string) (IconSettings, error) {
	var body string
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=128 THEN value_json END FROM app_settings WHERE scope=? AND setting_key='icon-pack'", "device:"+device).Scan(&body)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return IconSettings{}, err
	}
	key := "reeflat-default"
	if err == nil {
		var decoded string
		if len(body) > 128 || json.Unmarshal([]byte(body), &decoded) != nil || !contract.PluginKey(decoded) || len(decoded) > 64 {
			return IconSettings{}, ErrIncompatible
		}
		key = decoded
	}
	source, err := contract.CanonicalJSON([]any{r.coreID, device, body})
	if err != nil {
		return IconSettings{}, err
	}
	return IconSettings{key, digest(source)}, nil
}
func (r *Root) ReadIconSettings(ctx context.Context, device string) (IconSettings, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return IconSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return IconSettings{}, err
	}
	return r.iconSettings(ctx, r.db["core"], device)
}
func (r *Root) SetIconSettings(ctx context.Context, device, key, state string) (IconSettings, error) {
	if contract.IsReadOnly(ctx) {
		return IconSettings{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !contract.PluginKey(key) || len(key) > 64 || !bareHashPattern.MatchString(state) {
		return IconSettings{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return IconSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return IconSettings{}, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return IconSettings{}, err
	}
	defer tx.Rollback()
	previous, err := r.iconSettings(ctx, tx, device)
	if err != nil {
		return IconSettings{}, err
	}
	if previous.State != state {
		return IconSettings{}, ErrConflict
	}
	if previous.Key == key {
		return previous, nil
	}
	body, err := contract.MarshalJSON(key)
	if err != nil {
		return IconSettings{}, err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'icon-pack',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(body), time.Now().Unix()); err != nil {
		return IconSettings{}, err
	}
	result, err := r.iconSettings(ctx, tx, device)
	if err != nil {
		return IconSettings{}, err
	}
	if ctx.Err() != nil || r.closed.Load() {
		return IconSettings{}, ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return IconSettings{}, errors.Join(ErrUnknown, err)
	}
	return result, nil
}
