package syncv1

import (
	"bytes"
	"encoding/json"
	"errors"
	"maps"
	"slices"
)

func Encode(value any) ([]byte, error) {
	switch value := value.(type) {
	case map[string]Field:
		if value == nil {
			return []byte("null"), nil
		}
		var output bytes.Buffer
		output.WriteByte('{')
		for index, name := range slices.Sorted(maps.Keys(value)) {
			field := value[name]
			if !json.Valid(field.Value) {
				return nil, errors.New("invalid_field_value")
			}
			key, err := json.Marshal(name)
			if err != nil {
				return nil, err
			}
			clock, err := json.Marshal(field.Clock)
			if err != nil {
				return nil, err
			}
			if index != 0 {
				output.WriteByte(',')
			}
			output.Write(key)
			output.WriteString(":{\"value\":")
			output.Write(field.Value)
			output.WriteString(",\"clock\":")
			output.Write(clock)
			output.WriteByte('}')
		}
		output.WriteByte('}')
		return output.Bytes(), nil
	case Entity:
		if len(value.Opaque) == 0 {
			return json.Marshal(value)
		}
		fields, err := Encode(value.Opaque)
		if err != nil {
			return nil, err
		}
		value.Opaque = nil
		return addWireField(value, "opaque", fields)
	case CommittedChange:
		entity, err := Encode(value.Entity)
		if err != nil {
			return nil, err
		}
		operation, err := json.Marshal(value.Op)
		if err != nil {
			return nil, err
		}
		return appendWireField(entity, "op", operation), nil
	case CommittedUnit:
		changes, err := wireList(value.Changes)
		if err != nil {
			return nil, err
		}
		value.Changes = nil
		return addWireField(value, "changes", changes)
	case Entry:
		units, err := wireList(value.Units)
		if err != nil {
			return nil, err
		}
		value.Units = nil
		return addWireField(value, "units", units)
	case Page:
		var items bytes.Buffer
		items.WriteByte('[')
		for index, item := range value.Entries {
			if !json.Valid(item) {
				return nil, errors.New("invalid_log_entry")
			}
			if index != 0 {
				items.WriteByte(',')
			}
			items.Write(item)
		}
		items.WriteByte(']')
		value.Entries = nil
		return addWireField(value, "entries", items.Bytes())
	case BaselinePage:
		entities, err := wireList(value.Entities)
		if err != nil {
			return nil, err
		}
		value.Entities = nil
		return addWireField(value, "entities", entities)
	default:
		return json.Marshal(value)
	}
}

func wireList[T any](items []T) ([]byte, error) {
	var output bytes.Buffer
	output.WriteByte('[')
	for index, item := range items {
		body, err := Encode(item)
		if err != nil {
			return nil, err
		}
		if index != 0 {
			output.WriteByte(',')
		}
		output.Write(body)
	}
	output.WriteByte(']')
	return output.Bytes(), nil
}

func addWireField(value any, name string, source []byte) ([]byte, error) {
	encoded, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	return appendWireField(encoded, name, source), nil
}

func appendWireField(object []byte, name string, source []byte) []byte {
	encoded := append(object[:len(object)-1], ",\""+name+"\":"...)
	encoded = append(encoded, source...)
	return append(encoded, '}')
}
