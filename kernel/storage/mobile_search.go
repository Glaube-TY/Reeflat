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

type SearchSourceAccess struct {
	Grant          string `json:"grant"`
	Enabled        bool   `json:"enabled"`
	DefaultEnabled bool   `json:"defaultEnabled"`
}

type searchPermission struct {
	Digest     string `json:"digest"`
	Revision   int64  `json:"revision"`
	Generation string `json:"generation"`
	Enabled    bool   `json:"enabled"`
}

func (s *Session) SearchAccess(ctx context.Context, sourceKey, grant string, enabled *bool) (SearchSourceAccess, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	selected := s.selection
	if selected == nil || s.recordDeclaration == nil || s.Current() != nil || !slices.ContainsFunc(s.recordDeclaration.SearchSources, func(source contract.PluginSearchSource) bool {
		return source.Key == sourceKey
	}) {
		return SearchSourceAccess{}, ErrForbidden
	}
	scope := "device:" + selected.device
	key := "search-source:" + digest([]byte(selected.id+":"+sourceKey))
	defaultEnabled := selected.source == PluginBundled && selected.key == sourceKey && (sourceKey == "notes" || sourceKey == "tasks")
	access := SearchSourceAccess{Enabled: defaultEnabled, DefaultEnabled: defaultEnabled}
	var body string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", scope, key).Scan(&body)
	if err == nil {
		var permission searchPermission
		if len(body) > 512 || contract.Decode([]byte(body), &permission) != nil || !contract.IsID(permission.Generation) {
			return SearchSourceAccess{}, ErrIncompatible
		}
		if !permission.Enabled || permission.Digest == selected.digest && permission.Revision == selected.revision {
			access.Enabled = permission.Enabled
		}
	} else if !errors.Is(err, sql.ErrNoRows) {
		return SearchSourceAccess{}, err
	}
	state := func() string { return digest([]byte(s.cursorContext + ":" + key + ":" + body)) }
	access.Grant = state()
	if grant != "" && grant != access.Grant {
		return SearchSourceAccess{}, ErrForbidden
	}
	if enabled == nil {
		return access, nil
	}
	if contract.IsReadOnly(ctx) || grant == "" {
		return SearchSourceAccess{}, ErrForbidden
	}
	if *enabled == access.Enabled {
		return access, nil
	}
	generation, err := contract.NewID()
	if err != nil {
		return SearchSourceAccess{}, err
	}
	encoded, err := json.Marshal(searchPermission{Digest: selected.digest, Revision: selected.revision, Generation: generation, Enabled: *enabled})
	if err != nil {
		return SearchSourceAccess{}, err
	}
	body = string(encoded)
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, key, body, time.Now().Unix())
	if err != nil {
		return SearchSourceAccess{}, errors.Join(ErrUnknown, err)
	}
	access.Enabled = *enabled
	access.Grant = state()
	return access, nil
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
		if !s.DataReadAllowed() {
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
