package storage

import (
	"context"
	"database/sql"
	"errors"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const workspaceCapacity = syncv1.MaxWorkspaces
const panelCapacity = syncv1.MaxWorkspacePanels

type Workspace struct {
	ID         string `json:"id"`
	Name       string `json:"name"`
	Conflicted bool   `json:"conflicted,omitempty"`
}
type WorkspacePanel struct {
	WorkspaceID string `json:"workspaceId"`
	PanelID     string `json:"panelId"`
	ModuleKey   string `json:"moduleKey"`
	ViewKey     string `json:"viewKey"`
	Conflicted  bool   `json:"conflicted,omitempty"`
}
type Workbench struct {
	Preferences           WorkspacePreferences `json:"preferences"`
	State                 string               `json:"state"`
	Workspaces            []Workspace          `json:"workspaces"`
	Panels                []WorkspacePanel     `json:"panels"`
	PreferencesConflicted bool                 `json:"preferencesConflicted,omitempty"`
	ConflictCount         int64                `json:"conflictCount,omitempty"`
}
type WorkspaceChange struct {
	RequestID   string   `json:"requestId"`
	State       string   `json:"state"`
	Action      string   `json:"action"`
	WorkspaceID string   `json:"workspaceId"`
	PanelID     string   `json:"panelId,omitempty"`
	ModuleKey   string   `json:"moduleKey,omitempty"`
	ViewKey     string   `json:"viewKey,omitempty"`
	Name        string   `json:"name,omitempty"`
	Order       []string `json:"order,omitempty"`
}

func workspaceName(name string) bool {
	return utf8.ValidString(name) && strings.TrimSpace(name) != "" && len(name) <= 4096
}

func initializeWelcomeWorkspace(tx *sql.Tx, now int64) error {
	ctx := context.Background()
	workspace, err := contract.NewID()
	if err != nil {
		return err
	}
	panel, err := contract.NewID()
	if err != nil {
		return err
	}
	if err := reservePlatformID(ctx, tx, workspace, "workspace"); err != nil {
		return err
	}
	if err := reservePlatformID(ctx, tx, panel, "workspace-panel"); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, "INSERT INTO workspaces VALUES(?,?,NULL,?,?,?,NULL)", workspace, "开始使用", 0, now, now); err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO workspace_panels VALUES(?,?,?,?,?,?,NULL)", panel, workspace, "welcome", "main", now, now)
	return err
}
func (r *Root) workspaceState(ctx context.Context, db sqlQueryer) (string, error) {
	rows, err := queryRows(ctx, db, "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key='platform'")
	if err != nil || len(rows) != 1 {
		return "", errors.Join(ErrIncompatible, err)
	}
	row := rows[0].(map[string]any)
	epoch, ok := row["context_epoch"].(string)
	revision, valid := sqlInteger(row["revision"])
	if !ok || !contract.IsID(epoch) || !valid || revision < 0 || revision > maxSafeInteger {
		return "", ErrIncompatible
	}
	raw, err := contract.CanonicalJSON([]any{r.coreID, r.stateID, epoch, revision})
	if err != nil {
		return "", err
	}
	return digest(raw), nil
}

