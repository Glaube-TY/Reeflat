package storage

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"path/filepath"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type HubHostPreferences struct {
	Enabled   bool   `json:"enabled"`
	Port      int    `json:"port"`
	AccountID string `json:"accountId"`
	Seed      []byte `json:"seed"`
}

func LockEmbeddedHubInstallation(directory string) (io.Closer, error) {
	if !filepath.IsAbs(directory) {
		return nil, ErrUnsafePath
	}
	installation := strings.ToLower(filepath.Clean(directory))
	use, err := lockDevice(digest([]byte("reeflat-hub-installation:" + installation)))
	if err != nil {
		return nil, errors.Join(ErrConflict, err)
	}
	return use, nil
}

func (r *Root) EmbeddedHubPreferences(ctx context.Context, enabled *bool, accountID string, ensureKey bool) (HubHostPreferences, error) {
	var preferences HubHostPreferences
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil || r.nativeSecrets == nil {
		return preferences, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return preferences, err
	}
	var body string
	scope := "device:" + r.localDeviceID
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='service-tls-identity'", scope).Scan(&body)
	if err == nil && (len(body) > 4096 || contract.Decode([]byte(body), &preferences) != nil ||
		preferences.Port < 0 || preferences.Port > 65535 || preferences.Port > 0 && preferences.Port < 1024 || len(preferences.Seed) == 0 || len(preferences.Seed) > 1024 ||
		preferences.Enabled && preferences.AccountID == "" || len(preferences.AccountID) > 512) {
		return HubHostPreferences{}, ErrIncompatible
	}
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return preferences, err
	}
	if enabled == nil && (!ensureKey || len(preferences.Seed) != 0) {
		return preferences, nil
	}
	if contract.IsReadOnly(ctx) {
		return preferences, ErrForbidden
	}
	if enabled != nil {
		if *enabled {
			if accountID == "" || len(accountID) > 512 || preferences.AccountID != "" && preferences.AccountID != accountID {
				return preferences, ErrConflict
			}
			preferences.AccountID = accountID
		}
		preferences.Enabled = *enabled
	}
	if len(preferences.Seed) == 0 {
		if !preferences.Enabled && !ensureKey {
			return preferences, nil
		}
		seed := make([]byte, ed25519.SeedSize)
		defer clear(seed)
		if _, err := rand.Read(seed); err != nil {
			return preferences, err
		}
		preferences.Seed, err = r.nativeSecrets.Protect(ctx, seed, r.embeddedHubKeyScope())
		if err != nil {
			return preferences, err
		}
	}
	encoded, err := json.Marshal(preferences)
	if err != nil || string(encoded) == body {
		return preferences, err
	}
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'service-tls-identity',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", scope, string(encoded), time.Now().Unix())
	return preferences, err
}

func (r *Root) embeddedHubKeyScope() string {
	return "reeflat-hub-host:" + r.coreID + ":" + r.localDeviceID
}

func (r *Root) EmbeddedHubKey(ctx context.Context, preferences HubHostPreferences) (ed25519.PrivateKey, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if len(preferences.Seed) == 0 || r.nativeSecrets == nil || r.RequireRuntime() != nil || contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	seed, err := r.nativeSecrets.Unprotect(ctx, preferences.Seed, r.embeddedHubKeyScope())
	defer clear(seed)
	if err != nil || len(seed) != ed25519.SeedSize {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return ed25519.NewKeyFromSeed(seed), nil
}
