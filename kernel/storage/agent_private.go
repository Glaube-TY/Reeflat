package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const agentPrivateLimit = 512 * 1024

type AgentDeviceStore struct {
	root   *Root
	device string
}

func (r *Root) AgentStorage(device string) AgentDeviceStore {
	return AgentDeviceStore{root: r, device: device}
}

func (s AgentDeviceStore) Scope() string {
	return "agent:" + s.root.coreID + ":" + s.device
}

func (s AgentDeviceStore) CredentialScope() string {
	return s.Scope() + "\x00" + s.root.path
}

func (s AgentDeviceStore) Read(ctx context.Context, key string) (json.RawMessage, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	db, err := s.database()
	if err != nil {
		return nil, err
	}
	var source string
	err = db.QueryRowContext(ctx, "SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", agentPrivateLimit, s.Scope(), key).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	return json.RawMessage(source), err
}

func (s AgentDeviceStore) List(ctx context.Context, prefix string, limit int) ([]json.RawMessage, error) {
	return s.ListBefore(ctx, prefix, prefix+"\x7f", limit)
}

func (s AgentDeviceStore) ListBefore(ctx context.Context, prefix, before string, limit int) ([]json.RawMessage, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	db, err := s.database()
	if err != nil {
		return nil, err
	}
	rows, err := db.QueryContext(ctx, "SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN CASE WHEN ?='session:' THEN json_remove(value_json,'$.value.messages','$.value.credentialDigest') ELSE value_json END END FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<? ORDER BY setting_key DESC LIMIT ?", agentPrivateLimit, prefix, s.Scope(), prefix, before, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	records := []json.RawMessage{}
	for rows.Next() {
		var source string
		if err = rows.Scan(&source); err != nil {
			return nil, err
		}
		records = append(records, json.RawMessage(source))
	}
	return records, rows.Err()
}

type AgentRecord struct {
	Key   string
	Value json.RawMessage
}

func (s AgentDeviceStore) Write(ctx context.Context, key string, source json.RawMessage) error {
	return s.WriteBatch(ctx, []AgentRecord{{Key: key, Value: source}})
}

func (s AgentDeviceStore) WriteBatch(ctx context.Context, records []AgentRecord, deletePrefixes ...string) error {
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	for _, record := range records {
		if record.Key == "" || strings.ContainsAny(record.Key, "\x00\r\n") || len(record.Key) > 180 || len(record.Value) > agentPrivateLimit || record.Value != nil && !json.Valid(record.Value) {
			return errors.New("invalid_argument")
		}
	}
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	db, err := s.database()
	if err != nil {
		return err
	}
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	scope := s.Scope()
	for _, deletePrefix := range deletePrefixes {
		if deletePrefix == "" {
			return errors.New("invalid_argument")
		}
		if _, err = tx.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<?", scope, deletePrefix, deletePrefix+"\x7f"); err != nil {
			return err
		}
	}
	for _, record := range records {
		if record.Value == nil {
			_, err = tx.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND setting_key=?", scope, record.Key)
		} else {
			_, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, record.Key, string(record.Value), time.Now().Unix())
		}
		if err != nil {
			return err
		}
	}
	if err = tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

func (s AgentDeviceStore) SessionRunIDs(ctx context.Context, sessionID string) ([]string, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	db, err := s.database()
	if err != nil {
		return nil, err
	}
	rows, err := db.QueryContext(ctx, "SELECT substr(setting_key,5) FROM app_settings WHERE scope=? AND setting_key>='run:' AND setting_key<? AND json_extract(value_json,'$.value.sessionId')=?", s.Scope(), "run:\x7f", sessionID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var runIDs []string
	for rows.Next() {
		var id string
		if err = rows.Scan(&id); err != nil {
			return nil, err
		}
		runIDs = append(runIDs, id)
	}
	return runIDs, rows.Err()
}

func (s AgentDeviceStore) MatchingMessages(ctx context.Context, query string) (map[string]bool, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	db, err := s.database()
	if err != nil {
		return nil, err
	}
	rows, err := db.QueryContext(ctx, "SELECT DISTINCT substr(setting_key,9,36) FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<? AND instr(lower(json_extract(value_json,'$.value.text')),lower(?))>0", s.Scope(), "message:", "message:\x7f", query)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	matches := map[string]bool{}
	for rows.Next() {
		var sessionID string
		if err = rows.Scan(&sessionID); err != nil {
			return nil, err
		}
		matches[sessionID] = true
	}
	return matches, rows.Err()
}

func (s AgentDeviceStore) database() (*sql.DB, error) {
	if !pluginDevicePattern.MatchString(s.device) || s.root.RequireRuntime() != nil {
		return nil, ErrForbidden
	}
	db := s.root.db["core"]
	return db, requireOpenStore(db)
}
