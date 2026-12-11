package storage

import (
	"context"
	"database/sql"
	"errors"
	"math"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type PanelLayout struct {
	X              float64 `json:"x"`
	Y              float64 `json:"y"`
	Width          float64 `json:"width"`
	Height         float64 `json:"height"`
	ZIndex         int64   `json:"zIndex"`
	Locked         bool    `json:"locked"`
	ViewConfigJSON string  `json:"viewConfigJson"`
}
type PanelLayoutSnapshot struct {
	WorkspaceID string       `json:"workspaceId"`
	PanelID     string       `json:"panelId"`
	Layout      *PanelLayout `json:"layout"`
	State       string       `json:"layoutState"`
}

func validPanelLayout(layout PanelLayout) bool {
	if math.IsNaN(layout.X) || math.IsNaN(layout.Y) || math.IsNaN(layout.Width) || math.IsNaN(layout.Height) || layout.X < 0 || layout.Y < 0 || layout.Width < 0.12 || layout.Height < 0.12 || layout.X+layout.Width > 1 || layout.Y+layout.Height > 1 || layout.ZIndex < -maxSafeInteger || layout.ZIndex > maxSafeInteger || len(layout.ViewConfigJSON) > 32768 {
		return false
	}
	var config map[string]any
	return contract.Decode([]byte(layout.ViewConfigJSON), &config) == nil
}
func decodePanelLayout(row map[string]any) (PanelLayout, error) {
	number := func(key string) (float64, bool) {
		if value, ok := row[key].(float64); ok {
			return value, true
		}
		if value, ok := sqlInteger(row[key]); ok {
			return float64(value), true
		}
		return 0, false
	}
	x, a := number("x")
	y, b := number("y")
	width, c := number("width")
	height, d := number("height")
	z, e := sqlInteger(row["z_index"])
	locked, f := sqlInteger(row["locked"])
	config, g := row["view_config_json"].(string)
	updated, h := sqlInteger(row["updated_at"])
	layout := PanelLayout{x, y, width, height, z, locked == 1, config}
	if !a || !b || !c || !d || !e || !f || !g || !h || locked != 0 && locked != 1 || updated < -maxSQLTime || updated > maxSQLTime || !validPanelLayout(layout) {
		return PanelLayout{}, ErrIncompatible
	}
	return layout, nil
}
func validateDeviceLayouts(db sqlQueryer) error {
	conditions := "typeof(device_id)='text' AND length(CAST(device_id AS BLOB))<=128 AND typeof(workspace_id)='text' AND length(CAST(workspace_id AS BLOB))=36 AND typeof(panel_id)='text' AND length(CAST(panel_id AS BLOB))=36 AND typeof(view_config_json)='text' AND length(CAST(view_config_json AS BLOB))<=32768"
	for _, key := range []string{"x", "y", "width", "height"} {
		conditions += " AND typeof(" + key + ") IN ('integer','real')"
	}
	for _, key := range []string{"z_index", "locked", "updated_at"} {
		conditions += " AND typeof(" + key + ")='integer'"
	}
	budget, err := schemaRows(db, "SELECT count(*) AS total,COALESCE(sum(length(CAST(view_config_json AS BLOB))),0) AS bytes,COALESCE(sum(CASE WHEN "+conditions+" THEN 0 ELSE 1 END),0) AS invalid FROM device_workspace_layouts")
	if err != nil || len(budget) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	value := budget[0].(map[string]any)
	total, a := sqlInteger(value["total"])
	bytes, b := sqlInteger(value["bytes"])
	invalid, c := sqlInteger(value["invalid"])
	if !a || !b || !c || total > 65536 || bytes > 64*1024*1024 || invalid != 0 {
		return ErrIncompatible
	}
	rows, err := schemaRows(db, "SELECT * FROM device_workspace_layouts LIMIT 65537")
	if err != nil || len(rows) > 65536 {
		return errors.Join(ErrIncompatible, err)
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		device, a := row["device_id"].(string)
		workspace, b := row["workspace_id"].(string)
		panel, c := row["panel_id"].(string)
		if !a || !b || !c || !pluginDevicePattern.MatchString(device) || !contract.IsID(workspace) || !contract.IsID(panel) {
			return ErrIncompatible
		}
		if _, err := decodePanelLayout(row); err != nil {
			return err
		}
	}
	return nil
}
func (r *Root) panelLayout(ctx context.Context, db sqlQueryer, device, workspace, panel string) (PanelLayoutSnapshot, error) {
	rows, err := queryRows(ctx, db, "SELECT device_id,workspace_id,panel_id,x,y,width,height,z_index,locked,CASE WHEN typeof(view_config_json)='text' AND length(CAST(view_config_json AS BLOB))<=32768 THEN view_config_json END AS view_config_json,updated_at FROM device_workspace_layouts WHERE device_id=? AND workspace_id=? AND panel_id=?", device, workspace, panel)
	if err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if len(rows) > 1 {
		return PanelLayoutSnapshot{}, ErrIncompatible
	}
	result := PanelLayoutSnapshot{WorkspaceID: workspace, PanelID: panel}
	var original any
	if len(rows) == 1 {
		row := rows[0].(map[string]any)
		layout, err := decodePanelLayout(row)
		if err != nil {
			return result, err
		}
		result.Layout = &layout
		original = row
	}
	source, err := contract.MarshalJSON([]any{r.coreID, r.stateID, device, workspace, panel, original})
	if err != nil {
		return result, err
	}
	result.State = digest(source)
	return result, nil
}

const layoutPanelScope = " FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id JOIN entity_ownerships o ON o.entity_id=p.panel_id" +
	" WHERE p.workspace_id=? AND p.deleted_at IS NULL AND w.deleted_at IS NULL AND o.data_class='platform' AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.container_entity_id IS NULL AND o.purged_at IS NULL"

func (r *Root) requireLayoutPanel(ctx context.Context, workspace, panel string) error {
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	var count int
	if err := r.db["state"].QueryRowContext(ctx, "SELECT count(*)"+layoutPanelScope+" AND p.panel_id=?", workspace, panel).Scan(&count); err != nil {
		return err
	}
	if count != 1 {
		return ErrNotFound
	}
	return nil
}
func (r *Root) ReadPanelLayout(ctx context.Context, device, workspace, panel string) (PanelLayoutSnapshot, error) {
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(workspace) || !contract.IsID(panel) {
		return PanelLayoutSnapshot{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if err := r.requireLayoutPanel(ctx, workspace, panel); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if _, err := currentLayoutDevice(ctx, r.db["core"], device); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	return r.panelLayout(ctx, r.db["core"], device, workspace, panel)
}

// Device metadata is not an authentication grant. Only the explicit isolated Host currently composes this writer.
func ensureLayoutDevice(ctx context.Context, tx *sql.Tx, device string, now int64) error {
	exists, err := currentLayoutDevice(ctx, tx, device)
	if err != nil {
		return err
	}
	if exists {
		return nil
	}
	// shortcut: preserve the original pending local metadata until M6 supplies the admitted platform device identity.
	_, err = tx.ExecContext(ctx, "INSERT INTO devices (device_id,fingerprint_hash,display_name,platform,capabilities_json,created_at,last_seen_at,revoked_at,public_key) VALUES(?,?,?,'isolated','{}',?,?,NULL,NULL)", device, "pending:"+device, device, now, now)
	return err
}
func (r *Root) SetPanelLayout(ctx context.Context, device, workspace, panel, state string, layout PanelLayout) (PanelLayoutSnapshot, error) {
	if contract.IsReadOnly(ctx) {
		return PanelLayoutSnapshot{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(workspace) || !contract.IsID(panel) || !bareHashPattern.MatchString(state) || !validPanelLayout(layout) {
		return PanelLayoutSnapshot{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if err := r.requireLayoutPanel(ctx, workspace, panel); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return PanelLayoutSnapshot{}, err
	}
	defer tx.Rollback()
	old, err := r.panelLayout(ctx, tx, device, workspace, panel)
	if err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if old.State != state {
		return PanelLayoutSnapshot{}, ErrConflict
	}
	now := time.Now().Unix()
	if err := ensureLayoutDevice(ctx, tx, device, now); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	result, err := r.storePanelLayout(ctx, tx, device, old, layout, now)
	if err != nil {
		return PanelLayoutSnapshot{}, err
	}
	if result.State == old.State {
		return old, nil
	}
	if err := r.commitPanelLayouts(ctx, tx); err != nil {
		return PanelLayoutSnapshot{}, err
	}
	return result, nil
}

func (r *Root) storePanelLayout(ctx context.Context, tx *sql.Tx, device string, old PanelLayoutSnapshot, layout PanelLayout, now int64) (PanelLayoutSnapshot, error) {
	if old.Layout != nil && *old.Layout == layout {
		return old, nil
	}
	workspace, panel := old.WorkspaceID, old.PanelID
	var err error
	if old.Layout == nil {
		_, err = tx.ExecContext(ctx, "INSERT INTO device_workspace_layouts (device_id,workspace_id,panel_id,x,y,width,height,z_index,locked,view_config_json,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)", device, workspace, panel, layout.X, layout.Y, layout.Width, layout.Height, layout.ZIndex, layout.Locked, layout.ViewConfigJSON, now)
	} else {
		_, err = tx.ExecContext(ctx, "UPDATE device_workspace_layouts SET x=?,y=?,width=?,height=?,z_index=?,locked=?,view_config_json=?,updated_at=max(updated_at,?) WHERE device_id=? AND workspace_id=? AND panel_id=?", layout.X, layout.Y, layout.Width, layout.Height, layout.ZIndex, layout.Locked, layout.ViewConfigJSON, now, device, workspace, panel)
	}
	if err != nil {
		return PanelLayoutSnapshot{}, err
	}
	return r.panelLayout(ctx, tx, device, workspace, panel)
}

func (r *Root) commitPanelLayouts(ctx context.Context, tx *sql.Tx) error {
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-layout-commit") != nil {
		return ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-layout-commit") != nil {
		return ErrUnknown
	}
	return nil
}

func currentLayoutDevice(ctx context.Context, db sqlQueryer, device string) (bool, error) {
	rows, err := queryRows(ctx, db, "SELECT revoked_at FROM devices WHERE device_id=?", device)
	if err != nil {
		return false, err
	}
	if len(rows) > 1 {
		return false, ErrIncompatible
	}
	if len(rows) == 0 {
		return false, nil
	}
	if rows[0].(map[string]any)["revoked_at"] != nil {
		return true, ErrForbidden
	}
	return true, nil
}
