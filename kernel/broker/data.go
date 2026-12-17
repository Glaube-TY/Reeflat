package broker

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type RecordEffect struct {
	Value   any
	Changed bool
}

func (effect RecordEffect) MarshalJSON() ([]byte, error) { return contract.MarshalJSON(effect.Value) }

func decodeDataArgs(input json.RawMessage, target any, required ...string) (map[string]json.RawMessage, error) {
	if len(input) > 16*1024-512 {
		return nil, storage.ErrBodyTooLarge
	}
	if contract.Decode(input, target) != nil {
		return nil, errors.New("invalid_argument")
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(input, &fields) != nil || fields == nil {
		return nil, errors.New("invalid_argument")
	}
	for key, value := range fields {
		if string(value) == "null" && key != "cursor" {
			return nil, errors.New("invalid_argument")
		}
	}
	for _, key := range required {
		if _, ok := fields[key]; !ok {
			return nil, errors.New("invalid_argument")
		}
	}
	return fields, nil
}

func (d *Directory) registerData() {
	definitions := []Definition{
		{Descriptor{OperationID: "data.attachment.read", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.AttachmentRead
			if _, err := decodeDataArgs(input, &request, "attachmentId", "versionId", "offset"); err != nil {
				return nil, err
			}
			session := fileSession(ctx)
			value, err := session.ReadAttachment(ctx, request)
			return recordReceipt(ctx, session, value, false), err
		}},
		{Descriptor{OperationID: "data.attachment.write", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.AttachmentWrite
			if _, err := decodeDataArgs(input, &request, "requestId", "expectedRevision", "manifest", "offset", "name", "mime"); err != nil {
				return nil, err
			}
			session := fileSession(ctx)
			value, changed, err := session.WriteAttachment(ctx, request)
			return recordReceipt(ctx, session, value, changed), err
		}},
		{Descriptor{OperationID: "data.get", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.RecordGetRequest
			if _, err := decodeDataArgs(input, &request, "typeKey", "entityId"); err != nil {
				return nil, err
			}
			session := fileSession(ctx)
			prepared, err := session.PrepareRecordContext(ctx, request.TypeKey)
			if err != nil {
				return nil, err
			}
			value, err := session.GetRecord(prepared, request)
			return recordReceipt(prepared, session, value, false), err
		}},
		{Descriptor{OperationID: "data.list", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.RecordListRequest
			fields, err := decodeDataArgs(input, &request, "typeKey")
			if err != nil {
				return nil, err
			}
			if _, present := fields["limit"]; present && request.Limit == 0 {
				return nil, errors.New("invalid_argument")
			}
			var filters []map[string]json.RawMessage
			if encoded, present := fields["filters"]; present {
				if json.Unmarshal(encoded, &filters) != nil || len(filters) > 32 {
					return nil, errors.New("invalid_argument")
				}
				for _, filter := range filters {
					if len(filter) != 3 || filter["field"] == nil || filter["op"] == nil || filter["value"] == nil {
						return nil, errors.New("invalid_argument")
					}
				}
			}
			session := fileSession(ctx)
			prepared, err := session.PrepareRecordContext(ctx, request.TypeKey)
			if err != nil {
				return nil, err
			}
			value, err := session.ListRecords(prepared, request)
			return recordReceipt(prepared, session, value, false), err
		}},
	}
	definitions = append(definitions, dataWriteDefinitions()...)
	if _, err := d.Register(definitions, nil); err != nil {
		panic(err)
	}
}

func dataWriteDefinitions() []Definition {
	definitions := []Definition{
		{Descriptor{OperationID: "data.commit", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.RecordCommitRequest
			fields, err := decodeDataArgs(input, &request, "requestId", "mutations")
			if err != nil {
				return nil, err
			}
			var mutations []map[string]json.RawMessage
			if json.Unmarshal(fields["mutations"], &mutations) != nil || len(mutations) < 1 || len(mutations) > 32 {
				return nil, errors.New("invalid_argument")
			}
			for _, mutation := range mutations {
				expected := 5
				if value, present := mutation["replace"]; present {
					if string(value) != "true" && string(value) != "false" {
						return nil, errors.New("invalid_argument")
					}
					expected++
				}
				if len(mutation) != expected || mutation["operation"] == nil || mutation["typeKey"] == nil || mutation["entityId"] == nil || mutation["expectedRevision"] == nil || mutation["values"] == nil {
					return nil, errors.New("invalid_argument")
				}
			}
			session := fileSession(ctx)
			types := make([]string, len(request.Mutations))
			for i, mutation := range request.Mutations {
				types[i] = mutation.TypeKey
			}
			prepared, err := session.PrepareRecordContext(ctx, types...)
			if err != nil {
				return nil, err
			}
			value, changed, err := session.CommitRecords(prepared, request)
			return recordReceipt(prepared, session, RecordEffect{value, changed}, changed), err
		}},
		{Descriptor{OperationID: "data.pending", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "null" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).PendingRecordWrites(ctx)
		}},
	}
	for _, operation := range []string{"create", "update", "patch", "delete", "restore"} {
		definitions = append(definitions, Definition{Descriptor{OperationID: "data." + operation, DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request storage.RecordWriteRequest
			required := []string{"requestId", "typeKey", "entityId"}
			if operation == "patch" {
				required = append(required, "values", "readHeads")
			} else if operation != "create" {
				required = append(required, "expectedRevision")
			}
			if operation == "create" || operation == "update" {
				required = append(required, "values")
			}
			fields, err := decodeDataArgs(input, &request, required...)
			if err != nil {
				return nil, err
			}
			expected := len(required)
			if fields["replace"] != nil && operation == "update" {
				expected++
			}
			if len(fields) != expected {
				return nil, errors.New("invalid_argument")
			}
			session := fileSession(ctx)
			prepared, err := session.PrepareRecordContext(ctx, request.TypeKey)
			if err != nil {
				return nil, err
			}
			value, changed, err := session.WriteRecord(prepared, operation, request)
			return recordReceipt(prepared, session, RecordEffect{value, changed}, changed), err
		}})
	}
	for _, operation := range []string{"outcome", "forget"} {
		definitions = append(definitions, Definition{Descriptor{OperationID: "data." + operation, DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				RequestID string `json:"requestId"`
			}
			if _, err := decodeDataArgs(input, &request, "requestId"); err != nil {
				return nil, err
			}
			if operation == "forget" {
				return nil, fileSession(ctx).ForgetRecordWrite(ctx, request.RequestID)
			}
			return fileSession(ctx).RecordWriteOutcome(ctx, request.RequestID)
		}})
	}
	return definitions
}

func recordReceipt(ctx context.Context, session *storage.Session, value any, changed bool) CallEffect {
	return CallEffect{Value: value, MayWrite: changed, Current: func(context.Context) error { return session.RecordContextCurrent(ctx) }}
}
