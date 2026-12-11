package storage

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const DefaultServicePort = 53880

type ServiceNetwork struct {
	Port          int  `json:"port"`
	RemoteEnabled bool `json:"remoteEnabled"`
}

type LocalAPISettings struct {
	ServiceNetwork
	Enabled bool   `json:"enabled"`
	Token   string `json:"token"`
	State   string `json:"state"`
}
type localAPIEnvelope struct {
	Format        int    `json:"format"`
	RemoteEnabled bool   `json:"remoteEnabled,omitempty"`
	Enabled       bool   `json:"enabled"`
	Port          int    `json:"port"`
	Protector     string `json:"protector"`
	Sealed        string `json:"sealed"`
}

func (r *Root) serviceNetwork(ctx context.Context, device string) (ServiceNetwork, localAPIEnvelope, string, error) {
	var value localAPIEnvelope
	var body string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='local-api'", "device:"+device).Scan(&body)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return ServiceNetwork{}, value, "", err
	}
	if err == nil && (len(body) > 4096 || contract.Decode([]byte(body), &value) != nil || value.Format != 1 && value.Format != 2 || value.Port < 0 || value.Port > 65535 || value.Protector == "" || value.Sealed == "") {
		return ServiceNetwork{}, value, "", ErrIncompatible
	}
	port := value.Port
	if value.Format < 2 {
		var previousPort sql.NullInt64
		err = r.db["core"].QueryRowContext(ctx, "SELECT json_extract(value_json,'$.port') FROM app_settings WHERE scope=? AND setting_key='sync-hub-host'", "device:"+device).Scan(&previousPort)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return ServiceNetwork{}, value, "", err
		}
		if previousPort.Valid && previousPort.Int64 != 0 {
			port = int(previousPort.Int64)
		}
	}
	if port == 0 {
		port = DefaultServicePort
	}
	if port < 1024 || port > 65535 {
		return ServiceNetwork{}, value, "", ErrIncompatible
	}
	return ServiceNetwork{Port: port, RemoteEnabled: value.RemoteEnabled}, value, body, nil
}

func (r *Root) ServiceNetwork(ctx context.Context, device string) (ServiceNetwork, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return ServiceNetwork{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return ServiceNetwork{}, err
	}
	network, _, _, err := r.serviceNetwork(ctx, device)
	return network, err
}

func (r *Root) localAPI(ctx context.Context, device string) (LocalAPISettings, *localAPIEnvelope, error) {
	network, value, body, err := r.serviceNetwork(ctx, device)
	if err != nil {
		return LocalAPISettings{}, nil, err
	}
	settings := LocalAPISettings{Enabled: value.Enabled, ServiceNetwork: network, State: digest([]byte(body))}
	if body == "" {
		return settings, nil, nil
	}
	if r.nativeSecrets == nil || r.nativeSecrets.Kind() != value.Protector {
		return LocalAPISettings{}, nil, ErrForbidden
	}
	sealed, err := base64.RawStdEncoding.Strict().DecodeString(value.Sealed)
	if err != nil {
		return LocalAPISettings{}, nil, ErrIncompatible
	}
	token, err := r.nativeSecrets.Unprotect(ctx, sealed, "reeflat-local-api:"+r.coreID+":"+device)
	if err != nil {
		return LocalAPISettings{}, nil, err
	}
	defer clear(token)
	if len(token) != 32 {
		return LocalAPISettings{}, nil, ErrIncompatible
	}
	settings.Token = hex.EncodeToString(token)
	return settings, &value, nil
}
func (r *Root) ReadLocalAPI(ctx context.Context, device string) (LocalAPISettings, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return LocalAPISettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return LocalAPISettings{}, err
	}
	value, _, err := r.localAPI(ctx, device)
	return value, err
}
func (r *Root) SetLocalAPI(ctx context.Context, device, state string, enabled bool, port int, rotate bool, remoteEnabled *bool) (LocalAPISettings, error) {
	if contract.IsReadOnly(ctx) || port < 0 || port > 65535 || port > 0 && port < 1024 {
		return LocalAPISettings{}, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if !pluginDevicePattern.MatchString(device) || r.RequireRuntime() != nil {
		return LocalAPISettings{}, ErrForbidden
	}
	if err := requireOpenStore(r.db["core"]); err != nil {
		return LocalAPISettings{}, err
	}
	previous, envelope, err := r.localAPI(ctx, device)
	if err != nil {
		return LocalAPISettings{}, err
	}
	if previous.State != state {
		return LocalAPISettings{}, ErrConflict
	}
	if port == 0 {
		port = DefaultServicePort
	}
	remote := previous.RemoteEnabled
	if remoteEnabled != nil {
		remote = *remoteEnabled
	}
	if envelope != nil && previous.Enabled == enabled && previous.Port == port && previous.RemoteEnabled == remote && !rotate {
		return previous, nil
	}
	if envelope == nil || rotate {
		if r.nativeSecrets == nil {
			return LocalAPISettings{}, ErrForbidden
		}
		token := make([]byte, 32)
		if _, err := rand.Read(token); err != nil {
			return LocalAPISettings{}, err
		}
		defer clear(token)
		sealed, err := r.nativeSecrets.Protect(ctx, token, "reeflat-local-api:"+r.coreID+":"+device)
		if err != nil {
			return LocalAPISettings{}, err
		}
		envelope = &localAPIEnvelope{Format: 1, Protector: r.nativeSecrets.Kind(), Sealed: base64.RawStdEncoding.EncodeToString(sealed)}
	}
	envelope.Format = 2
	envelope.RemoteEnabled = remote
	envelope.Enabled = enabled
	envelope.Port = port
	body, err := json.Marshal(envelope)
	if err != nil {
		return LocalAPISettings{}, err
	}
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'local-api',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+device, string(body), time.Now().Unix())
	if err != nil {
		return LocalAPISettings{}, errors.Join(ErrUnknown, err)
	}
	value, _, err := r.localAPI(ctx, device)
	return value, err
}
