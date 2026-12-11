package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

var ErrSystemActionPending = errors.New("system_action_pending")

// SystemAction is device-local execution evidence, never replicated business state.
type SystemAction struct {
	RequestID    string          `json:"requestId"`
	InvocationID string          `json:"invocationId"`
	Digest       string          `json:"digest"`
	Method       string          `json:"method"`
	Input        json.RawMessage `json:"input"`
	WorkspaceID  string          `json:"workspaceId"`
	PanelID      string          `json:"panelId"`
	ViewKey      string          `json:"viewKey"`
	CreatedAt    int64           `json:"createdAt"`
	UpdatedAt    int64           `json:"updatedAt"`
	State        string          `json:"state"`
	Error        string          `json:"error"`
	Observed     bool            `json:"observed"`
}
type systemActionEnvelope struct {
	Format         int            `json:"format"`
	Owner          string         `json:"owner"`
	InstallationID string         `json:"installationId"`
	Actions        []SystemAction `json:"actions"`
}

type ResourceActionInput struct {
	Slot            string `json:"slot"`
	EntryKey        string `json:"entryKey"`
	AuthorizationID string `json:"authorizationId"`
}

func validSystemActionInput(method string, input json.RawMessage) bool {
	if method == "system.files.open" {
		var args FileOpenRequest
		return len(input) <= 16384 && contract.Decode(input, &args) == nil && ValidFileOpenRequest(args)
	}
	if method == "system.resources.open" || method == "system.resources.menu" {
		var args ResourceActionInput
		return len(input) <= 16384 && contract.Decode(input, &args) == nil && contract.PluginKey(args.Slot) && platform.ResourceEntryKey(args.EntryKey) && contract.IsID(args.AuthorizationID)
	}
	var fields map[string]string
	if len(input) > 16384 || contract.Decode(input, &fields) != nil || len(fields) != 1 {
		return false
	}
	switch method {
	case "system.programs.open", "system.programs.menu":
		return contract.IsID(fields["targetId"])
	case "system.desktop.open", "system.desktop.menu":
		return platform.ValidSystemText(fields["entryKey"], 2048)
	case "system.applications.open":
		return platform.ValidSystemText(fields["applicationKey"], 2048)
	case "system.links.open":
		return platform.ValidLink(fields["uri"])
	}
	return false
}
func (r *Root) readSystemActions(ctx context.Context, query interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, record *PluginInstallation) ([]SystemAction, *string, error) {
	var source sql.NullString
	err := query.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=1048576 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+record.device, "plugin-system-actions:"+record.id).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return []SystemAction{}, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	if !source.Valid {
		return nil, nil, ErrIncompatible
	}
	var envelope systemActionEnvelope
	if contract.Decode([]byte(source.String), &envelope) != nil || envelope.Format != 1 || envelope.Owner != record.key || envelope.InstallationID != record.id || envelope.Actions == nil || len(envelope.Actions) > 64 {
		return nil, nil, ErrIncompatible
	}
	canonical, err := contract.MarshalJSON(envelope)
	if err != nil || !bytes.Equal(canonical, []byte(source.String)) {
		return nil, nil, ErrIncompatible
	}
	seen := map[string]bool{}
	for _, a := range envelope.Actions {
		if !contract.IsID(a.RequestID) || !contract.IsID(a.InvocationID) || seen[a.RequestID] || !bareHashPattern.MatchString(a.Digest) || !contract.IsID(a.WorkspaceID) || !contract.IsID(a.PanelID) || !contract.PluginKey(a.ViewKey) || a.CreatedAt < 1 || a.UpdatedAt < a.CreatedAt || a.UpdatedAt > 9007199254740991 || !validSystemActionInput(a.Method, a.Input) {
			return nil, nil, ErrIncompatible
		}
		if a.State == "accepted" && a.Error != "" || a.State == "unknown" && a.Error != ErrUnknown.Error() || a.State == "rejected" && !jobErrorPattern.MatchString(a.Error) || a.State != "accepted" && a.State != "unknown" && a.State != "rejected" {
			return nil, nil, ErrIncompatible
		}
		seen[a.RequestID] = true
	}
	return envelope.Actions, &source.String, nil
}
func (r *Root) changeSystemActions(ctx context.Context, record *PluginInstallation, guard func(*sql.Tx) error, update func([]SystemAction) ([]SystemAction, bool, error)) (resultErr error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if record == nil {
		return ErrForbidden
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if guard != nil {
		if err := guard(tx); err != nil {
			return err
		}
	}
	actions, previous, err := r.readSystemActions(ctx, tx, record)
	if err != nil {
		return err
	}
	actions, changed, err := update(actions)
	if err != nil {
		return err
	}
	if !changed {
		return nil
	}
	encoded, err := contract.MarshalJSON(systemActionEnvelope{1, record.key, record.id, actions})
	if err != nil {
		return err
	}
	if len(encoded) > 1048576 {
		return ErrBodyTooLarge
	}
	if guard != nil {
		if err := guard(tx); err != nil {
			return err
		}
	}
	attempted := false
	defer func() {
		if attempted && resultErr != nil {
			resultErr = errors.Join(ErrUnknown, resultErr)
		}
	}()
	scope, key := "device:"+record.device, "plugin-system-actions:"+record.id
	attempted = true
	var write sql.Result
	if previous == nil {
		write, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?)", scope, key, string(encoded), time.Now().Unix(), scope, key)
	} else {
		write, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(encoded), time.Now().Unix(), scope, key, *previous)
	}
	if err != nil {
		return err
	}
	count, err := write.RowsAffected()
	if err != nil || count != 1 {
		return errors.Join(ErrConflict, err)
	}
	if r.fail != nil {
		if err := r.fail("system-action-written"); err != nil {
			return err
		}
	}
	_, actual, err := r.readSystemActions(ctx, tx, record)
	if err != nil || actual == nil || *actual != string(encoded) {
		return errors.Join(ErrIncompatible, err)
	}
	if guard != nil {
		if err := guard(tx); err != nil {
			return err
		}
	}
	if err := tx.Commit(); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("system-action-committed"); err != nil {
			return err
		}
	}
	return nil
}
func (s *Session) BeginSystemAction(ctx context.Context, invocation, method string, input json.RawMessage, identity DialogIdentity) (*SystemAction, error) {
	action, _, err := s.beginSystemAction(ctx, invocation, method, input, identity, false)
	return action, err
}

