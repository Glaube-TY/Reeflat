package agent

import (
	"context"
	"encoding/json"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type Memory struct {
	ID          string `json:"id"`
	Revision    int64  `json:"revision"`
	Text        string `json:"text"`
	Enabled     bool   `json:"enabled"`
	Shared      bool   `json:"shared,omitempty"`
	SharedState string `json:"sharedState,omitempty"`
}

type MemoryRevision struct {
	ModelRevision
	SharedState string `json:"sharedState,omitempty"`
}

func validMemory(value Memory) bool {
	return strings.TrimSpace(value.Text) != "" && len(value.Text) <= 1024 && !strings.ContainsRune(value.Text, 0)
}

func decodeSharedMemory(id string, setting storage.SharedSetting) (Memory, bool, error) {
	if string(setting.Value) == "null" {
		return Memory{}, false, nil
	}
	var record storedRecord[Memory]
	if contract.Decode(setting.Value, &record) != nil || record.Format != 1 || record.Value.ID != id || record.Value.Revision < 1 || record.Value.Revision >= 9007199254740991 || record.Value.Shared || record.Value.SharedState != "" || !validMemory(record.Value) {
		return Memory{}, false, storage.ErrIncompatible
	}
	record.Value.Shared, record.Value.SharedState = true, setting.State
	return record.Value, true, nil
}

func (s *Service) Memories(ctx context.Context) ([]Memory, error) {
	private, err := listRecords[Memory](ctx, s, "memory:", memoryLimit)
	if err != nil {
		return nil, err
	}
	ids, err := s.store.SharedMemoryIDs(ctx)
	if err != nil {
		return nil, err
	}
	merged := make(map[string]Memory, len(private)+len(ids))
	for _, record := range private {
		merged[record.ID] = record
	}
	for _, id := range ids {
		setting, err := s.store.ReadSharedMemory(ctx, id)
		if err != nil {
			return nil, err
		}
		record, found, err := decodeSharedMemory(id, setting)
		if err != nil {
			return nil, err
		}
		if found {
			merged[id] = record
		}
	}
	result := make([]Memory, 0, len(merged))
	for _, value := range merged {
		result = append(result, value)
	}
	slices.SortFunc(result, func(left, right Memory) int { return strings.Compare(right.ID, left.ID) })
	return result, nil
}

func (s *Service) currentMemory(ctx context.Context, id string) (Memory, storage.SharedSetting, bool, error) {
	if !contract.IsID(id) {
		return Memory{}, storage.SharedSetting{}, false, invalid
	}
	setting, err := s.store.ReadSharedMemory(ctx, id)
	if err != nil {
		return Memory{}, setting, false, err
	}
	current, found, err := decodeSharedMemory(id, setting)
	if err != nil || found {
		return current, setting, found, err
	}
	current, found, err = readRecord[Memory](ctx, s, "memory:"+id)
	return current, setting, found, err
}

func (s *Service) permitsSharedPreference(ctx context.Context, text string) error {
	models, err := listRecords[storedModel](ctx, s, "model:", modelLimit)
	if err != nil {
		return err
	}
	for _, model := range models {
		if len(model.Secret) == 0 {
			continue
		}
		if s.secrets == nil || model.Kind != s.secrets.Kind() {
			return storage.ErrForbidden
		}
		key, err := s.secrets.Unprotect(ctx, model.Secret, s.store.Scope()+":model:"+model.Model.ID)
		if err != nil {
			return storage.ErrForbidden
		}
		contains := len(key) > 0 && strings.Contains(text, string(key))
		clear(key)
		if contains {
			return invalid
		}
	}
	return nil
}

func (s *Service) SaveMemory(ctx context.Context, value Memory) (Memory, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	value.Text = strings.TrimSpace(value.Text)
	if !validMemory(value) {
		return Memory{}, invalid
	}
	existing := value.ID != ""
	if !existing {
		rows, err := s.Memories(ctx)
		if err != nil {
			return Memory{}, err
		}
		if len(rows) >= memoryLimit || value.Revision != 0 || value.SharedState != "" {
			return Memory{}, invalid
		}
		value.ID, err = contract.NewID()
		if err != nil {
			return Memory{}, err
		}
	}
	current, setting, found, err := s.currentMemory(ctx, value.ID)
	if err != nil {
		return Memory{}, err
	}
	if existing != found || found && (current.Revision != value.Revision || current.SharedState != value.SharedState) {
		return Memory{}, storage.ErrConflict
	}
	if value.Revision >= 9007199254740990 {
		return Memory{}, storage.ErrConflict
	}
	value.Revision++
	share := value.Shared
	value.Shared, value.SharedState = false, ""
	if share {
		if err = s.permitsSharedPreference(ctx, value.Text); err != nil {
			return Memory{}, err
		}
		encoded, err := json.Marshal(storedRecord[Memory]{Format: 1, Value: value})
		if err != nil {
			return Memory{}, err
		}
		result, err := s.store.WriteSharedMemory(ctx, value.ID, setting.State, encoded)
		if err != nil {
			return Memory{}, err
		}
		value.Shared, value.SharedState = true, result.State
		return value, nil
	}
	if err = saveRecord(ctx, s, "memory:"+value.ID, value); err != nil {
		return Memory{}, err
	}
	if current.Shared {
		if _, err = s.store.WriteSharedMemory(ctx, value.ID, setting.State, json.RawMessage("null")); err != nil {
			return Memory{}, err
		}
	}
	return value, nil
}

func (s *Service) DeleteMemory(ctx context.Context, change MemoryRevision) (bool, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current, setting, found, err := s.currentMemory(ctx, change.ID)
	if err != nil {
		return false, err
	}
	if !found || current.Revision != change.Revision || current.SharedState != change.SharedState {
		return false, storage.ErrConflict
	}
	if err = s.store.Write(ctx, "memory:"+change.ID, nil); err != nil {
		return false, err
	}
	if current.Shared {
		_, err = s.store.WriteSharedMemory(ctx, change.ID, setting.State, json.RawMessage("null"))
	}
	return err == nil, err
}
