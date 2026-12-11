package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (b *binding) invokeCollection(ctx context.Context, operation *contract.HostedCollectionOperation, input json.RawMessage, fields map[string]any) (any, error) {
	typeKey := operation.CollectionKey
	prepared, err := b.session.PrepareRecordContext(ctx, typeKey)
	if err != nil {
		return nil, err
	}
	effect := broker.CallEffect{Current: func(context.Context) error { return b.session.RecordContextCurrent(prepared) }}
	switch operation.Action {
	case "list":
		request := storage.RecordListRequest{}
		if contract.Decode(input, &request) != nil {
			return nil, runner.ErrInput
		}
		request.TypeKey = typeKey
		effect.Value, err = b.session.ListRecords(prepared, request)
	case "get":
		includeDeleted, _ := fields["includeDeleted"].(bool)
		effect.Value, err = b.session.GetRecord(prepared, storage.RecordGetRequest{TypeKey: typeKey, EntityID: fields["entityId"].(string), IncludeDeleted: includeDeleted})
	case "outcome":
		if !b.session.DataWriteAllowed() {
			return nil, storage.ErrForbidden
		}
		var outcome map[string]any
		outcome, err = b.session.RecordWriteOutcome(prepared, fields["requestId"].(string))
		if outcome["typeKey"] == typeKey {
			effect.Value = outcome
		}
	default:
		if contract.IsReadOnly(ctx) || !b.session.DataWriteAllowed() {
			return nil, storage.ErrForbidden
		}
		request := storage.RecordWriteRequest{TypeKey: typeKey, EntityID: fields["entityId"].(string), RequestID: fields["requestId"].(string)}
		if revision, exists := fields["expectedRevision"]; exists {
			number, _ := revision.(json.Number).Float64()
			request.ExpectedRevision = int64(number)
		}
		request.Values, _ = fields["values"].(map[string]any)
		request.Replace, _ = fields["replace"].(bool)
		effect.Value, effect.MayWrite, err = b.session.WriteRecord(prepared, operation.Action, request)
		if effect.MayWrite || errors.Is(err, storage.ErrUnknown) {
			b.dirty.Store(true)
		}
	}
	return effect, err
}