// ReadWorkbench is trusted platform composition, never a plugin Root or SQL capability.
func (r *Root) ReadWorkbench(ctx context.Context) (Workbench, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	result := Workbench{Workspaces: []Workspace{}, Panels: []WorkspacePanel{}}
	if err := r.pluginRegistryCurrent(); err != nil {
		return result, err
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return result, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return result, err
	}
	if _, err := r.admitManagedGraph(ctx, tx); err != nil {
		return result, err
	}
	result.Preferences, err = readWorkspacePreferences(ctx, tx)
	if err != nil {
		return result, err
	}
	result.State, err = r.workspaceState(ctx, tx)
	if err != nil {
		return result, err
	}
	conflicts, err := r.workbenchConflicts(ctx, tx)
	if err != nil {
		return result, err
	}
	result.ConflictCount = int64(len(conflicts))
	for key := range conflicts {
		if key[0] == "platform:user-preferences" {
			result.PreferencesConflicted = true
		}
	}
	rows, err := queryRows(ctx, tx, "SELECT workspace_id,name FROM workspaces WHERE deleted_at IS NULL ORDER BY sort_order,created_at,workspace_id LIMIT 129")
	if err != nil {
		return result, err
	}
	if len(rows) > 128 {
		return result, ErrBodyTooLarge
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		result.Workspaces = append(result.Workspaces, Workspace{ID: row["workspace_id"].(string), Name: row["name"].(string), Conflicted: conflicts[[2]string{"platform:workspace", row["workspace_id"].(string)}]})
	}
	rows, err = queryRows(ctx, tx, "SELECT p.workspace_id,p.panel_id,p.module_key,p.view_key FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id WHERE p.deleted_at IS NULL AND w.deleted_at IS NULL ORDER BY p.created_at,p.panel_id LIMIT 2049")
	if err != nil {
		return result, err
	}
	if len(rows) > 2048 {
		return result, ErrBodyTooLarge
	}
	for _, raw := range rows {
		row := raw.(map[string]any)
		result.Panels = append(result.Panels, WorkspacePanel{WorkspaceID: row["workspace_id"].(string), PanelID: row["panel_id"].(string), ModuleKey: row["module_key"].(string), ViewKey: row["view_key"].(string), Conflicted: conflicts[[2]string{"platform:workspace-panel", row["panel_id"].(string)}] || conflicts[[2]string{"platform:workspace", row["workspace_id"].(string)}]})
	}
	return result, r.guardState(ctx, tx)
}

func validateWorkspaceChange(request WorkspaceChange) error {
	if !contract.IsID(request.RequestID) || request.Action != "reorder" && !contract.IsID(request.WorkspaceID) || !bareHashPattern.MatchString(request.State) {
		return errors.New("invalid_argument")
	}
	if request.Action != "reorder" && request.Order != nil {
		return errors.New("invalid_argument")
	}
	switch request.Action {
	case "reorder":
		if request.WorkspaceID != "" || request.Name != "" || request.PanelID != "" || request.ModuleKey != "" || request.ViewKey != "" || len(request.Order) < 1 || len(request.Order) > 128 {
			return errors.New("invalid_argument")
		}
		seen := map[string]bool{}
		for _, id := range request.Order {
			if !contract.IsID(id) || seen[id] {
				return errors.New("invalid_argument")
			}
			seen[id] = true
		}
	case "create", "rename":
		if !workspaceName(request.Name) || request.PanelID != "" || request.ModuleKey != "" || request.ViewKey != "" {
			return errors.New("invalid_argument")
		}
	case "remove", "clearPanels":
		if request.Name != "" || request.PanelID != "" || request.ModuleKey != "" || request.ViewKey != "" {
			return errors.New("invalid_argument")
		}
	case "createPanel":
		if !contract.IsID(request.PanelID) || !contract.PluginKey(request.ModuleKey) || !contract.PluginKey(request.ViewKey) || request.Name != "" {
			return errors.New("invalid_argument")
		}
	case "removePanel":
		if !contract.IsID(request.PanelID) || request.ModuleKey != "" || request.ViewKey != "" || request.Name != "" {
			return errors.New("invalid_argument")
		}
	default:
		return errors.New("invalid_argument")
	}
	return nil
}

