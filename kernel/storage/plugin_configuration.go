package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type ConfigurationSnapshot struct {
	Revision  int64          `json:"revision"`
	RequestID *string        `json:"requestId"`
	Values    map[string]any `json:"values"`
}
type ConfigurationWriteRequest struct {
	RequestID string         `json:"requestId"`
	Revision  int64          `json:"revision"`
	Values    map[string]any `json:"values"`
}

func (s *Session) ConfigurationAllowed() bool { return len(s.configuration) > 0 && s.Current() == nil }
func (s *Session) configurationValues(values map[string]any) ([]byte, error) {
	if len(s.configuration) == 0 {
		return nil, ErrForbidden
	}
	if len(values) != len(s.configuration) {
		return nil, errors.New("invalid_argument")
	}
	output := []byte{'{'}
	for i, field := range s.configuration {
		if !field.Accepts(values[field.Key]) {
			return nil, errors.New("invalid_argument")
		}
		key, err := contract.CanonicalJSON(field.Key)
		if err != nil {
			return nil, err
		}
		value, err := contract.CanonicalJSON(values[field.Key])
		if err != nil {
			return nil, err
		}
		if i > 0 {
			output = append(output, ',')
		}
		output = append(output, key...)
		output = append(output, ':')
		output = append(output, value...)
	}
	return append(output, '}'), nil
}
func (s *Session) configurationGuard() error {
	if !s.ConfigurationAllowed() {
		return ErrForbidden
	}
	return s.root.pluginRegistryCurrent()
}
func (s *Session) readConfiguration(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) (ConfigurationSnapshot, *string, error) {
	var raw sql.NullString
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=16384 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+s.selection.device, "plugin-configuration:"+s.installation).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		values := map[string]any{}
		for _, field := range s.configuration {
			values[field.Key] = field.Initial
		}
		return ConfigurationSnapshot{Values: values}, nil, nil
	}
	if err != nil {
		return ConfigurationSnapshot{}, nil, err
	}
	if !raw.Valid {
		return ConfigurationSnapshot{}, nil, ErrIncompatible
	}
	var stored struct {
		Format         int    `json:"format"`
		Owner          string `json:"owner"`
		InstallationID string `json:"installationId"`
		ConfigurationSnapshot
	}
	source := []byte(raw.String)
	if contract.Decode(source, &stored) != nil || stored.Format != 1 || stored.Owner != s.owner || stored.InstallationID != s.installation || stored.Revision < 1 || stored.Revision > 9007199254740991 || stored.RequestID == nil || !contract.IsID(*stored.RequestID) {
		return ConfigurationSnapshot{}, nil, ErrIncompatible
	}
	normalized, err := contract.NormalizeJSON(source)
	if err != nil || !bytes.Equal(source, normalized) {
		return ConfigurationSnapshot{}, nil, ErrIncompatible
	}
	if stored.Values == nil {
		return ConfigurationSnapshot{}, nil, ErrIncompatible
	}
	values := make(map[string]any, len(s.configuration))
	for _, field := range s.configuration {
		value, present := stored.Values[field.Key]
		if !present {
			value = field.Initial
		}
		if !field.Accepts(value) {
			return ConfigurationSnapshot{}, nil, ErrIncompatible
		}
		values[field.Key] = value
	}
	stored.Values = values
	return stored.ConfigurationSnapshot, &raw.String, nil
}
func (s *Session) ReadConfiguration(ctx context.Context) (ConfigurationSnapshot, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.configurationGuard(); err != nil {
		return ConfigurationSnapshot{}, err
	}
	snapshot, _, err := s.readConfiguration(ctx, r.db["core"])
	if err != nil {
		return ConfigurationSnapshot{}, err
	}
	if err := s.Current(); err != nil {
		return ConfigurationSnapshot{}, err
	}
	return snapshot, nil
}
func (s *Session) WriteConfiguration(ctx context.Context, request ConfigurationWriteRequest) (snapshot ConfigurationSnapshot, changed bool, resultErr error) {
	if contract.IsReadOnly(ctx) {
		return snapshot, false, ErrForbidden
	}
	if !contract.IsID(request.RequestID) || request.Revision < 0 || request.Revision >= 9007199254740991 {
		return snapshot, false, errors.New("invalid_argument")
	}
	values, err := s.configurationValues(request.Values)
	if err != nil {
		return snapshot, false, err
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.configurationGuard(); err != nil {
		return snapshot, false, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return snapshot, false, err
	}
	defer tx.Rollback()
	attempted := false
	defer func() {
		if attempted && resultErr != nil {
			snapshot = ConfigurationSnapshot{}
			changed = false
			resultErr = errors.Join(ErrUnknown, resultErr)
		}
	}()
	if err := s.currentSelection(ctx, tx); err != nil {
		return snapshot, false, err
	}
	previous, raw, err := s.readConfiguration(ctx, tx)
	if err != nil {
		return snapshot, false, err
	}
	previousValues, err := s.configurationValues(previous.Values)
	if err != nil {
		return snapshot, false, err
	}
	if previous.RequestID != nil && *previous.RequestID == request.RequestID {
		if previous.Revision != request.Revision+1 || !bytes.Equal(previousValues, values) {
			return snapshot, false, ErrConflict
		}
		return previous, false, s.currentSelection(ctx, tx)
	}
	if previous.Revision != request.Revision {
		return snapshot, false, ErrConflict
	}
	next := ConfigurationSnapshot{Revision: request.Revision + 1, RequestID: &request.RequestID}
	if contract.Decode(values, &next.Values) != nil {
		return snapshot, false, ErrIncompatible
	}
	retainedValues := values
	if raw != nil {
		var envelope map[string]json.RawMessage
		var original map[string]any
		if contract.Decode([]byte(*raw), &envelope) != nil || contract.Decode(envelope["values"], &original) != nil || original == nil {
			return snapshot, false, ErrIncompatible
		}
		maps.Copy(original, next.Values)
		retainedValues, err = contract.CanonicalJSON(original)
		if err != nil {
			return snapshot, false, err
		}
	}
	stored := struct {
		Format         int             `json:"format"`
		Owner          string          `json:"owner"`
		InstallationID string          `json:"installationId"`
		Revision       int64           `json:"revision"`
		RequestID      string          `json:"requestId"`
		Values         json.RawMessage `json:"values"`
	}{1, s.owner, s.installation, next.Revision, request.RequestID, retainedValues}
	encoded, err := json.Marshal(stored)
	if err != nil {
		return snapshot, false, err
	}
	encoded, err = contract.NormalizeJSON(encoded)
	if err != nil {
		return snapshot, false, err
	}
	if len(encoded) > 16384 {
		return snapshot, false, ErrBodyTooLarge
	}
	if err := s.currentSelection(ctx, tx); err != nil {
		return snapshot, false, err
	}
	scope, key := "device:"+s.selection.device, "plugin-configuration:"+s.installation
	var result sql.Result
	attempted = true
	if raw == nil {
		result, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?)", scope, key, string(encoded), time.Now().Unix(), scope, key)
	} else {
		result, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(encoded), time.Now().Unix(), scope, key, *raw)
	}
	if err != nil {
		return snapshot, false, err
	}
	affected, err := result.RowsAffected()
	if err != nil || affected != 1 {
		return snapshot, false, errors.Join(ErrConflict, err)
	}
	if r.fail != nil {
		if err := r.fail("configuration-written"); err != nil {
			return snapshot, false, err
		}
	}
	readback, actual, err := s.readConfiguration(ctx, tx)
	if err != nil || actual == nil || *actual != string(encoded) {
		return snapshot, false, errors.Join(ErrIncompatible, err)
	}
	if err := s.currentSelection(ctx, tx); err != nil {
		return snapshot, false, err
	}
	if err := tx.Commit(); err != nil {
		return snapshot, false, err
	}
	if r.fail != nil {
		if err := r.fail("configuration-committed"); err != nil {
			return snapshot, false, err
		}
	}
	if err := s.Current(); err != nil {
		return snapshot, false, err
	}
	return readback, !bytes.Equal(previousValues, values), nil
}
