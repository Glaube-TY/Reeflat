package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) mobileNavigationDefinitions() []broker.Definition {
	valueSchema := `{"type":"object","properties":{"pinned":{"type":"array","maxItems":2048,"uniqueItems":true,"items":{"type":"string"}},"selected":{"type":["string","null"]},"shortcut":{"type":["string","null"]},"slots":{"type":"integer","enum":[6,7]},"iconsOnly":{"type":"boolean","description":"仅显示导航图标；省略时为 false（图标与文字）。"}},"required":["pinned","selected","shortcut","slots"],"additionalProperties":false}`
	output := json.RawMessage(`{"type":"object","properties":{"state":{"type":"string"},"configured":{"type":"boolean"},"value":` + valueSchema + `},"required":["state","configured","value"],"additionalProperties":false}`)
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.ui.mobile.read", DomainOperationKey: "read", Description: "读取本设备的移动导航：固定组件、选中页面、侧向直达、同屏上限及图标显示模式。引用已有 Panel，配置不参与同步。", InputSchema: json.RawMessage(`{"type":"object","properties":{},"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var empty struct{}
			if contract.Decode(input, &empty) != nil {
				return nil, errors.New("invalid_argument")
			}
			return h.root.ReadMobileNavigation(ctx, h.device)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.ui.mobile.write", DomainOperationKey: "write", Description: "按原 state 保存本设备移动导航及图标显示模式；只接受当前空间的有效 Panel UUID。未知结果先读取核对，不自动重发。", InputSchema: json.RawMessage(`{"type":"object","properties":{"state":{"type":"string"},"value":` + valueSchema + `},"required":["state","value"],"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				State string                   `json:"state"`
				Value storage.MobileNavigation `json:"value"`
			}
			if len(input) > 131072 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			h.mutation.Lock()
			defer h.mutation.Unlock()
			if err := h.write(ctx); err != nil {
				return nil, err
			}
			return h.root.SetMobileNavigation(ctx, h.device, args.State, args.Value)
		}},
	}
}
