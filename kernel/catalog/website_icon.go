package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) websiteIconDefinition() broker.Definition {
	return broker.Definition{Descriptor: broker.Descriptor{OperationID: "system.links.icon", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		current, err := h.systemAccess(ctx, "system.links.icon", false)
		if err != nil {
			return nil, err
		}
		var args struct {
			URI string `json:"uri"`
		}
		if !systemInput(input, &args, "uri") {
			return nil, platform.ErrInvalid
		}
		icon, err := platform.WebsiteIcon(ctx, args.URI)
		if err != nil {
			return nil, err
		}
		value, err := systemIconValue(icon)
		return broker.CallEffect{Value: value, Current: current}, err
	}}
}

func (h *Host) normalizeIconDefinition() broker.Definition {
	return broker.Definition{Descriptor: broker.Descriptor{OperationID: "system.icons.normalize", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
		if caller == nil || caller.host != h {
			return nil, storage.ErrForbidden
		}
		if err := caller.current(ctx); err != nil {
			return nil, err
		}
		var args struct {
			PNGBase64 string `json:"pngBase64"`
		}
		if !systemInput(input, &args, "pngBase64") || len(args.PNGBase64) > 10924 {
			return nil, platform.ErrInvalid
		}
		data, err := base64.StdEncoding.Strict().DecodeString(args.PNGBase64)
		if err != nil {
			return nil, platform.ErrInvalid
		}
		icon, err := platform.NormalizeIcon(data)
		if err != nil {
			return nil, err
		}
		value, err := systemIconValue(icon)
		return broker.CallEffect{Value: value, Current: caller.current}, err
	}}
}
