package storage

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const updateKey = "update-preferences"

func InstallationUpdatePreferences(ctx context.Context, directory, action string, input []byte) (UpdatePreferences, error) {
	if action == "read" && string(input) != "{}" {
		return UpdatePreferences{}, errors.New("invalid_argument")
	}
	settings, err := OpenApplicationSettings(directory)
	if err != nil {
		return UpdatePreferences{}, err
	}
	defer settings.Close()
	if action == "read" {
		return settings.ReadUpdatePreferences(ctx)
	}
	return settings.ChangeUpdatePreferences(ctx, action, input)
}

type UpdateOptions struct {
	Channel        string `json:"channel"`
	Frequency      string `json:"frequency"`
	SkippedVersion string `json:"skippedVersion"`
}

func (options UpdateOptions) valid() bool {
	switch options.Frequency {
	case "manual", "startup", "daily", "weekly":
		return (options.Channel == "stable" || options.Channel == "preview") && (options.SkippedVersion == "" || contract.ReleaseChannel(options.SkippedVersion) != "")
	}
	return false
}

type UpdatePreferencesValue struct {
	Format int `json:"format"`
	UpdateOptions
	LastCheckedAt map[string]int64 `json:"lastCheckedAt"`
	BackoffUntil  map[string]int64 `json:"backoffUntil"`
}

type UpdatePreferences struct {
	UpdatePreferencesValue
	State string `json:"state"`
}

func decodeUpdates(body []byte) (UpdatePreferences, error) {
	prefs := UpdatePreferences{State: digest(body)}
	if len(body) == 0 {
		prefs.UpdatePreferencesValue = UpdatePreferencesValue{1, UpdateOptions{"stable", "daily", ""}, map[string]int64{"stable": 0, "preview": 0}, map[string]int64{"stable": 0, "preview": 0}}
		return prefs, nil
	}
	if contract.Decode(body, &prefs.UpdatePreferencesValue) != nil || prefs.Format != 1 || !prefs.valid() {
		return UpdatePreferences{}, ErrIncompatible
	}
	for _, timestamps := range []map[string]int64{prefs.LastCheckedAt, prefs.BackoffUntil} {
		if len(timestamps) != 2 {
			return UpdatePreferences{}, ErrIncompatible
		}
		for _, channel := range []string{"stable", "preview"} {
			if stamp, ok := timestamps[channel]; !ok || stamp < 0 || stamp > 253402300799999 {
				return UpdatePreferences{}, ErrIncompatible
			}
		}
	}
	return prefs, nil
}

func (settings *ApplicationSettings) ReadUpdatePreferences(ctx context.Context) (UpdatePreferences, error) {
	body, err := settings.read(ctx, updateKey, 1024)
	if err != nil {
		return UpdatePreferences{}, err
	}
	return decodeUpdates(body)
}

func (settings *ApplicationSettings) ChangeUpdatePreferences(ctx context.Context, action string, input []byte) (UpdatePreferences, error) {
	var result UpdatePreferences
	invalid := errors.New("invalid_argument")
	if len(input) > 1024 {
		return result, invalid
	}
	err := settings.change(ctx, updateKey, 1024, func(body []byte) ([]byte, error) {
		prefs, err := decodeUpdates(body)
		if err != nil {
			return nil, err
		}
		switch action {
		case "configure":
			var request struct {
				UpdateOptions
				State string `json:"state"`
			}
			if contract.Decode(input, &request) != nil || !request.valid() || !bareHashPattern.MatchString(request.State) {
				return nil, invalid
			}
			if request.State != prefs.State {
				return nil, ErrConflict
			}
			prefs.UpdateOptions = request.UpdateOptions
		case "record":
			var check struct {
				Channel  string `json:"channel"`
				Failures *int   `json:"failures"`
			}
			if contract.Decode(input, &check) != nil || (check.Channel != "stable" && check.Channel != "preview") || check.Failures == nil || *check.Failures < 0 || *check.Failures > 4 {
				return nil, invalid
			}
			now := time.Now()
			if *check.Failures == 0 {
				prefs.LastCheckedAt[check.Channel] = now.UnixMilli()
				prefs.BackoffUntil[check.Channel] = 0
			} else {
				delay := []time.Duration{30 * time.Minute, 2 * time.Hour, 6 * time.Hour, 24 * time.Hour}[*check.Failures-1]
				prefs.BackoffUntil[check.Channel] = now.Add(delay).UnixMilli()
			}
		default:
			return nil, invalid
		}
		next, err := json.Marshal(prefs.UpdatePreferencesValue)
		prefs.State = digest(next)
		result = prefs
		return next, err
	})
	if err != nil {
		return UpdatePreferences{}, err
	}
	return result, nil
}
