package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type WindowPreferences struct {
	MinimizeToTray  bool   `json:"minimizeToTray"`
	StartupBehavior string `json:"startupBehavior"`
	State           string `json:"state"`
}

type windowPreferencesEnvelope struct {
	Format          int             `json:"format"`
	MinimizeToTray  *bool           `json:"minimizeToTray"`
	StartupBehavior json.RawMessage `json:"startupBehavior,omitempty"`
}

type WindowRectangle struct {
	X      *int `json:"x"`
	Y      *int `json:"y"`
	Width  int  `json:"width"`
	Height int  `json:"height"`
}

type WindowGeometry struct {
	Format    int             `json:"format"`
	Bounds    WindowRectangle `json:"bounds"`
	WorkArea  WindowRectangle `json:"workArea"`
	Maximized *bool           `json:"maximized"`
}

func validStartupBehavior(behavior string) bool {
	return behavior == "restore-last" || behavior == "choose-space"
}

func decodeWindowPreferences(body []byte) (WindowPreferences, error) {
	current := WindowPreferences{StartupBehavior: "restore-last", State: digest(body)}
	if body == nil {
		return current, nil
	}
	var envelope windowPreferencesEnvelope
	if contract.Decode(body, &envelope) != nil || envelope.Format != 1 || envelope.MinimizeToTray == nil {
		return WindowPreferences{}, ErrIncompatible
	}
	if envelope.StartupBehavior != nil {
		if json.Unmarshal(envelope.StartupBehavior, &current.StartupBehavior) != nil ||
			bytes.Equal(envelope.StartupBehavior, []byte("null")) || !validStartupBehavior(current.StartupBehavior) {
			return WindowPreferences{}, ErrIncompatible
		}
	}
	current.MinimizeToTray = *envelope.MinimizeToTray
	return current, nil
}

func (settings *ApplicationSettings) ReadWindowPreferences(ctx context.Context) (WindowPreferences, error) {
	body, err := settings.read(ctx, "window", 512)
	if err != nil {
		return WindowPreferences{}, err
	}
	return decodeWindowPreferences(body)
}

func (settings *ApplicationSettings) SetWindowPreferences(ctx context.Context, state string, minimize bool, startup string) (WindowPreferences, error) {
	if !validStartupBehavior(startup) {
		return WindowPreferences{}, errors.New("invalid_argument")
	}
	var result WindowPreferences
	err := settings.change(ctx, "window", 512, func(body []byte) ([]byte, error) {
		previous, err := decodeWindowPreferences(body)
		if err != nil {
			return nil, err
		}
		if previous.State != state {
			return nil, ErrConflict
		}
		result = previous
		if previous.MinimizeToTray == minimize && previous.StartupBehavior == startup {
			return nil, nil
		}
		next, err := json.Marshal(windowPreferencesEnvelope{Format: 1, MinimizeToTray: &minimize, StartupBehavior: json.RawMessage(`"` + startup + `"`)})
		if err == nil {
			result = WindowPreferences{MinimizeToTray: minimize, StartupBehavior: startup, State: digest(next)}
		}
		return next, err
	})
	if err != nil {
		return WindowPreferences{}, err
	}
	return result, nil
}

func (rectangle WindowRectangle) valid() bool {
	return rectangle.X != nil && rectangle.Y != nil && *rectangle.X >= -32768 && *rectangle.X <= 32768 &&
		*rectangle.Y >= -32768 && *rectangle.Y <= 32768 && rectangle.Width > 0 && rectangle.Height > 0 &&
		int64(rectangle.Width) <= 1<<53-1 && int64(rectangle.Height) <= 1<<53-1
}

func (geometry WindowGeometry) valid() bool {
	bounds := geometry.Bounds
	return geometry.Format == 1 && geometry.Maximized != nil && bounds.valid() &&
		bounds.Width >= 360 && bounds.Width <= 16384 && bounds.Height >= 480 && bounds.Height <= 16384 && geometry.WorkArea.valid()
}

func decodeWindowGeometry(body []byte) (*WindowGeometry, error) {
	if body == nil {
		return nil, nil
	}
	var geometry WindowGeometry
	if contract.Decode(body, &geometry) != nil || !geometry.valid() {
		return nil, ErrIncompatible
	}
	return &geometry, nil
}

func (settings *ApplicationSettings) ReadWindowGeometry(ctx context.Context) (*WindowGeometry, error) {
	body, err := settings.read(ctx, "window-geometry", 1024)
	if err != nil {
		return nil, err
	}
	return decodeWindowGeometry(body)
}

func (settings *ApplicationSettings) SaveWindowGeometry(ctx context.Context, geometry WindowGeometry) error {
	if !geometry.valid() {
		return errors.New("invalid_argument")
	}
	next, err := json.Marshal(geometry)
	if err != nil {
		return err
	}
	return settings.change(ctx, "window-geometry", 1024, func(body []byte) ([]byte, error) {
		if _, err := decodeWindowGeometry(body); err != nil {
			return nil, err
		}
		if bytes.Equal(body, next) {
			return nil, nil
		}
		return next, nil
	})
}

func validLanguagePreference(language string) bool {
	return language == "system" || language == "zh" || language == "en"
}

func decodeLanguagePreference(body []byte) (string, error) {
	if body == nil {
		return "system", nil
	}
	var language string
	if json.Unmarshal(body, &language) != nil || !validLanguagePreference(language) {
		return "", ErrIncompatible
	}
	return language, nil
}

func (settings *ApplicationSettings) ReadLanguagePreference(ctx context.Context) (string, error) {
	body, err := settings.read(ctx, "language", 512)
	if err != nil {
		return "", err
	}
	return decodeLanguagePreference(body)
}

func (settings *ApplicationSettings) SetLanguagePreference(ctx context.Context, language string) (string, error) {
	return settings.changeLanguagePreference(ctx, language, false)
}

func (settings *ApplicationSettings) ImportLanguagePreference(ctx context.Context, language string) (string, error) {
	if language != "zh" && language != "en" {
		return "", errors.New("invalid_argument")
	}
	return settings.changeLanguagePreference(ctx, language, true)
}

func (settings *ApplicationSettings) changeLanguagePreference(ctx context.Context, language string, importOnly bool) (string, error) {
	if !validLanguagePreference(language) {
		return "", errors.New("invalid_argument")
	}
	var result string
	err := settings.change(ctx, "language", 512, func(body []byte) ([]byte, error) {
		previous, err := decodeLanguagePreference(body)
		if err != nil {
			return nil, err
		}
		if body != nil && (importOnly || language == previous) {
			result = previous
			return nil, nil
		}
		result = language
		return json.Marshal(language)
	})
	if err != nil {
		return "", err
	}
	return result, nil
}