func (s *Session) BeginExplicitSystemAction(ctx context.Context, invocation, method string, input json.RawMessage, identity DialogIdentity) (*SystemAction, bool, error) {
	return s.beginSystemAction(ctx, invocation, method, input, identity, true)
}

func (s *Session) beginSystemAction(ctx context.Context, invocation, method string, input json.RawMessage, identity DialogIdentity, once bool) (*SystemAction, bool, error) {
	if s.selection == nil || contract.IsReadOnly(ctx) || !contract.IsID(invocation) || !validSystemActionInput(method, input) || !contract.IsID(identity.WorkspaceID) || !contract.IsID(identity.PanelID) || !contract.PluginKey(identity.ViewKey) {
		return nil, false, ErrForbidden
	}
	normalized, err := contract.NormalizeJSON(input)
	if err != nil {
		return nil, false, err
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, false, err
	}
	now := time.Now().UnixMilli()
	action := SystemAction{id, invocation, s.selection.digest, method, normalized, identity.WorkspaceID, identity.PanelID, identity.ViewKey, now, now, "unknown", ErrUnknown.Error(), false}
	guard := func(tx *sql.Tx) error {
		if tx == nil {
			if err := ctx.Err(); err != nil {
				return err
			}
			return s.Current()
		}
		if err := s.currentSelection(ctx, tx); err != nil {
			return err
		}
		declaration, err := contract.DecodePluginDeclaration(s.selection.descriptor)
		capability := method
		switch method {
		case "system.resources.menu":
			capability = "system.resources.context-menu"
		case "system.desktop.menu":
			capability = "system.desktop.context-menu"
		case "system.programs.menu":
			capability = "system.programs.context-menu"
		}
		if err != nil || !slices.Contains(declaration.RequiredCapabilities, capability) {
			return ErrForbidden
		}
		if method == "system.resources.open" || method == "system.resources.menu" {
			var args ResourceActionInput
			if contract.Decode(normalized, &args) != nil {
				return ErrForbidden
			}
			if err := s.resourceSelection(ctx, tx, identity, args.Slot, false); err != nil {
				return err
			}
			grant, _, err := s.readResourceBinding(ctx, tx, identity, args.Slot)
			if err != nil {
				return err
			}
			if grant == nil || grant.AuthorizationID != args.AuthorizationID {
				return ErrForbidden
			}
		}
		return nil
	}
	replayed := false
	err = s.root.changeSystemActions(ctx, s.selection, guard, func(actions []SystemAction) ([]SystemAction, bool, error) {
		if once {
			for _, previous := range actions {
				if previous.InvocationID != invocation {
					continue
				}
				if previous.Method != method || previous.Digest != action.Digest || !bytes.Equal(previous.Input, normalized) ||
					previous.WorkspaceID != identity.WorkspaceID || previous.PanelID != identity.PanelID || previous.ViewKey != identity.ViewKey {
					return nil, false, ErrConflict
				}
				action, replayed = previous, true
				return actions, false, nil
			}
		}
		for _, previous := range actions {
			if !previous.Observed && (previous.InvocationID != invocation || previous.State == "unknown") {
				return nil, false, ErrSystemActionPending
			}
		}
		if len(actions) >= 64 {
			actions = slices.DeleteFunc(actions, func(a SystemAction) bool { return a.Observed && a.State != "unknown" })
		}
		if len(actions) >= 64 {
			return nil, false, ErrBodyTooLarge
		}
		return append(actions, action), true, nil
	})
	if err != nil {
		return nil, false, err
	}
	if err := guard(nil); err != nil {
		return nil, false, errors.Join(ErrUnknown, err)
	}
	return &action, replayed, nil
}

