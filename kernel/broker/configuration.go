package broker

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type ConfigurationEffect struct {
	Snapshot storage.ConfigurationSnapshot
	Changed  bool
}

func (effect ConfigurationEffect) MarshalJSON() ([]byte, error) { return json.Marshal(effect.Snapshot) }
func (d *Directory) registerConfiguration() {
	definitions := []Definition{
		{Descriptor{OperationID: "config.read", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "null" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReadConfiguration(ctx)
		}},
		{Descriptor{OperationID: "config.write", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.ConfigurationWriteRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "revision", "values"); err != nil {
				return nil, err
			}
			snapshot, changed, err := fileSession(ctx).WriteConfiguration(ctx, args)
			return ConfigurationEffect{snapshot, changed}, err
		}},
	}
	if _, err := d.Register(definitions, nil); err != nil {
		panic(err)
	}
}
