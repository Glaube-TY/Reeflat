package storage

import (
	"context"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// Each update carries the state of the entire stored layout. Existing layer,
// lock and view settings are preserved when its geometry changes.
type PanelGeometryUpdate struct {
	PanelID       string   `json:"panelId"`
	State         string   `json:"layoutState"`
	X             *float64 `json:"x"`
	Y             *float64 `json:"y"`
	Width         *float64 `json:"width"`
	Height        *float64 `json:"height"`
	InitialZIndex int64    `json:"initialZIndex,omitempty"`
}

func (r *Root) SetPanelGeometries(ctx context.Context, device, workspace string, complete bool, updates []PanelGeometryUpdate) (map[string]string, error) {
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	invalid := errors.New("invalid_argument")
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(workspace) || len(updates) == 0 || len(updates) > panelCapacity {
		return nil, invalid
	}
	ids := make(map[string]bool, len(updates))
	for _, item := range updates {
		if !contract.IsID(item.PanelID) || !bareHashPattern.MatchString(item.State) || ids[item.PanelID] ||
			item.X == nil || item.Y == nil || item.Width == nil || item.Height == nil {
			return nil, invalid
		}
		ids[item.PanelID] = true
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	rows, err := r.db["state"].QueryContext(ctx, "SELECT p.panel_id"+layoutPanelScope, workspace)
	if err != nil {
		return nil, err
	}
	count := 0
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			rows.Close()
			return nil, err
		}
		if !ids[id] && complete {
			rows.Close()
			return nil, ErrConflict
		}
		if ids[id] {
			count++
		}
	}
	rowErr := rows.Err()
	if err := errors.Join(rowErr, rows.Close()); err != nil {
		return nil, err
	}
	if count != len(updates) {
		return nil, ErrConflict
	}

	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	now := time.Now().Unix()
	if err := ensureLayoutDevice(ctx, tx, device, now); err != nil {
		return nil, err
	}
	states := make(map[string]string, len(updates))
	changed := false
	for _, item := range updates {
		old, err := r.panelLayout(ctx, tx, device, workspace, item.PanelID)
		if err != nil {
			return nil, err
		}
		if old.State != item.State || old.Layout != nil && old.Layout.Locked {
			return nil, ErrConflict
		}
		next := PanelLayout{ZIndex: item.InitialZIndex, ViewConfigJSON: "{}"}
		if old.Layout != nil {
			next = *old.Layout
		}
		next.X, next.Y, next.Width, next.Height = *item.X, *item.Y, *item.Width, *item.Height
		if !validPanelLayout(next) {
			return nil, invalid
		}
		result, err := r.storePanelLayout(ctx, tx, device, old, next, now)
		if err != nil {
			return nil, err
		}
		states[item.PanelID] = result.State
		changed = changed || result.State != old.State
	}
	if !changed {
		return states, nil
	}
	if err := r.commitPanelLayouts(ctx, tx); err != nil {
		return nil, err
	}
	return states, nil
}
