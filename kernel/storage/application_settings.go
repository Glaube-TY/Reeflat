package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
)

const applicationSettingsDDL = "CREATE TABLE IF NOT EXISTS application_settings(setting_key TEXT PRIMARY KEY,value_json TEXT NOT NULL)"

type ApplicationSettings struct {
	mu  sync.Mutex
	db  *sql.DB
	pin *directoryPin
}

func OpenApplicationSettings(directory string) (*ApplicationSettings, error) {
	return openApplicationDatabase(directory, "application-settings.sqlite", 1380338003, applicationSettingsDDL)
}

func openApplicationDatabase(directory, filename string, applicationID int, schema string) (*ApplicationSettings, error) {
	if !filepath.IsAbs(directory) {
		return nil, ErrUnsafePath
	}
	if err := os.MkdirAll(directory, 0700); err != nil {
		return nil, err
	}
	pin, err := pinDirectory(directory, true)
	if err != nil {
		return nil, err
	}
	settings := &ApplicationSettings{pin: pin}
	fail := func(err error) (*ApplicationSettings, error) {
		_ = settings.Close()
		return nil, err
	}
	path := filepath.Join(directory, filename)
	_, statErr := os.Lstat(path)
	creating := errors.Is(statErr, os.ErrNotExist)
	if statErr != nil && !creating {
		return fail(statErr)
	}
	for _, suffix := range []string{"", "-wal", "-shm", "-journal"} {
		file, err := pin.openFile(filename+suffix, false, true)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return fail(err)
		}
		if err := file.close(); err != nil {
			return fail(err)
		}
	}
	mode := "rw"
	if creating {
		mode = "rwc"
	}
	settings.db, err = driver.Open(sqliteURI(path, mode) + "&_txlock=immediate&_pragma=busy_timeout(5000)&_pragma=synchronous(FULL)")
	if err != nil {
		return fail(err)
	}
	settings.db.SetMaxOpenConns(1)
	if creating {
		if err := initializeApplicationDatabase(settings.db, applicationID, schema); err != nil {
			return fail(err)
		}
	}
	var appID, version int
	var integrity string
	if settings.db.QueryRow("PRAGMA application_id").Scan(&appID) != nil || appID != applicationID ||
		settings.db.QueryRow("PRAGMA user_version").Scan(&version) != nil || version != 1 ||
		settings.db.QueryRow("PRAGMA quick_check").Scan(&integrity) != nil || integrity != "ok" {
		return fail(ErrIncompatible)
	}
	var journal string
	if err := settings.db.QueryRow("PRAGMA journal_mode=WAL").Scan(&journal); err != nil || journal != "wal" {
		return fail(errors.Join(ErrIncompatible, err))
	}
	return settings, nil
}

func initializeApplicationDatabase(db *sql.DB, applicationID int, schema string) error {
	tx, err := db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	var existingID, objects int
	if err := tx.QueryRow("PRAGMA application_id").Scan(&existingID); err != nil {
		return err
	}
	if existingID == applicationID {
		return nil
	}
	if err := tx.QueryRow("SELECT count(*) FROM sqlite_schema").Scan(&objects); err != nil {
		return err
	}
	if existingID != 0 || objects != 0 {
		return ErrIncompatible
	}
	for _, statement := range []string{fmt.Sprintf("PRAGMA application_id=%d", applicationID), "PRAGMA user_version=1", schema} {
		if _, err := tx.Exec(statement); err != nil {
			return err
		}
	}
	return tx.Commit()
}

func (settings *ApplicationSettings) Close() error {
	var dbErr, pinErr error
	if settings.db != nil {
		dbErr = settings.db.Close()
	}
	if settings.pin != nil {
		pinErr = settings.pin.close()
	}
	return errors.Join(dbErr, pinErr)
}

func readApplicationSetting(ctx context.Context, db stateReader, key string, limit int) ([]byte, error) {
	var kind string
	err := db.QueryRowContext(ctx, "SELECT type FROM sqlite_schema WHERE name='application_settings'").Scan(&kind)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil || kind != "table" {
		return nil, errors.Join(ErrIncompatible, err)
	}
	var body sql.NullString
	err = db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB)) BETWEEN 1 AND ? THEN value_json END FROM application_settings WHERE setting_key=?", limit, key).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil || !body.Valid {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return []byte(body.String), nil
}

func (settings *ApplicationSettings) read(ctx context.Context, key string, limit int) ([]byte, error) {
	settings.mu.Lock()
	defer settings.mu.Unlock()
	if err := settings.pin.verify(); err != nil {
		return nil, err
	}
	return readApplicationSetting(ctx, settings.db, key, limit)
}