func (r *Root) ChangeWorkspace(ctx context.Context, device string, request WorkspaceChange) (_ map[string]string, resultErr error) {
	if err := r.RequireRuntime(); err != nil {
		return nil, err
	}
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) {
		return nil, errors.New("invalid_argument")
	}
	if err := validateWorkspaceChange(request); err != nil {
		return nil, err
	}

	intent, err := newPlatformIntent(request.RequestID, device, "workspace", request)
	if err != nil {
		return nil, err
	}
	if err := contract.Decode(intent.body, &request); err != nil {
		return nil, err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return nil, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	receipt, fresh, err := r.beginPlatformCommand(ctx, intent)
	if err != nil {
		return nil, err
	}
	if receipt != nil {
		if receipt.Outcome == "rejected" {
			return nil, platformCommandError(*receipt.Error)
		}
		return receipt.Workspace, nil
	}
	if !fresh {
		return nil, ErrUnknown
	}
	defer r.retainPlatformRejection(ctx, intent, &resultErr)
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	if err := r.guardState(ctx, tx); err != nil {
		return nil, err
	}
	admission, err := r.admitManagedGraph(ctx, tx)
	if err != nil {
		return nil, err
	}
	state, err := r.workspaceState(ctx, tx)
	if err != nil {
		return nil, err
	}
	if state != request.State {
		return nil, ErrConflict
	}
	if request.Action == "reorder" {
		if err := r.requireNoWorkbenchConflict(ctx, tx, "platform:workspace"); err != nil {
			return nil, err
		}
	} else {
		if err := r.requireNoSharedConflict(ctx, tx, "platform:workspace", request.WorkspaceID); err != nil {
			return nil, err
		}
		if request.PanelID != "" {
			if err := r.requireNoSharedConflict(ctx, tx, "platform:workspace-panel", request.PanelID); err != nil {
				return nil, err
			}
		}
	}
	now := time.Now().Unix()
	if now < 0 || now > maxSQLTime {
		return nil, ErrIncompatible
	}
	if request.Action != "create" && request.Action != "reorder" {
		var updated int64
		if err := tx.QueryRowContext(ctx, "SELECT updated_at FROM workspaces WHERE workspace_id=? AND deleted_at IS NULL", request.WorkspaceID).Scan(&updated); errors.Is(err, sql.ErrNoRows) {
			return nil, ErrNotFound
		} else if err != nil {
			return nil, err
		}
		if now < updated {
			now = updated
		}
	}
	inputs := []journalRow{}
	if request.Action != "reorder" && request.Action != "clearPanels" {
		inputs = append(inputs, journalRow{wire: "platform:workspace", id: request.WorkspaceID})
		if request.Action == "create" {
			inputs = append(inputs, journalRow{wire: "platform:entity-ownership", id: request.WorkspaceID})
		}
		if request.Action == "createPanel" || request.Action == "removePanel" {
			inputs = append(inputs, journalRow{wire: "platform:workspace-panel", id: request.PanelID})
			if request.Action == "createPanel" {
				inputs = append(inputs, journalRow{wire: "platform:entity-ownership", id: request.PanelID})
			}
		}
	}
	inputs, err = r.captureJournalInputs(ctx, tx, inputs)
	if err != nil {
		return nil, err
	}
	captureOrder := func(rows []workspaceOrderRow) error {
		keys := make([]journalRow, 0, len(rows))
		for _, row := range rows {
			keys = append(keys, journalRow{wire: "platform:workspace", id: row.id})
		}
		captured, err := r.captureJournalInputs(ctx, tx, keys)
		if err != nil {
			return err
		}
		inputs = append(inputs, captured...)
		return nil
	}
	advanceEpoch := true
	switch request.Action {
	case "create":
		var count int64
		if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM workspaces WHERE deleted_at IS NULL").Scan(&count); err != nil {
			return nil, err
		}
		if count >= workspaceCapacity {
			return nil, ErrBodyTooLarge
		}
		if err := reservePlatformID(ctx, tx, request.WorkspaceID, "workspace"); err != nil {
			return nil, err
		}
		var last int64
		if err := tx.QueryRowContext(ctx, "SELECT COALESCE(MAX(sort_order),-1) FROM workspaces WHERE deleted_at IS NULL").Scan(&last); err != nil {
			return nil, err
		}
		if last == maxSafeInteger {
			rows, e := orderedWorkspaces(ctx, tx)
			if e != nil {
				return nil, e
			}
			if e = captureOrder(rows); e != nil {
				return nil, e
			}
			if e = saveWorkspaceOrder(ctx, tx, rows, now); e != nil {
				return nil, e
			}
			last = int64(len(rows)) - 1
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO workspaces VALUES(?,?,NULL,?,?,?,NULL)", request.WorkspaceID, strings.TrimSpace(request.Name), last+1, now, now)
	case "reorder":
		rows, e := orderedWorkspaces(ctx, tx)
		if e != nil {
			return nil, e
		}
		if len(rows) != len(request.Order) {
			return nil, ErrConflict
		}
		byID := map[string]workspaceOrderRow{}
		same := true
		for i, row := range rows {
			byID[row.id] = row
			same = same && row.id == request.Order[i]
		}
		next := make([]workspaceOrderRow, 0, len(rows))
		for _, id := range request.Order {
			row, ok := byID[id]
			if !ok {
				return nil, ErrConflict
			}
			next = append(next, row)
		}
		if same {
			result := map[string]string{"state": state, "workspaceId": "", "panelId": ""}
			_, err := r.finishPlatformWrite(ctx, tx, "workspace", intent, inputs, commandReceipt{Outcome: "confirmed", Workspace: result}, false)
			if err == nil {
				r.advanceLocalWriteProof(ctx, admission)
			}
			return result, err
		}
		if e = captureOrder(rows); e != nil {
			return nil, e
		}
		err = saveWorkspaceOrder(ctx, tx, next, now)
	case "rename":
		_, err = tx.ExecContext(ctx, "UPDATE workspaces SET name=?,updated_at=? WHERE workspace_id=? AND deleted_at IS NULL", strings.TrimSpace(request.Name), now, request.WorkspaceID)
	case "remove":
		_, err = tx.ExecContext(ctx, "UPDATE workspaces SET deleted_at=?,updated_at=? WHERE workspace_id=? AND deleted_at IS NULL", now, now, request.WorkspaceID)
	case "clearPanels":
		advanceEpoch, err = r.clearWorkspacePanels(ctx, tx, request, now)
	case "createPanel":
		if err := r.admitNewPanel(ctx, tx, device, request.WorkspaceID, request.ModuleKey, request.ViewKey); err != nil {
			return nil, err
		}
		if err := reservePlatformID(ctx, tx, request.PanelID, "workspace-panel"); err != nil {
			return nil, err
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO workspace_panels VALUES(?,?,?,?,?,?,NULL)", request.PanelID, request.WorkspaceID, request.ModuleKey, request.ViewKey, now, now)
	case "removePanel":
		var updated int64
		if err := tx.QueryRowContext(ctx, "SELECT updated_at FROM workspace_panels WHERE workspace_id=? AND panel_id=? AND deleted_at IS NULL", request.WorkspaceID, request.PanelID).Scan(&updated); errors.Is(err, sql.ErrNoRows) {
			return nil, ErrNotFound
		} else if err != nil {
			return nil, err
		}
		if now < updated {
			now = updated
		}
		_, err = tx.ExecContext(ctx, "UPDATE workspace_panels SET updated_at=?,deleted_at=? WHERE workspace_id=? AND panel_id=? AND deleted_at IS NULL", now, now, request.WorkspaceID, request.PanelID)
	}
	if err != nil {
		return nil, err
	}
	// Workspace writes touch only checked workspace rows and their reserved identities.
	result := map[string]string{"state": state, "workspaceId": request.WorkspaceID, "panelId": request.PanelID}
	_, err = r.finishPlatformWrite(ctx, tx, "workspace", intent, inputs, commandReceipt{Outcome: "confirmed", Workspace: result}, advanceEpoch)
	if err != nil {
		return nil, err
	}
	r.advanceLocalWriteProof(ctx, admission)
	return result, nil
}

func (r *Root) admitNewPanel(ctx context.Context, tx *sql.Tx, device, workspace, module, viewKey string) error {
	records, err := r.pluginInstallations(ctx, device)
	if err != nil {
		return err
	}
	for _, record := range records {
		if record.Key() != module || !record.Installed() || !record.Enabled() {
			continue
		}
		declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
		if err != nil {
			return err
		}
		for _, view := range declaration.Views {
			if view.Key != viewKey || !slices.Contains(view.Hosts, "desktopCanvas") {
				continue
			}
			if err := r.requirePluginStorage(declaration); err != nil {
				return err
			}
			if err := validatePanelCapacity(ctx, tx, workspace, declaration, view); err != nil {
				return err
			}
			var total int64
			if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id WHERE p.deleted_at IS NULL AND w.deleted_at IS NULL").Scan(&total); err != nil {
				return err
			}
			if total >= panelCapacity {
				return ErrBodyTooLarge
			}
			return nil
		}
	}
	return ErrForbidden
}

