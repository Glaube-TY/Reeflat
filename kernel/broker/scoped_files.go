package broker

import (
	"context"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (d *Directory) registerScopedFiles() {
	defs := []Definition{
		{Descriptor{OperationID: "files.grants.list", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ExternalFileGrants(ctx)
		}},
		{Descriptor{OperationID: "files.scoped.read", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.ScopedFileReadRequest
			if len(input) > 16384 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReadScopedFile(ctx, args)
		}},
		{Descriptor{OperationID: "files.scoped.begin", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.ScopedFileBeginRequest
			if len(input) > 16384 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).BeginScopedFile(ctx, args)
		}},
		{Descriptor{OperationID: "files.scoped.append", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileAppendRequest
			if len(input) > 16384 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).AppendScopedFile(ctx, args)
		}},
	}
	defs = append(defs, Definition{Descriptor{OperationID: "files.scoped.pending", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
		if string(input) != "{}" {
			return nil, errors.New("invalid_argument")
		}
		return fileSession(ctx).PendingScopedFiles(ctx)
	}})
	for _, action := range []string{"commit", "outcome", "forget", "cancel", "reconcile"} {
		effect := "write"
		if action == "outcome" {
			effect = "read"
		}
		defs = append(defs, Definition{Descriptor{OperationID: "files.scoped." + action, DomainOperationKey: effect}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				RequestID string `json:"requestId"`
				Revision  int64  `json:"revision,omitempty"`
			}
			if len(input) > 1024 || contract.Decode(input, &args) != nil || !contract.IsID(args.RequestID) {
				return nil, errors.New("invalid_argument")
			}
			switch action {
			case "commit":
				return fileSession(ctx).CommitScopedFile(ctx, args.RequestID, args.Revision)
			case "reconcile":
				return fileSession(ctx).ReconcileScopedFile(ctx, args.RequestID)
			case "cancel":
				return nil, fileSession(ctx).CancelScopedFile(ctx, args.RequestID)
			case "outcome":
				return fileSession(ctx).ScopedFileOutcome(ctx, args.RequestID)
			default:
				return nil, fileSession(ctx).ForgetScopedFile(ctx, args.RequestID)
			}
		}})
	}
	if _, err := d.Register(defs, nil); err != nil {
		panic(err)
	}
}
