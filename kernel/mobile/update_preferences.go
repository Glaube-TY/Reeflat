package mobile

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func ApplicationUpdatePreferences(directory, action, input string) (string, error) {
	prefs, err := storage.InstallationUpdatePreferences(context.Background(), directory, action, []byte(input))
	if err != nil {
		return "", err
	}
	body, err := json.Marshal(prefs)
	return string(body), err
}