func validateWorkspaceGraph(db sqlQueryer, owned func(string, string) bool) (int, error) {
	workspaces, err := tableRecords(db, "workspaces", "workspace_id")
	if err != nil {
		return 0, err
	}
	panels, err := tableRecords(db, "workspace_panels", "panel_id")
	if err != nil {
		return 0, err
	}
	active := 0
	for id, row := range workspaces {
		if row["deleted_at"] == nil {
			active++
		}
		name, ok := row["name"].(string)
		order, valid := sqlInteger(row["sort_order"])
		if !owned(id, "workspace") || !ok || !workspaceName(name) || !valid || order < 0 || order > maxSafeInteger || !validRecordTimes(row) {
			return 0, ErrIncompatible
		}
		if icon, ok := optionalText(row["icon_key"]); !ok || icon != nil && (!utf8.ValidString(*icon) || len(*icon) > 4096) {
			return 0, ErrIncompatible
		}
	}
	if active > workspaceCapacity {
		return 0, ErrIncompatible
	}
	activePanels := 0
	for id, row := range panels {
		workspace, ok := row["workspace_id"].(string)
		module, m := row["module_key"].(string)
		view, v := row["view_key"].(string)
		if !owned(id, "workspace-panel") || !ok || workspaces[workspace] == nil || !m || !v || !contract.PluginKey(module) || !contract.PluginKey(view) || !validRecordTimes(row) {
			return 0, ErrIncompatible
		}
		if row["deleted_at"] == nil && workspaces[workspace]["deleted_at"] == nil {
			activePanels++
		}
	}
	if activePanels > panelCapacity {
		return 0, ErrIncompatible
	}
	return len(workspaces) + len(panels), nil
}

