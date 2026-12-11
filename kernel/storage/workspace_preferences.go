package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"regexp"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type WorkspacePreferences struct {
	ID                      *string `json:"id"`
	Revision                int64   `json:"revision"`
	GlobalThemeKey          string  `json:"globalThemeKey"`
	WorkspaceSidebarVisible bool    `json:"workspaceSidebarVisible"`
	PanelHeadersVisible     bool    `json:"panelHeadersVisible"`
}

var themeKeyPattern = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]{0,63}$`)

func validWorkspacePreferences(p WorkspacePreferences) bool {
	return (p.ID == nil && p.Revision == 0 || p.ID != nil && contract.IsID(*p.ID)) && p.Revision >= 0 && p.Revision <= maxSafeInteger &&
		themeKeyPattern.MatchString(p.GlobalThemeKey)
}
func readWorkspacePreferences(ctx context.Context, db sqlQueryer) (WorkspacePreferences, error) {
	result := WorkspacePreferences{GlobalThemeKey: "reeflat-default", WorkspaceSidebarVisible: true, PanelHeadersVisible: true}
	rows, err := queryRows(ctx, db, "SELECT * FROM platform_user_preferences LIMIT 2")
	if err != nil {
		return result, err
	}
	if len(rows) == 0 {
		return result, nil
	}
	if len(rows) != 1 {
		return result, ErrIncompatible
	}
	row := rows[0].(map[string]any)
	id, ok := row["preference_id"].(string)
	revision, r := sqlInteger(row["revision"])
	theme, t := row["global_theme_key"].(string)
	sidebar, s := sqlInteger(row["workspace_sidebar_visible"])
	headers, h := sqlInteger(row["panel_headers_visible"])
	result = WorkspacePreferences{&id, revision, theme, sidebar == 1, headers == 1}
	if !ok || !r || !t || !s || !h || sidebar != 0 && sidebar != 1 || headers != 0 && headers != 1 || revision < 1 || !validWorkspacePreferences(result) || row["singleton_key"] != "user" || row["deleted_at"] != nil || !validRecordTimes(row) {
		return result, ErrIncompatible
	}
	return result, nil
}
func (r *Root) SetWorkspacePreferences(ctx context.Context, device, requestID string, expected WorkspacePreferences) (_ WorkspacePreferences, resultErr error) {
	if err := r.RequireRuntime(); err != nil {
		return WorkspacePreferences{}, err
	}
	if contract.IsReadOnly(ctx) {
		return WorkspacePreferences{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(requestID) || expected.ID == nil || expected.Revision >= maxSafeInteger || !validWorkspacePreferences(expected) {
		return WorkspacePreferences{}, errors.New("invalid_argument")
	}
	intent, err := newPlatformIntent(requestID, device, "preferences", expected)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	if err := contract.Decode(intent.body, &expected); err != nil {
		return WorkspacePreferences{}, err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return WorkspacePreferences{}, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return WorkspacePreferences{}, err
	}
	receipt, fresh, err := r.beginPlatformCommand(ctx, intent)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	if receipt != nil {
		if receipt.Outcome == "rejected" {
			return WorkspacePreferences{}, platformCommandError(*receipt.Error)
		}
		return *receipt.Preferences, nil
	}
	if !fresh {
		return WorkspacePreferences{}, ErrUnknown
	}
	defer r.retainPlatformRejection(ctx, intent, &resultErr)
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	if err := r.guardState(ctx, tx); err != nil {
		return WorkspacePreferences{}, err
	}
	admission, err := r.admitManagedGraph(ctx, tx)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	if err := r.requireNoWorkbenchConflict(ctx, tx, "platform:user-preferences"); err != nil {
		return WorkspacePreferences{}, err
	}
	old, err := readWorkspacePreferences(ctx, tx)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	if old.Revision != expected.Revision || old.ID != nil && *old.ID != *expected.ID {
		return WorkspacePreferences{}, ErrConflict
	}
	if old.ID != nil && old.GlobalThemeKey == expected.GlobalThemeKey && old.WorkspaceSidebarVisible == expected.WorkspaceSidebarVisible && old.PanelHeadersVisible == expected.PanelHeadersVisible {
		_, err := r.finishPlatformWrite(ctx, tx, "preferences", intent, nil, commandReceipt{Outcome: "confirmed", Preferences: &old}, false)
		if err == nil {
			r.advanceLocalWriteProof(ctx, admission)
		}
		return old, err
	}
	inputs := []journalRow{{wire: "platform:user-preferences", id: *expected.ID}}
	if old.ID == nil {
		inputs = append(inputs, journalRow{wire: "platform:entity-ownership", id: *expected.ID})
	}
	inputs, err = r.captureJournalInputs(ctx, tx, inputs)
	if err != nil {
		return WorkspacePreferences{}, err
	}
	now := time.Now().Unix()
	result := expected
	result.Revision++
	if old.ID == nil {
		if err := reservePlatformID(ctx, tx, *expected.ID, "user-preferences"); err != nil {
			return WorkspacePreferences{}, err
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO platform_user_preferences (preference_id,singleton_key,revision,global_theme_key,workspace_sidebar_visible,panel_headers_visible,created_at,updated_at,deleted_at) VALUES(?,'user',?,?,?,?,?,?,NULL)", *result.ID, result.Revision, result.GlobalThemeKey, result.WorkspaceSidebarVisible, result.PanelHeadersVisible, now, now)
	} else {
		var updated int64
		if err := tx.QueryRowContext(ctx, "SELECT updated_at FROM platform_user_preferences WHERE preference_id=?", *old.ID).Scan(&updated); err != nil {
			return WorkspacePreferences{}, err
		}
		if now < updated {
			now = updated
		}
		_, err = tx.ExecContext(ctx, "UPDATE platform_user_preferences SET revision=?,global_theme_key=?,workspace_sidebar_visible=?,panel_headers_visible=?,updated_at=? WHERE preference_id=? AND revision=?", result.Revision, result.GlobalThemeKey, result.WorkspaceSidebarVisible, result.PanelHeadersVisible, now, *old.ID, old.Revision)
	}
	if err != nil {
		return WorkspacePreferences{}, err
	}
	if _, err := r.finishPlatformWrite(ctx, tx, "preferences", intent, inputs, commandReceipt{Outcome: "confirmed", Preferences: &result}, true); err != nil {
		return WorkspacePreferences{}, err
	}
	r.advanceLocalWriteProof(ctx, admission)
	return result, nil
}

// Shared platform rows and their query epoch commit together; enrolled Roots remain closed by guardState.
func (r *Root) finishPlatformWrite(ctx context.Context, tx *sql.Tx, checkpoint string, intent *platformIntent, inputs []journalRow, receipt commandReceipt, advanceEpoch bool) (string, error) {
	if advanceEpoch {
		result, err := tx.ExecContext(ctx, "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform' AND revision<?", maxSafeInteger)
		if err != nil {
			return "", err
		}
		if n, e := result.RowsAffected(); e != nil || n != 1 {
			return "", ErrIncompatible
		}
	}
	state, err := r.workspaceState(ctx, tx)
	if err != nil {
		return "", err
	}
	if receipt.Workspace != nil {
		receipt.Workspace["state"] = state
	}
	command := intent.command()
	if intent.operation == "workspace" && len(inputs) > 0 {
		var request WorkspaceChange
		if err := contract.Decode(intent.body, &request); err != nil {
			return "", err
		}
		if request.Action == "reorder" {
			command.syncRule = syncv1.WorkspaceOrderRule
		}
	}
	commit, err := r.appendLocalJournal(ctx, tx, command, receipt, inputs)
	if err != nil {
		return "", err
	}
	if err := r.insertCommandReceipt(ctx, tx, command, receipt, commit); err != nil {
		return "", err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return "", err
	}
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-"+checkpoint+"-commit") != nil {
		return "", ErrUnknown
	}
	if err := r.commitSharedState(tx); err != nil {
		return "", err
	}
	if advanceEpoch {
		r.publishState()
	}
	if r.fail != nil && r.fail("after-"+checkpoint+"-commit") != nil {
		return "", ErrUnknown
	}
	return state, nil
}

type WorkspaceSelection struct {
	ActiveWorkspaceID *string `json:"activeWorkspaceId"`
	SelectionState    string  `json:"selectionState"`
	WorkbenchState    string  `json:"workbenchState,omitempty"`
}

func (r *Root) workspaceSelection(ctx context.Context, db sqlQueryer, device string) (WorkspaceSelection, error) {
	rows, err := queryRows(ctx, db, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=128 THEN value_json END AS value_json FROM app_settings WHERE scope=? AND setting_key='activeWorkspaceId'", "device:"+device)
	if err != nil {
		return WorkspaceSelection{}, err
	}
	var id *string
	var raw any
	if len(rows) > 1 {
		return WorkspaceSelection{}, ErrIncompatible
	}
	if len(rows) == 1 {
		value, ok := rows[0].(map[string]any)["value_json"].(string)
		if !ok {
			return WorkspaceSelection{}, ErrIncompatible
		}
		var decoded string
		if json.Unmarshal([]byte(value), &decoded) != nil || !contract.IsID(decoded) {
			return WorkspaceSelection{}, ErrIncompatible
		}
		id = &decoded
		raw = value
	}
	source, err := contract.CanonicalJSON([]any{r.coreID, device, raw})
	if err != nil {
		return WorkspaceSelection{}, err
	}
	return WorkspaceSelection{ActiveWorkspaceID: id, SelectionState: digest(source)}, nil
}
func (r *Root) ReadWorkspaceSelection(ctx context.Context, device string) (WorkspaceSelection, error) {
	if !pluginDevicePattern.MatchString(device) {
		return WorkspaceSelection{}, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return WorkspaceSelection{}, err
	}
	return r.workspaceSelection(ctx, r.db["core"], device)
}
func (r *Root) SetWorkspaceSelection(ctx context.Context, device, workspace, state string) (WorkspaceSelection, error) {
	if contract.IsReadOnly(ctx) {
		return WorkspaceSelection{}, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(workspace) || !bareHashPattern.MatchString(state) {
		return WorkspaceSelection{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return WorkspaceSelection{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return WorkspaceSelection{}, err
	}
	var count int
	if err := r.db["state"].QueryRowContext(ctx, "SELECT count(*) FROM workspaces WHERE workspace_id=? AND deleted_at IS NULL", workspace).Scan(&count); err != nil {
		return WorkspaceSelection{}, err
	}
	if count != 1 {
		return WorkspaceSelection{}, ErrNotFound
	}
	workbenchState, err := r.workspaceState(ctx, r.db["state"])
	if err != nil {
		return WorkspaceSelection{}, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return WorkspaceSelection{}, err
	}
	defer tx.Rollback()
	old, err := r.workspaceSelection(ctx, tx, device)
	if err != nil {
		return WorkspaceSelection{}, err
	}
	if old.SelectionState != state {
		return WorkspaceSelection{}, ErrConflict
	}
	if old.ActiveWorkspaceID != nil && *old.ActiveWorkspaceID == workspace {
		old.WorkbenchState = workbenchState
		return old, nil
	}
	raw, err := contract.MarshalJSON(workspace)
	if err != nil {
		return WorkspaceSelection{}, err
	}
	if _, err := tx.ExecContext(ctx, "INSERT INTO app_settings (scope,setting_key,value_json,updated_at) VALUES(?,'activeWorkspaceId',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(raw), time.Now().Unix()); err != nil {
		return WorkspaceSelection{}, err
	}
	result, err := r.workspaceSelection(ctx, tx, device)
	if err != nil {
		return WorkspaceSelection{}, err
	}
	if ctx.Err() != nil || r.closed.Load() || r.fail != nil && r.fail("before-workspace-selection-commit") != nil {
		return WorkspaceSelection{}, ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return WorkspaceSelection{}, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-workspace-selection-commit") != nil {
		return WorkspaceSelection{}, ErrUnknown
	}
	result.WorkbenchState = workbenchState
	return result, nil
}