// CompleteSystemAction records a physical result even after the View has been revoked.
func (r *Root) CompleteSystemAction(ctx context.Context, record *PluginInstallation, requestID, state, code string) error {
	if !contract.IsID(requestID) || state != "accepted" && state != "rejected" || state == "accepted" && code != "" || state == "rejected" && !jobErrorPattern.MatchString(code) {
		return ErrForbidden
	}
	return r.changeSystemActions(ctx, record, nil, func(actions []SystemAction) ([]SystemAction, bool, error) {
		for i := range actions {
			a := &actions[i]
			if a.RequestID != requestID {
				continue
			}
			if a.State != "unknown" {
				if a.State == state && a.Error == code {
					return actions, false, nil
				}
				return nil, false, ErrConflict
			}
			a.State = state
			a.Error = code
			a.UpdatedAt = max(a.CreatedAt, time.Now().UnixMilli())
			return actions, true, nil
		}
		return nil, false, ErrNotFound
	})
}
func (r *Root) SystemActions(ctx context.Context, record *PluginInstallation) ([]SystemAction, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if record == nil {
		return nil, ErrForbidden
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	actions, _, err := r.readSystemActions(ctx, r.db["core"], record)
	return actions, err
}

// ObserveSystemActions requires Host owner authority; unknown evidence is retained.
func (r *Root) ObserveSystemActions(ctx context.Context, record *PluginInstallation, requestIDs []string, allowUnknown bool) error {
	if contract.IsReadOnly(ctx) || len(requestIDs) < 1 || len(requestIDs) > 64 {
		return ErrForbidden
	}
	wanted := map[string]bool{}
	for _, id := range requestIDs {
		if !contract.IsID(id) || wanted[id] {
			return ErrForbidden
		}
		wanted[id] = true
	}
	return r.changeSystemActions(ctx, record, nil, func(actions []SystemAction) ([]SystemAction, bool, error) {
		found := 0
		changed := false
		for i := range actions {
			a := &actions[i]
			if !wanted[a.RequestID] {
				continue
			}
			if a.State == "unknown" && !allowUnknown {
				return nil, false, ErrUnknown
			}
			found++
			if !a.Observed {
				a.Observed = true
				a.UpdatedAt = max(a.CreatedAt, time.Now().UnixMilli())
				changed = true
			}
		}
		if found != len(wanted) {
			return nil, false, ErrNotFound
		}
		return actions, changed, nil
	})
}
