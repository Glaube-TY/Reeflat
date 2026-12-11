package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (h *Host) sidebarDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.ui.sidebars.read", DomainOperationKey: "read", Description: "读取当前空间、当前设备保存的侧栏宽度和 CAS 状态。", InputSchema: json.RawMessage(`{"type":"object","properties":{},"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var empty struct{}
			if contract.Decode(input, &empty) != nil {
				return nil, errors.New("invalid_argument")
			}
			return h.root.ReadSidebarSettings(ctx, h.device)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.ui.sidebars.write", DomainOperationKey: "write", Description: "按原 state 保存单个侧栏宽度（CSS 像素）。未知结果先读取核对，不自动重发。", InputSchema: json.RawMessage(`{"type":"object","properties":{"key":{"type":"string","pattern":"^[a-z][a-z0-9-]{0,40}-(sidebar|nav)$"},"width":{"type":"integer","minimum":48,"maximum":960},"state":{"type":"string"}},"required":["key","width","state"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Key   string `json:"key"`
				Width int    `json:"width"`
				State string `json:"state"`
			}
			if len(input) > 4096 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			return h.root.SetSidebarWidth(ctx, h.device, args.Key, args.Width, args.State)
		}},
	}
}
