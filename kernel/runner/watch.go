package runner

import (
	"context"
	"encoding/json"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type callbackModeKey struct{}

func IsWatchCallback(ctx context.Context) bool {
	mode := ctx.Value(callbackModeKey{})
	return mode == "watch" || mode == "notice"
}

// DeliverWatch uses the same VM queue, budget and SDK pump as public operations.
func (s *Service) DeliverWatch(parent context.Context, slot int, event json.RawMessage, notice bool) (json.RawMessage, error) {
	if slot < 0 || slot >= 16 {
		return nil, ErrInput
	}
	value, err := DecodeServiceValue(event)
	if err != nil {
		return nil, ErrInput
	}
	fields, ok := value.(map[string]any)
	if !ok || len(fields) != 4 {
		return nil, ErrInput
	}
	id, _ := fields["subscriptionId"].(string)
	kind, _ := fields["kind"].(string)
	sequence, ok := fields["sequence"].(json.Number)
	number, nerr := sequence.Int64()
	if !ok || nerr != nil || number < 1 || number > 9007199254740991 || !contract.IsID(id) {
		return nil, ErrInput
	}
	mode := "watch"
	if notice {
		code, ok := fields["code"].(string)
		if kind != "closed" || !ok || len(code) < 1 || len(code) > 128 {
			return nil, ErrInput
		}
		mode = "notice"
	} else {
		if kind != "changed" && kind != "event" {
			return nil, ErrInput
		}
		if _, ok := fields["value"]; !ok {
			return nil, ErrInput
		}
	}
	return s.invoke(parent, strconv.Itoa(slot), event, mode)
}
