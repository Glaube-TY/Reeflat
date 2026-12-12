package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) sharedSettingDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.settings.shared.read", DomainOperationKey: "read",
			Description:  "Read an extensible workspace setting with its default and compare-and-set token.",
			InputSchema:  json.RawMessage(`{"type":"object","properties":{"key":{"type":"string"},"defaultValue":{}},"required":["key","defaultValue"],"additionalProperties":false}`),
			OutputSchema: json.RawMessage(`{"type":"object","properties":{"value":{},"state":{"type":"string"},"fileId":{"type":"string"},"conflict":{"type":"object"}},"required":["value","state"],"additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Key          string          `json:"key"`
					DefaultValue json.RawMessage `json:"defaultValue"`
				}
				if len(input) > 8192 || contract.Decode(input, &request) != nil {
					return nil, errors.New("invalid_argument")
				}
				if storage.IsAgentMemorySetting(request.Key) {
					return nil, storage.ErrForbidden
				}
				return h.root.ReadSharedSetting(ctx, request.Key, request.DefaultValue)
			}},
		{Descriptor: broker.Descriptor{OperationID: "platform.settings.shared.change", DomainOperationKey: "write",
			Description:  "Set one workspace setting by key and state. Reuse the original request ID when observing an uncertain result.",
			InputSchema:  json.RawMessage(`{"type":"object","properties":{"key":{"type":"string"},"requestId":{"type":"string","format":"uuid"},"state":{"type":"string"},"value":{},"resolution":{"type":"object","properties":{"heads":{"type":"array","items":{"type":"string"}},"fingerprint":{"type":"string"}},"required":["heads","fingerprint"],"additionalProperties":false}},"required":["key","requestId","state","value"],"additionalProperties":false}`),
			OutputSchema: json.RawMessage(`{"type":"object","properties":{"value":{},"state":{"type":"string"},"fileId":{"type":"string"}},"required":["value","state"],"additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request storage.SharedSettingChange
				if len(input) > 8192 || contract.Decode(input, &request) != nil {
					return nil, errors.New("invalid_argument")
				}
				if err := h.write(ctx); err != nil {
					return nil, err
				}
				if storage.IsAgentMemorySetting(request.Key) {
					return nil, storage.ErrForbidden
				}
				return h.root.ChangeSharedSetting(ctx, request)
			}},
	}
}
