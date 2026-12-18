package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type SearchSourcePreference struct {
	State          string `json:"state"`
	Enabled        bool   `json:"enabled"`
	DefaultEnabled bool   `json:"defaultEnabled"`
}

type searchPreference struct {
	Generation string `json:"generation"`
	Enabled    bool   `json:"enabled"`
}

func (s *Session) SearchPreference(ctx context.Context, sourceKey, expectedState string, enabled *bool) (SearchSourcePreference, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	selected := s.selection
	if selected == nil || s.recordDeclaration == nil || s.Current() != nil || !slices.ContainsFunc(s.recordDeclaration.SearchSources, func(source contract.PluginSearchSource) bool {
		return source.Key == sourceKey
	}) {
		return SearchSourcePreference{}, ErrForbidden
	}
	scope := "device:" + selected.device
	key := "search-source:" + digest([]byte(selected.id+":"+sourceKey))
	defaultEnabled := selected.source == PluginBundled && selected.key == sourceKey && (sourceKey == "notes" || sourceKey == "tasks")
	result := SearchSourcePreference{Enabled: defaultEnabled, DefaultEnabled: defaultEnabled}
	var body string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", scope, key).Scan(&body)
	if err == nil {
		var preference map[string]any
		if len(body) > 512 || contract.Decode([]byte(body), &preference) != nil {
			return SearchSourcePreference{}, ErrIncompatible
		}
		generation, _ := preference["generation"].(string)
		shown, ok := preference["enabled"].(bool)
		if !ok || !contract.IsID(generation) {
			return SearchSourcePreference{}, ErrIncompatible
		}
		result.Enabled = shown
	} else if !errors.Is(err, sql.ErrNoRows) {
		return SearchSourcePreference{}, err
	}
	state := func() string { return digest([]byte(s.cursorContext + ":" + key + ":" + body)) }
	result.State = state()
	if expectedState != "" && expectedState != result.State {
		return SearchSourcePreference{}, ErrForbidden
	}
	if enabled == nil {
		return result, nil
	}
	if contract.IsReadOnly(ctx) || expectedState == "" {
		return SearchSourcePreference{}, ErrForbidden
	}
	if *enabled == result.Enabled {
		return result, nil
	}
	generation, err := contract.NewID()
	if err != nil {
		return SearchSourcePreference{}, err
	}
	encoded, err := json.Marshal(searchPreference{Generation: generation, Enabled: *enabled})
	if err != nil {
		return SearchSourcePreference{}, err
	}
	body = string(encoded)
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, key, body, time.Now().Unix())
	if err != nil {
		return SearchSourcePreference{}, errors.Join(ErrUnknown, err)
	}
	result.Enabled = *enabled
	result.State = state()
	return result, nil
}

func (s *Session) VerifySearchEntities(ctx context.Context, sourceKey string, versions map[string]string) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.recordDeclaration == nil || s.Current() != nil || len(versions) > 20 {
		return ErrForbidden
	}
	source, ok := s.recordDeclaration.EntitySource(sourceKey)
	if !ok {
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
	for id, version := range versions {
		if !contract.IsID(id) || version == "" {
			return ErrForbidden
		}
		if source.Binding.Kind == "files" {
			file, err := s.publishedEntityFile(ctx, tx, source.Binding, id)
			if err != nil {
				return err
			}
			if file.control.ContentDeleted || file.control.VersionID != version {
				return ErrConflict
			}
			continue
		}
		if !s.CanRead() {
			return ErrForbidden
		}
		entity, err := s.publishedEntity(ctx, tx, source, id)
		if err != nil {
			return err
		}
		if entity.Status != "available" || entity.Revision == nil || strconv.FormatInt(*entity.Revision, 10) != version {
			return ErrConflict
		}
	}
	if err := s.Current(); err != nil {
		return err
	}
	return tx.Commit()
}
