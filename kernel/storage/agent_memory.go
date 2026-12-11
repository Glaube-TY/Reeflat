package storage

import (
	"context"
	"encoding/json"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const agentMemoryKeyPrefix = "agent-memory-"
const agentMemoryDirectory = "settings/agent-memory"

func IsAgentMemorySetting(key string) bool {
	id, prefixed := strings.CutPrefix(key, agentMemoryKeyPrefix)
	return prefixed && contract.IsID(id)
}

func (s AgentDeviceStore) ReadSharedMemory(ctx context.Context, id string) (SharedSetting, error) {
	if !contract.IsID(id) {
		return SharedSetting{}, ErrForbidden
	}
	return s.root.ReadSharedSetting(ctx, agentMemoryKeyPrefix+id, json.RawMessage("null"))
}

func (s AgentDeviceStore) WriteSharedMemory(ctx context.Context, id, state string, body json.RawMessage) (SharedSetting, error) {
	if !contract.IsID(id) {
		return SharedSetting{}, ErrForbidden
	}
	request, err := contract.NewID()
	if err != nil {
		return SharedSetting{}, err
	}
	return s.root.ChangeSharedSetting(ctx, SharedSettingChange{Key: agentMemoryKeyPrefix + id, RequestID: request, State: state, Value: body})
}

func (s AgentDeviceStore) SharedMemoryIDs(ctx context.Context) ([]string, error) {
	files := s.root.sharedSettingFiles()
	request := FileListRequest{PathPrefix: agentMemoryDirectory, Extension: "json", Limit: 20}
	result := []string{}
	for batch := 0; batch < 7; batch++ {
		page, err := files.ListFiles(ctx, request)
		if err != nil {
			return nil, err
		}
		for _, file := range page.Items {
			suffix, ok := strings.CutPrefix(file.Path, agentMemoryDirectory+"/")
			id, extension := strings.CutSuffix(suffix, ".json")
			if !ok || !extension || !contract.IsID(id) || file.FileID != id {
				return nil, ErrIncompatible
			}
			result = append(result, id)
		}
		if page.NextCursor == nil {
			return result, nil
		}
		request.Cursor = page.NextCursor
	}
	return nil, ErrBodyTooLarge
}
