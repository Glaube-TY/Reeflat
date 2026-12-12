package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"

	"github.com/Glaube-TY/Reeflat/kernel/builtin"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func confirmWorkspace(reason string) bool {
	reader := json.NewDecoder(io.LimitReader(os.Stdin, 8192))
	writer := json.NewEncoder(os.Stdout)
	var request struct {
		ID          string
		OperationID string
		Input       struct{ Ticket string }
	}
	if reader.Decode(&request) != nil || request.OperationID != "platform.storage.describe" || request.ID == "" {
		return false
	}
	ticket, err := contract.NewID()
	if err != nil || writer.Encode(map[string]any{"id": request.ID, "ok": false, "code": "directory_confirmation_required", "ticket": ticket, "reason": reason}) != nil {
		return false
	}
	if reader.Decode(&request) != nil || request.OperationID != "platform.storage.confirm" || request.Input.Ticket != ticket {
		return false
	}
	return writer.Encode(map[string]any{"id": request.ID, "ok": true}) == nil
}

func openProductWorkspace(directory, profile string, secrets platform.SecretProtector, initialize, selected, desktop bool, key []byte) (*storage.Root, error) {
	intent := storage.WorkspaceIntent{Selected: selected, Initialize: initialize, ServerKey: key, Welcome: builtin.Included()}
	if desktop {
		if profile == "" {
			return nil, storage.ErrIdentityLost
		}
		index, err := storage.OpenWorkspaceIndex(profile)
		if err != nil {
			return nil, err
		}
		intent.ExpectedID, err = index.ExpectedID(context.Background(), directory)
		if err := errors.Join(err, index.Close()); err != nil {
			return nil, err
		}
		if selected {
			intent.Confirm = confirmWorkspace
		}
	}
	return storage.OpenWorkspace(directory, secrets, intent)
}
