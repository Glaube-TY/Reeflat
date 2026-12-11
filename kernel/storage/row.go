package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrTypedRow = errors.New("invalid_typed_row")
var sqlTimePattern = regexp.MustCompile("^([0-9]{4}|[+-][0-9]{6})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})\\.000Z$")

func sqlInteger(value any) (int64, bool) {
	switch number := value.(type) {
	case int64:
		return number, true
	case int:
		return int64(number), true
	}
	return 0, false
}

func wireInteger(value any) (int64, bool) {
	if number, ok := value.(json.Number); ok {
		result, err := number.Int64()
		return result, err == nil
	}
	return sqlInteger(value)
}

func (c rowColumn) encode(value any) (any, error) {
	if value == nil {
		if c.nullable {
			return nil, nil
		}
		return nil, ErrTypedRow
	}
	switch c.kind {
	case "string":
		if c.blob {
			bytes, ok := value.([]byte)
			if !ok || !utf8.Valid(bytes) {
				return nil, ErrTypedRow
			}
			return string(bytes), nil
		}
		text, ok := value.(string)
		if ok && utf8.ValidString(text) {
			return text, nil
		}
	case "int", "bool", "dateTime":
		number, ok := sqlInteger(value)
		if !ok {
			return nil, ErrTypedRow
		}
		switch c.kind {
		case "int":
			return number, nil
		case "bool":
			if number == 0 || number == 1 {
				return number == 1, nil
			}
		case "dateTime":
			if number >= -maxSQLTime && number <= maxSQLTime {
				return formatSQLTime(number), nil
			}
		}
	}
	return nil, ErrTypedRow
}

func (c rowColumn) decode(value any) (any, error) {
	if value == nil {
		if c.nullable {
			return nil, nil
		}
		return nil, ErrTypedRow
	}
	switch c.kind {
	case "string":
		text, ok := value.(string)
		if !ok || !utf8.ValidString(text) {
			return nil, ErrTypedRow
		}
		if c.blob {
			return []byte(text), nil
		}
		return text, nil
	case "int":
		if number, ok := wireInteger(value); ok {
			return number, nil
		}
	case "bool":
		if value, ok := value.(bool); ok {
			if value {
				return int64(1), nil
			}
			return int64(0), nil
		}
	case "dateTime":
		if value, ok := value.(string); ok {
			return parseSQLTime(value)
		}
	}
	return nil, ErrTypedRow
}

// EncodeRow validates every SQL column before producing the single Shared wire representation.
func (r *RowPlan) EncodeRow(row map[string]any) (map[string]any, error) {
	if r == nil {
		return nil, ErrTypedRow
	}
	result, err := encodeRowColumns(r.columns, row)
	if err != nil {
		return nil, err
	}
	id := result[r.spec.idKey].(string)
	revision, _ := sqlInteger(row["revision"])
	created, _ := sqlInteger(row["created_at"])
	updated, _ := sqlInteger(row["updated_at"])
	if !contract.IsID(id) || revision < 1 || revision > maxSafeInteger || created > updated {
		return nil, ErrTypedRow
	}
	if raw := row["deleted_at"]; raw != nil {
		deleted, _ := sqlInteger(raw)
		if deleted < created || deleted > updated {
			return nil, ErrTypedRow
		}
	}
	for key, field := range r.spec.fields {
		value := result[key]
		if value == nil && field.nullable {
			continue
		}
		switch field.kind {
		case "text":
			text := value.(string)
			length := int64(utf8.RuneCountInString(text))
			if strings.ContainsRune(text, 0) || length < field.min || length > field.max {
				return nil, ErrTypedRow
			}
		case "reference":
			if !contract.IsID(value.(string)) {
				return nil, ErrTypedRow
			}
		case "integer":
			number := value.(int64)
			if number < field.min || number > field.max {
				return nil, ErrTypedRow
			}
		}
	}
	if reference := r.spec.reference; reference != nil {
		if !contract.IsID(result["sourceId"].(string)) || !contract.IsID(result["targetId"].(string)) {
			return nil, ErrTypedRow
		}
		for _, field := range []string{"sourceProvider", "sourceKey", "sourceDomainKey", "sourceEntityTypeKey"} {
			if !machineKey(result[field].(string)) {
				return nil, ErrTypedRow
			}
		}
		if result["sourceKind"] != "entity" || result["targetKind"] != reference.kind ||
			result["targetDomainKey"] != r.module || result["targetEntityTypeKey"] != reference.target ||
			result["relationTypeKey"] != reference.relation {
			return nil, ErrTypedRow
		}
	}
	return result, nil
}

func (r *RowPlan) DecodeRow(payload map[string]any) (map[string]any, error) {
	if r == nil || len(r.columns) == 0 || len(payload) != len(r.columns) {
		return nil, ErrTypedRow
	}
	row := make(map[string]any, len(payload))
	for _, column := range r.columns {
		value, exists := payload[column.field]
		decoded, err := column.decode(value)
		if !exists || err != nil {
			return nil, ErrTypedRow
		}
		row[column.name] = decoded
	}
	if _, err := r.EncodeRow(row); err != nil {
		return nil, err
	}
	return row, nil
}

func formatSQLTime(seconds int64) string {
	value := time.Unix(seconds, 0).UTC()
	year := fmt.Sprintf("%04d", value.Year())
	if value.Year() < 0 || value.Year() > 9999 {
		year = fmt.Sprintf("%+07d", value.Year())
	}
	return fmt.Sprintf("%s-%02d-%02dT%02d:%02d:%02d.000Z", year,
		value.Month(), value.Day(), value.Hour(), value.Minute(), value.Second())
}

func parseSQLTime(text string) (int64, error) {
	parts := sqlTimePattern.FindStringSubmatch(text)
	if parts == nil {
		return 0, ErrTypedRow
	}
	values := make([]int, 6)
	for i := range values {
		values[i], _ = strconv.Atoi(parts[i+1])
	}
	seconds := time.Date(values[0], time.Month(values[1]), values[2], values[3], values[4], values[5], 0, time.UTC).Unix()
	if seconds < -maxSQLTime || seconds > maxSQLTime || formatSQLTime(seconds) != text {
		return 0, ErrTypedRow
	}
	return seconds, nil
}

func encodeRowColumns(columns []rowColumn, row map[string]any) (map[string]any, error) {
	if len(columns) == 0 || len(row) != len(columns) {
		return nil, ErrTypedRow
	}
	result := make(map[string]any, len(columns))
	for _, column := range columns {
		raw, exists := row[column.name]
		value, err := column.encode(raw)
		if !exists || err != nil {
			return nil, ErrTypedRow
		}
		result[column.field] = value
	}
	return result, nil
}
