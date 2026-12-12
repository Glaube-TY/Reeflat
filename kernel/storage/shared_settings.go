package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxSharedSettingValue = 4096

type SharedSetting struct {
	Value    json.RawMessage        `json:"value"`
	State    string                 `json:"state"`
	FileID   string                 `json:"fileId,omitempty"`
	Conflict *SharedSettingConflict `json:"conflict,omitempty"`
}

type SharedSettingChange struct {
	Key        string                   `json:"key"`
	RequestID  string                   `json:"requestId"`
	State      string                   `json:"state"`
	Value      json.RawMessage          `json:"value"`
	Resolution *SharedSettingResolution `json:"resolution,omitempty"`
}

type sharedSettingDocument struct {
	Value      json.RawMessage `json:"value"`
	PriorState string          `json:"priorState"`
}

func sharedSettingPath(key string) (string, error) {
	if len(key) > 64 || !contract.PluginKey(key) {
		return "", errors.New("invalid_argument")
	}
	if IsAgentMemorySetting(key) {
		return agentMemoryDirectory + "/" + key[len(agentMemoryKeyPrefix):] + ".json", nil
	}
	return "settings/k-" + key + ".json", nil
}

func normalizeSharedSetting(value json.RawMessage) (json.RawMessage, error) {
	var decoded struct {
		Value any `json:"value"`
	}
	if len(value) == 0 || len(value) > maxSharedSettingValue ||
		contract.Decode(append(append([]byte("{\"value\":"), value...), '}'), &decoded) != nil {
		return nil, errors.New("invalid_argument")
	}
	body, err := contract.CanonicalJSON(decoded.Value)
	if err != nil || len(body) > maxSharedSettingValue {
		return nil, errors.New("invalid_argument")
	}
	return body, nil
}

func (r *Root) sharedSettingFiles() *Session {
	return &Session{root: r, owner: "platform", installation: r.coreID, read: true, write: true}
}

func (r *Root) sharedSettingState(path, version string) string {
	if path == mobileHomePath {
		return digest([]byte(path + "\x00" + version))
	}
	return digest([]byte(r.spaceID + "\x00" + path + "\x00" + version))
}

func (r *Root) sharedSettingValue(control fileControl) (SharedSetting, error) {
	if control.ContentDeleted || control.Extension != "json" || control.Size > 2*maxSharedSettingValue {
		return SharedSetting{}, ErrIncompatible
	}
	source, err := r.read("files/"+objectRelativePath(control.ModuleKey, control.ObjectID), 2*maxSharedSettingValue)
	if err != nil || int64(len(source)) != control.Size || digest(source) != control.ContentHash {
		return SharedSetting{}, errors.Join(ErrIncompatible, err)
	}
	var document sharedSettingDocument
	if contract.Decode(source, &document) != nil || !bareHashPattern.MatchString(document.PriorState) {
		return SharedSetting{}, ErrIncompatible
	}
	value, err := normalizeSharedSetting(document.Value)
	if err != nil {
		return SharedSetting{}, ErrIncompatible
	}
	return SharedSetting{Value: value, State: r.sharedSettingState(control.RelativePath, control.VersionID)}, nil
}