func (settings *ApplicationSettings) change(ctx context.Context, key string, limit int, update func([]byte) ([]byte, error)) error {
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	settings.mu.Lock()
	defer settings.mu.Unlock()
	if err := settings.pin.verify(); err != nil {
		return err
	}
	tx, err := settings.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	previous, err := readApplicationSetting(ctx, tx, key, limit)
	if err != nil {
		return err
	}
	next, err := update(previous)
	if err != nil || next == nil {
		return err
	}
	if len(next) > limit {
		return errors.New("invalid_argument")
	}
	if _, err = tx.ExecContext(ctx, applicationSettingsDDL); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO application_settings(setting_key,value_json) VALUES(?,?) ON CONFLICT(setting_key) DO UPDATE SET value_json=excluded.value_json", key, string(next)); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if err = tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

type ApplicationPreference[T comparable] struct {
	Value T      `json:"value"`
	State string `json:"state"`
}

func decodeApplicationPreference[T comparable](body []byte, fallback T, valid func(T) bool) (ApplicationPreference[T], error) {
	value := fallback
	if body != nil {
		var selected *T
		if json.Unmarshal(body, &selected) != nil || selected == nil || !valid(*selected) {
			return ApplicationPreference[T]{}, ErrIncompatible
		}
		value = *selected
	}
	return ApplicationPreference[T]{Value: value, State: digest(body)}, nil
}

func readApplicationPreference[T comparable](ctx context.Context, settings *ApplicationSettings, key string, fallback T, valid func(T) bool) (ApplicationPreference[T], error) {
	body, err := settings.read(ctx, key, 32)
	if err != nil {
		return ApplicationPreference[T]{}, err
	}
	return decodeApplicationPreference(body, fallback, valid)
}

func setApplicationPreference[T comparable](ctx context.Context, settings *ApplicationSettings, key string, fallback, value T, valid func(T) bool, state *string) (ApplicationPreference[T], error) {
	if !valid(value) {
		return ApplicationPreference[T]{}, errors.New("invalid_argument")
	}
	var result ApplicationPreference[T]
	err := settings.change(ctx, key, 32, func(body []byte) ([]byte, error) {
		previous, err := decodeApplicationPreference(body, fallback, valid)
		if err != nil {
			return nil, err
		}
		if state != nil && *state != previous.State {
			return nil, ErrConflict
		}
		result = previous
		if previous.Value == value {
			return nil, nil
		}
		next, err := json.Marshal(value)
		result = ApplicationPreference[T]{Value: value, State: digest(next)}
		return next, err
	})
	if err != nil {
		return ApplicationPreference[T]{}, err
	}
	return result, nil
}

func validThirdPartyTrust(value string) bool {
	return value == "trusted" || value == "declined"
}

func thirdPartyTrustKey(installation, space string) (string, error) {
	identity, err := base64.RawURLEncoding.Strict().DecodeString(installation)
	if err != nil || len(identity) != 32 || len(installation) != 43 || !contract.IsID(space) {
		return "", ErrForbidden
	}
	return "third-party-trust/" + installation + "/" + space, nil
}

func (settings *ApplicationSettings) ReadThirdPartyTrust(ctx context.Context, installation, space string) (ApplicationPreference[string], error) {
	key, err := thirdPartyTrustKey(installation, space)
	if err != nil {
		return ApplicationPreference[string]{}, err
	}
	return readApplicationPreference(ctx, settings, key, "unset", validThirdPartyTrust)
}

func (settings *ApplicationSettings) SetThirdPartyTrust(ctx context.Context, installation, space, state, value string) (ApplicationPreference[string], error) {
	key, err := thirdPartyTrustKey(installation, space)
	if err != nil {
		return ApplicationPreference[string]{}, err
	}
	if value == "declined" && state != digest(nil) {
		return ApplicationPreference[string]{}, ErrConflict
	}
	return setApplicationPreference(ctx, settings, key, "unset", value, validThirdPartyTrust, &state)
}

func validAppearanceMode(value string) bool {
	return value == "system" || value == "light" || value == "dark"
}

func validNetworkProxyMode(mode string) bool {
	return mode == "auto" || mode == "direct"
}

func (settings *ApplicationSettings) ReadNetworkProxyMode(ctx context.Context) (string, error) {
	value, err := readApplicationPreference(ctx, settings, "network-proxy-mode", "auto", validNetworkProxyMode)
	return value.Value, err
}

func (settings *ApplicationSettings) SetNetworkProxyMode(ctx context.Context, mode string) (string, error) {
	value, err := setApplicationPreference(ctx, settings, "network-proxy-mode", "auto", mode, validNetworkProxyMode, nil)
	return value.Value, err
}

func ReadInstallationNetworkProxy(ctx context.Context, directory string) (string, error) {
	if directory == "" {
		return "auto", nil
	}
	settings, err := OpenApplicationSettings(directory)
	if err != nil {
		return "", err
	}
	defer settings.Close()
	return settings.ReadNetworkProxyMode(ctx)
}

func (settings *ApplicationSettings) ReadAppearanceMode(ctx context.Context) (string, error) {
	value, err := readApplicationPreference(ctx, settings, "appearance-mode", "system", validAppearanceMode)
	return value.Value, err
}

func (settings *ApplicationSettings) SetAppearanceMode(ctx context.Context, mode string) (string, error) {
	value, err := setApplicationPreference(ctx, settings, "appearance-mode", "system", mode, validAppearanceMode, nil)
	return value.Value, err
}

func validUIZoom(value int) bool {
	switch value {
	case 80, 90, 100, 110, 125, 150:
		return true
	}
	return false
}

func (settings *ApplicationSettings) ReadUIZoom(ctx context.Context) (ApplicationPreference[int], error) {
	return readApplicationPreference(ctx, settings, "ui-zoom", 100, validUIZoom)
}

func (settings *ApplicationSettings) SetUIZoom(ctx context.Context, state string, value int) (ApplicationPreference[int], error) {
	return setApplicationPreference(ctx, settings, "ui-zoom", 100, value, validUIZoom, &state)
}

type NotificationPolicyValue struct {
	Format      int   `json:"format"`
	Enabled     bool  `json:"enabled"`
	ShowPreview bool  `json:"showPreview"`
	Version     int64 `json:"version"`
	EnabledAt   int64 `json:"enabledAt"`
}

type NotificationPolicy struct {
	NotificationPolicyValue
	State string `json:"state"`
}

func decodeNotificationPolicy(body []byte) (NotificationPolicy, error) {
	result := NotificationPolicy{NotificationPolicyValue: NotificationPolicyValue{Format: 1, Version: 1}, State: digest(body)}
	if body == nil {
		return result, nil
	}
	var fields struct {
		Format      int    `json:"format"`
		Enabled     *bool  `json:"enabled"`
		ShowPreview *bool  `json:"showPreview"`
		Version     int64  `json:"version"`
		EnabledAt   *int64 `json:"enabledAt"`
	}
	if contract.Decode(body, &fields) != nil || fields.Format != 1 || fields.Enabled == nil || fields.ShowPreview == nil ||
		fields.Version < 1 || fields.Version > maxSafeInteger || fields.EnabledAt == nil ||
		*fields.EnabledAt < 0 || *fields.EnabledAt > 253402300799999 || *fields.Enabled != (*fields.EnabledAt > 0) {
		return NotificationPolicy{}, ErrIncompatible
	}
	result.NotificationPolicyValue = NotificationPolicyValue{fields.Format, *fields.Enabled, *fields.ShowPreview, fields.Version, *fields.EnabledAt}
	return result, nil
}

type NotificationPolicyChange struct {
	State       string `json:"state"`
	Enabled     *bool  `json:"enabled"`
	ShowPreview *bool  `json:"showPreview"`
}

func (settings *ApplicationSettings) ConfigureNotifications(ctx context.Context, input []byte) (NotificationPolicy, error) {
	var request NotificationPolicyChange
	if len(input) > 512 || contract.Decode(input, &request) != nil || !bareHashPattern.MatchString(request.State) ||
		request.Enabled == nil || request.ShowPreview == nil {
		return NotificationPolicy{}, errors.New("invalid_argument")
	}
	return settings.SetNotificationPolicy(ctx, request.State, *request.Enabled, *request.ShowPreview)
}

func ValidNotificationPolicy(policy NotificationPolicy) bool {
	value := policy.NotificationPolicyValue
	return value.Format == 1 && value.Version > 0 && value.Version <= maxSafeInteger &&
		validNotificationTime(value.EnabledAt) && value.Enabled == (value.EnabledAt > 0) &&
		bareHashPattern.MatchString(policy.State)
}

func (settings *ApplicationSettings) ReadNotificationPolicy(ctx context.Context) (NotificationPolicy, error) {
	body, err := settings.read(ctx, "notifications", 512)
	if err != nil {
		return NotificationPolicy{}, err
	}
	return decodeNotificationPolicy(body)
}

func (settings *ApplicationSettings) SetNotificationPolicy(ctx context.Context, state string, enabled, showPreview bool) (NotificationPolicy, error) {
	var result NotificationPolicy
	err := settings.change(ctx, "notifications", 512, func(body []byte) ([]byte, error) {
		previous, err := decodeNotificationPolicy(body)
		if err != nil {
			return nil, err
		}
		if previous.State != state {
			return nil, ErrConflict
		}
		result = previous
		if previous.Enabled == enabled && previous.ShowPreview == showPreview {
			return nil, nil
		}
		if result.Version == maxSafeInteger {
			return nil, ErrIncompatible
		}
		result.Version++
		if previous.Enabled != enabled {
			result.EnabledAt = 0
			if enabled {
				result.EnabledAt = time.Now().UnixMilli()
			}
		}
		result.Enabled, result.ShowPreview = enabled, showPreview
		next, err := json.Marshal(result.NotificationPolicyValue)
		result.State = digest(next)
		return next, err
	})
	if err != nil {
		return NotificationPolicy{}, err
	}
	return result, nil
}
