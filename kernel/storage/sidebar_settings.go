package storage

import (
	"context"
	"database/sql"
	"errors"
	"regexp"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type SidebarSettings struct {
	Widths map[string]int `json:"widths"`
	State  string         `json:"state"`
}

var sidebarKey = regexp.MustCompile(`^[a-z][a-z0-9-]{0,40}-(sidebar|nav)$`)

func (r *Root) sidebarSettings(ctx context.Context, db stateReader, device string) (SidebarSettings, error) {
	var body string
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=4096 THEN value_json END FROM app_settings WHERE scope=? AND setting_key='sidebar-widths'", "device:"+device).Scan(&body)
	widths := map[string]int{}
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return SidebarSettings{}, err
	}
	if err == nil {
		if contract.Decode([]byte(body), &widths) != nil || widths == nil || len(widths) > 16 {
			return SidebarSettings{}, ErrIncompatible
		}
		for key, width := range widths {
			if !sidebarKey.MatchString(key) || width < 48 || width > 960 {
				return SidebarSettings{}, ErrIncompatible
			}
		}
	}
	source, err := contract.CanonicalJSON([]any{r.coreID, device, "sidebar-widths", body})
	if err != nil {
		return SidebarSettings{}, err
	}
	return SidebarSettings{widths, digest(source)}, nil
}
func (r *Root) ReadSidebarSettings(ctx context.Context, device string) (SidebarSettings, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return SidebarSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return SidebarSettings{}, err
	}
	return r.sidebarSettings(ctx, r.db["core"], device)
}
func (r *Root) SetSidebarWidth(ctx context.Context, device, key string, width int, state string) (SidebarSettings, error) {
	if contract.IsReadOnly(ctx) {
		return SidebarSettings{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !sidebarKey.MatchString(key) || width < 48 || width > 960 || !bareHashPattern.MatchString(state) {
		return SidebarSettings{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return SidebarSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return SidebarSettings{}, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return SidebarSettings{}, err
	}
	defer tx.Rollback()
	previous, err := r.sidebarSettings(ctx, tx, device)
	if err != nil {
		return SidebarSettings{}, err
	}
	if previous.State != state {
		return SidebarSettings{}, ErrConflict
	}
	if previous.Widths[key] == width {
		return previous, nil
	}
	if _, exists := previous.Widths[key]; !exists && len(previous.Widths) >= 16 {
		return SidebarSettings{}, errors.New("invalid_argument")
	}
	previous.Widths[key] = width
	body, err := contract.MarshalJSON(previous.Widths)
	if err != nil {
		return SidebarSettings{}, err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'sidebar-widths',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(body), time.Now().Unix()); err != nil {
		return SidebarSettings{}, err
	}
	result, err := r.sidebarSettings(ctx, tx, device)
	if err != nil {
		return SidebarSettings{}, err
	}
	if ctx.Err() != nil || r.closed.Load() {
		return SidebarSettings{}, ErrUnknown
	}
	if err = tx.Commit(); err != nil {
		return SidebarSettings{}, errors.Join(ErrUnknown, err)
	}
	return result, nil
}