func (r *Root) findSharedSetting(ctx context.Context, files *Session, path string) (*fileRecord, error) {
	current, err := files.fileRecord(ctx, r.db["state"], managedFileLogicalPath+"=? AND v.revision=f.revision", path)
	if errors.Is(err, ErrNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if path == mobileHomePath {
		return current, nil
	}
	if err := r.requireConflictFile(ctx, r.db["state"], files.owner, current.control.FileID); err != nil {
		return nil, err
	}
	return current, nil
}

// Shared settings are platform-owned, one managed object per key. The default
// belongs to the caller's setting definition and is never committed on read.
func (r *Root) ReadSharedSetting(ctx context.Context, key string, initial json.RawMessage) (SharedSetting, error) {
	path, err := sharedSettingPath(key)
	if err != nil {
		return SharedSetting{}, err
	}
	value, err := normalizeSharedSetting(initial)
	if err != nil {
		return SharedSetting{}, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return SharedSetting{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return SharedSetting{}, err
	}
	current, err := r.findSharedSetting(ctx, r.sharedSettingFiles(), path)
	if err != nil {
		return SharedSetting{}, err
	}
	if current == nil {
		return SharedSetting{Value: value, State: r.sharedSettingState(path, "")}, nil
	}
	if path == mobileHomePath {
		snapshot, err := r.mobileHomeSnapshot(ctx, current.control)
		snapshot.FileID = current.control.FileID
		return snapshot, err
	}
	if IsAgentMemorySetting(key) && current.control.ContentDeleted {
		return SharedSetting{Value: value, State: r.sharedSettingState(path, current.control.VersionID)}, nil
	}
	return r.sharedSettingValue(current.control)
}

func (r *Root) ChangeSharedSetting(ctx context.Context, change SharedSettingChange) (SharedSetting, error) {
	return r.changeSharedSetting(ctx, change, "")
}

func (r *Root) changeSharedSetting(ctx context.Context, change SharedSettingChange, initialFileID string) (SharedSetting, error) {
	if contract.IsReadOnly(ctx) {
		return SharedSetting{}, ErrForbidden
	}
	path, err := sharedSettingPath(change.Key)
	if err != nil || !contract.IsID(change.RequestID) || !bareHashPattern.MatchString(change.State) {
		return SharedSetting{}, errors.New("invalid_argument")
	}
	home := path == mobileHomePath
	if change.Resolution != nil && (!home || !change.Resolution.valid(change.State)) {
		return SharedSetting{}, ErrConflict
	}
	var layout mobileLayout
	if home {
		request, encodeErr := contract.MarshalJSON(change)
		layout, err = decodeMobileLayout(change.Value)
		if err != nil || encodeErr != nil || len(request) > 8192 {
			return SharedSetting{}, errors.New("invalid_argument")
		}
	}
	value, err := normalizeSharedSetting(change.Value)
	if err != nil {
		return SharedSetting{}, err
	}
	body, err := contract.MarshalJSON(sharedSettingDocument{value, change.State})
	if err != nil {
		return SharedSetting{}, err
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return SharedSetting{}, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return SharedSetting{}, err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return SharedSetting{}, err
	}
	files := r.sharedSettingFiles()
	agentMemory := IsAgentMemorySetting(change.Key)
	withdraw := agentMemory && bytes.Equal(value, []byte("null"))
	input := PutRequest{mobileHome: home, initialFileID: initialFileID, RequestID: change.RequestID, RelativePath: &path, Extension: "json", Content: body}
	if pending, err := files.protectedInput(ctx, change.RequestID); err == nil && pending != nil {
		input.FileID, input.ExpectedRevision = pending.control.FileID, pending.control.ExpectedRevision
	} else if err != nil && !errors.Is(err, ErrNotFound) {
		return SharedSetting{}, err
	} else if prior, err := files.fileRecord(ctx, r.db["state"], "v.request_id=?", change.RequestID); err == nil {
		input.FileID, input.ExpectedRevision = prior.control.FileID, prior.control.ExpectedRevision
	} else if !errors.Is(err, ErrNotFound) {
		return SharedSetting{}, err
	} else {
		current, err := r.findSharedSetting(ctx, files, path)
		if err != nil {
			return SharedSetting{}, err
		}
		if current != nil {
			if home {
				ctx, err = r.mobileHomeWriteContext(ctx, current.control, change)
				if err != nil {
					return SharedSetting{}, err
				}
				if err := r.validateMobilePlacement(ctx, layout); err != nil {
					return SharedSetting{}, err
				}
			} else if r.sharedSettingState(path, current.control.VersionID) != change.State {
				return SharedSetting{}, ErrConflict
			}
			if change.Resolution == nil && (!agentMemory || !current.control.ContentDeleted) {
				previous, err := r.sharedSettingValue(current.control)
				if err != nil {
					return SharedSetting{}, err
				}
				if bytes.Equal(previous.Value, value) {
					if home {
						previous.FileID = current.control.FileID
						previous.State = change.State
					}
					return previous, nil
				}
			}
			input.FileID, input.ExpectedRevision = current.control.FileID, current.control.ExpectedRevision+1
		} else {
			if change.State != r.sharedSettingState(path, "") {
				return SharedSetting{}, ErrConflict
			}
			if withdraw {
				return SharedSetting{Value: value, State: change.State}, nil
			}
			if home {
				if !contract.IsID(initialFileID) || change.Resolution != nil {
					return SharedSetting{}, ErrConflict
				}
				input.FileID = initialFileID
			} else if agentMemory {
				input.FileID = change.Key[len(agentMemoryKeyPrefix):]
			} else {
				input.FileID, err = contract.NewID()
				if err != nil {
					return SharedSetting{}, err
				}
			}
		}
	}
	outcome, _, err := files.put(ctx, input, nil, withdraw)
	if err != nil {
		return SharedSetting{}, err
	}
	if outcome.control == nil || outcome.Status != "committed" {
		return SharedSetting{}, ErrUnknown
	}
	result := SharedSetting{Value: value, State: r.sharedSettingState(path, outcome.control.VersionID)}
	if home {
		result.FileID = outcome.control.FileID
	}
	return result, nil
}
