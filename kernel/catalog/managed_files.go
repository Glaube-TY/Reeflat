package catalog

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) managedFileDefinition() broker.Definition {
	return broker.Definition{Descriptor: broker.Descriptor{OperationID: "system.files.open", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		current, err := h.systemAccess(ctx, "system.files.open", true)
		if err != nil {
			return nil, err
		}
		var args storage.FileOpenRequest
		if !systemInput(input, &args, "fileId", "revision", "name") || !storage.ValidFileOpenRequest(args) {
			return nil, platform.ErrInvalid
		}
		native, ok := h.system.(platform.ManagedFileOpener)
		if !ok {
			return nil, runner.ErrUnavailable
		}
		caller := ctx.Value(pluginBindingKey{}).(*binding)
		file, err := caller.session.PrepareFileOpen(ctx, args)
		if err != nil {
			switch broker.ErrorCode(err) {
			case "invalid_argument", "forbidden", "not_found", "conflict", "body_too_large":
				return nil, err
			default:
				return nil, runner.ErrUnavailable
			}
		}
		return h.executeSystem(ctx, "system.files.open", input, current, func(call context.Context) error { return native.OpenManagedFile(call, file) })
	}}
}