// RequireWorkspacePanel checks the retained entity; knowing its UUID never grants a View.
func (r *Root) RequireWorkspacePanel(ctx context.Context, module string, identity DialogIdentity) error {
	if !contract.PluginKey(module) || !contract.IsID(identity.WorkspaceID) || !contract.IsID(identity.PanelID) || !contract.PluginKey(identity.ViewKey) {
		return ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.requireWorkspacePanel(ctx, module, identity)
}
func (r *Root) requireWorkspacePanel(ctx context.Context, module string, identity DialogIdentity) error {
	if r.closed.Load() {
		return ErrForbidden
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	var count int
	if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id JOIN entity_ownerships o ON o.entity_id=p.panel_id WHERE p.panel_id=? AND p.workspace_id=? AND p.module_key=? AND p.view_key=? AND p.deleted_at IS NULL AND w.deleted_at IS NULL AND o.data_class='platform' AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.container_entity_id IS NULL AND o.purged_at IS NULL", identity.PanelID, identity.WorkspaceID, module, identity.ViewKey).Scan(&count); err != nil {
		return err
	}
	if count != 1 {
		return ErrForbidden
	}
	if err := r.requireNoSharedConflict(ctx, tx, "platform:workspace", identity.WorkspaceID); err != nil {
		return err
	}
	return r.requireNoSharedConflict(ctx, tx, "platform:workspace-panel", identity.PanelID)
}
