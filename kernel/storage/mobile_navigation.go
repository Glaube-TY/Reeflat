package storage

import (
	"context"
	"database/sql"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type MobileNavigation struct {
	Pinned    []string `json:"pinned"`
	Selected  *string  `json:"selected"`
	Shortcut  *string  `json:"shortcut"`
	Slots     int      `json:"slots"`
	IconsOnly bool     `json:"iconsOnly"`
}
type MobileNavigationSettings struct {
	Value      MobileNavigation `json:"value"`
	Configured bool             `json:"configured"`
	State      string           `json:"state"`
}

func validMobileNavigation(value MobileNavigation) bool {
	if value.Pinned == nil || len(value.Pinned) > 2048 || value.Slots != 6 && value.Slots != 7 {
		return false
	}
	seen := map[string]bool{}
	for _, id := range value.Pinned {
		if !contract.IsID(id) || seen[id] {
			return false
		}
		seen[id] = true
	}
	return (value.Selected == nil || contract.IsID(*value.Selected)) && (value.Shortcut == nil || contract.IsID(*value.Shortcut))
}
func (r *Root) mobileNavigation(ctx context.Context, db stateReader, device string) (MobileNavigationSettings, error) {
	value := MobileNavigation{Pinned: []string{}, Slots: 6}
	var body string
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key='mobile-navigation'", "device:"+device).Scan(&body)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return MobileNavigationSettings{}, err
	}
	configured := err == nil
	if configured && (contract.Decode([]byte(body), &value) != nil || !validMobileNavigation(value)) {
		return MobileNavigationSettings{}, ErrIncompatible
	}
	source, err := contract.CanonicalJSON([]any{r.coreID, device, "mobile-navigation", body})
	if err != nil {
		return MobileNavigationSettings{}, err
	}
	return MobileNavigationSettings{Value: value, Configured: configured, State: digest(source)}, nil
}
func (r *Root) ReadMobileNavigation(ctx context.Context, device string) (MobileNavigationSettings, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return MobileNavigationSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return MobileNavigationSettings{}, err
	}
	return r.mobileNavigation(ctx, r.db["core"], device)
}
func (r *Root) SetMobileNavigation(ctx context.Context, device, state string, value MobileNavigation) (MobileNavigationSettings, error) {
	if contract.IsReadOnly(ctx) {
		return MobileNavigationSettings{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !bareHashPattern.MatchString(state) || !validMobileNavigation(value) {
		return MobileNavigationSettings{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return MobileNavigationSettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return MobileNavigationSettings{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return MobileNavigationSettings{}, err
	}
	// Navigation references the same retained Panel identities; it never owns business records or desktop geometry.
	ids := append([]string{}, value.Pinned...)
	if value.Selected != nil {
		ids = append(ids, *value.Selected)
	}
	if value.Shortcut != nil {
		ids = append(ids, *value.Shortcut)
	}
	for _, id := range ids {
		var count int
		if err := r.db["state"].QueryRowContext(ctx, "SELECT count(*) FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id JOIN entity_ownerships o ON o.entity_id=p.panel_id WHERE p.panel_id=? AND p.deleted_at IS NULL AND w.deleted_at IS NULL AND o.data_class='platform' AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.container_entity_id IS NULL AND o.purged_at IS NULL", id).Scan(&count); err != nil {
			return MobileNavigationSettings{}, err
		}
		if count != 1 {
			return MobileNavigationSettings{}, ErrNotFound
		}
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return MobileNavigationSettings{}, err
	}
	defer tx.Rollback()
	previous, err := r.mobileNavigation(ctx, tx, device)
	if err != nil {
		return MobileNavigationSettings{}, err
	}
	if previous.State != state {
		return MobileNavigationSettings{}, ErrConflict
	}
	body, err := contract.MarshalJSON(value)
	if err != nil {
		return MobileNavigationSettings{}, err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'mobile-navigation',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(body), time.Now().Unix()); err != nil {
		return MobileNavigationSettings{}, err
	}
	result, err := r.mobileNavigation(ctx, tx, device)
	if err != nil {
		return MobileNavigationSettings{}, err
	}
	if ctx.Err() != nil || r.closed.Load() {
		return MobileNavigationSettings{}, ErrUnknown
	}
	if err = tx.Commit(); err != nil {
		return MobileNavigationSettings{}, errors.Join(ErrUnknown, err)
	}
	return result, nil
}
