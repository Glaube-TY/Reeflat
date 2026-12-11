package runner

import (
	"context"
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// DeliverConfiguration shares the ordinary VM queue, SDK pump and execution budgets.
func (s *Service) DeliverConfiguration(ctx context.Context, input json.RawMessage) (json.RawMessage, error) {
	value, err := DecodeServiceValue(input)
	if err != nil {
		return nil, ErrInput
	}
	snapshot, ok := value.(map[string]any)
	if !ok || len(snapshot) != 3 {
		return nil, ErrInput
	}
	revision, ok := snapshot["revision"].(json.Number)
	number, nerr := revision.Int64()
	request, requestOK := snapshot["requestId"].(string)
	values, valuesOK := snapshot["values"].(map[string]any)
	if !ok || nerr != nil || number < 1 || number > 9007199254740991 || !requestOK || !contract.IsID(request) || !valuesOK || len(values) != len(s.declaration.Configuration) || len(values) == 0 {
		return nil, ErrInput
	}
	for _, field := range s.declaration.Configuration {
		if !field.Accepts(values[field.Key]) {
			return nil, ErrInput
		}
	}
	return s.invoke(ctx, "", input, "configuration")
}
