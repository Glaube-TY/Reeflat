package mobile

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/catalog"
	"github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func ApplicationVersion() string { return buildinfo.Version }

type Notifications interface {
	Changed()
	Notify(payload string) string
	Permission() string
	PublishAlarms(plan string) bool
	ClearAlarms()
	AlarmsForeground() bool
	ClaimAlarms(jobs string) bool
	AlarmStatus() string
}

func (n notificationSystem) PublishNotificationAlarms(plan string) bool {
	return n.bridge.PublishAlarms(plan)
}

func (n notificationSystem) ClearNotificationAlarms() { n.bridge.ClearAlarms() }

func (n notificationSystem) NotificationAlarmsForeground() bool { return n.bridge.AlarmsForeground() }

func (n notificationSystem) ClaimNotificationAlarms(jobs string) bool {
	return n.bridge.ClaimAlarms(jobs)
}

func (n notificationSystem) NotificationAlarmStatus() (state platform.NotificationAlarmStatus) {
	if err := json.Unmarshal([]byte(n.bridge.AlarmStatus()), &state); err != nil {
		return platform.NotificationAlarmStatus{BackgroundMode: "while-running", ExactAlarmState: "not-applicable"}
	}
	return state
}

func (h *Host) RestoreNotificationAlarms(input, token string) error {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.closed.Load() || h.backend != "android" {
		return storage.ErrForbidden
	}
	runtime := h.active.Load()
	if runtime == nil {
		return platform.ErrUnavailable
	}
	return runtime.ImportNotificationAlarms(h.life, input, token)
}

func (h *Host) RefreshNotificationAlarms() {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if runtime := h.active.Load(); !h.closed.Load() && runtime != nil && h.backend == "android" {
		runtime.RefreshNotificationAlarms()
	}
}

type notificationSystem struct {
	platform.System
	bridge Notifications
}

func (n notificationSystem) NotificationsChanged() { n.bridge.Changed() }

func (n notificationSystem) NotificationPermissionState() string { return n.bridge.Permission() }

func (n notificationSystem) Notify(ctx context.Context, payload platform.Notification) error {
	if err := broker.CheckSystemDispatch(ctx); err != nil {
		return err
	}
	encoded, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	switch n.bridge.Notify(string(encoded)) {
	case "accepted":
		return nil
	case "permission-denied":
		return platform.ErrNotificationPermission
	case "paused":
		return platform.ErrNotificationPaused
	case "unavailable":
		return platform.ErrUnavailable
	case "failed":
		return errors.New("notification submission failed")
	default:
		return platform.ErrUnknown
	}
}

func applicationNotificationPolicy(ctx context.Context, directory, input string) (storage.NotificationPolicy, error) {
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return storage.NotificationPolicy{}, err
	}
	defer settings.Close()
	if input != "" {
		return settings.ConfigureNotifications(ctx, []byte(input))
	}
	return settings.ReadNotificationPolicy(ctx)
}

func ApplicationNotifications(directory, input string) (string, error) {
	policy, err := applicationNotificationPolicy(context.Background(), directory, input)
	if err != nil {
		return "", err
	}
	body, err := json.Marshal(policy)
	return string(body), err
}

func (h *Host) ApplicationNotifications(input string) (string, error) {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.closed.Load() || h.backend != "android" {
		return "", storage.ErrForbidden
	}
	policy, err := applicationNotificationPolicy(h.life, h.installationDirectory, input)
	if err != nil {
		return "", err
	}
	if runtime := h.active.Load(); runtime != nil {
		if err := runtime.ApplyNotificationPolicy(policy); err != nil {
			return "", err
		}
	}
	body, err := json.Marshal(policy)
	return string(body), err
}

func (h *Host) trackNotificationPolicy(plugins *catalog.Host) {
	directory := h.installationDirectory
	if h.backend == "docker" {
		directory = filepath.Dir(h.dir)
	}
	if h.backend != "docker" {
		if policy, err := applicationNotificationPolicy(h.life, directory, ""); err == nil {
			_ = plugins.ApplyNotificationPolicy(policy)
		}
		if h.notifications != nil {
			plugins.ObserveNotificationAlarmScopes(h.life)
		}
		return
	}
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return
	}
	load := func() {
		if policy, err := settings.ReadNotificationPolicy(h.life); err == nil {
			_ = plugins.ApplyNotificationPolicy(policy)
		}
	}
	load()
	go func() {
		defer settings.Close()
		ticker := time.NewTicker(time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-h.life.Done():
				return
			case <-ticker.C:
				if h.active.Load() != plugins {
					return
				}
				load()
			}
		}
	}()
}

func ApplicationLanguage(directory, preference, legacy string) (string, error) {
	if preference != "" && legacy != "" {
		return "", errors.New("invalid_argument")
	}
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return "", err
	}
	defer settings.Close()
	ctx := context.Background()
	if preference != "" {
		return settings.SetLanguagePreference(ctx, preference)
	}
	if legacy != "" {
		return settings.ImportLanguagePreference(ctx, legacy)
	}
	return settings.ReadLanguagePreference(ctx)
}

func ApplicationAppearanceMode(directory, mode string) (string, error) {
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return "", err
	}
	defer settings.Close()
	ctx := context.Background()
	if mode != "" {
		return settings.SetAppearanceMode(ctx, mode)
	}
	return settings.ReadAppearanceMode(ctx)
}
