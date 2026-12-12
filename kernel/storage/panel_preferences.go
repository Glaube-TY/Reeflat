package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type PanelPreferences struct {
	Value json.RawMessage `json:"value"`
	State string          `json:"state"`
}

func (id DialogIdentity) preferenceKey(installation string) string {
	if id.Mobile() {
		return id.Mount() + ":" + installation + ":" + id.ViewKey + ":" + id.CardID()
	}
	return "panel:" + installation + ":" + id.PanelID + ":" + id.ViewKey
}

func (s *Session) panelPreferences(ctx context.Context, db stateReader, panel DialogIdentity) (PanelPreferences, error) {
	if s.selection == nil || !panel.Valid() {
		return PanelPreferences{}, ErrForbidden
	}
	if err := s.currentSelection(ctx, db); err != nil {
		return PanelPreferences{}, err
	}
	if !panel.Mobile() {
		if err := s.root.requireWorkspacePanel(ctx, s.owner, panel); err != nil {
			return PanelPreferences{}, err
		}
	}
	key := panel.preferenceKey(s.selection.id)
	var body string
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=4096 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+s.selection.device, key).Scan(&body)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return PanelPreferences{}, err
	}
	value := json.RawMessage(`{}`)
	if err == nil {
		var object map[string]any
		if contract.Decode([]byte(body), &object) != nil || object == nil {
			return PanelPreferences{}, ErrIncompatible
		}
		canonical, e := contract.CanonicalJSON(object)
		if e != nil || string(canonical) != body {
			return PanelPreferences{}, ErrIncompatible
		}
		value = canonical
	}
	instance := panel.PanelID
	if panel.Mobile() {
		instance = key
	}
	encoded, err := contract.CanonicalJSON([]any{s.root.coreID, s.selection.id, s.selection.device, instance, panel.ViewKey, body})
	if err != nil {
		return PanelPreferences{}, err
	}
	return PanelPreferences{value, digest(encoded)}, nil
}
func (s *Session) ReadPanelPreferences(ctx context.Context, panel DialogIdentity) (PanelPreferences, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if err := s.root.pluginRegistryCurrent(); err != nil {
		return PanelPreferences{}, err
	}
	return s.panelPreferences(ctx, s.root.db["core"], panel)
}
func (s *Session) SetPanelPreferences(ctx context.Context, panel DialogIdentity, state string, value json.RawMessage) (PanelPreferences, error) {
	if contract.IsReadOnly(ctx) || !bareHashPattern.MatchString(state) || len(value) > 4096 {
		return PanelPreferences{}, ErrForbidden
	}
	var object map[string]any
	if contract.Decode(value, &object) != nil || object == nil {
		return PanelPreferences{}, ErrIncompatible
	}
	canonical, err := contract.CanonicalJSON(object)
	if err != nil {
		return PanelPreferences{}, err
	}
	if len(canonical) > 4096 {
		return PanelPreferences{}, ErrBodyTooLarge
	}
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if err := s.root.pluginRegistryCurrent(); err != nil {
		return PanelPreferences{}, err
	}
	tx, err := s.root.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return PanelPreferences{}, err
	}
	defer tx.Rollback()
	before, err := s.panelPreferences(ctx, tx, panel)
	if err != nil {
		return PanelPreferences{}, err
	}
	if state != before.State {
		return PanelPreferences{}, ErrConflict
	}
	if string(before.Value) == string(canonical) {
		return before, nil
	}
	key := panel.preferenceKey(s.selection.id)
	if _, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+s.selection.device, key, string(canonical), time.Now().Unix()); err != nil {
		return PanelPreferences{}, err
	}
	result, err := s.panelPreferences(ctx, tx, panel)
	if err != nil {
		return PanelPreferences{}, err
	}
	if err = tx.Commit(); err != nil {
		return PanelPreferences{}, errors.Join(ErrUnknown, err)
	}
	return result, nil
}
