package storage

import (
	"encoding/json"
	"errors"
	"regexp"
	"slices"
	"sort"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrDeclaration = errors.New("invalid_storage_declaration")
var domainKeyPattern = regexp.MustCompile("^[a-z][a-z0-9]*([._-][a-z0-9]+)*$")
var fieldKeyPattern = regexp.MustCompile("^[a-z][a-zA-Z0-9]{0,63}$")

const maxSafeInteger int64 = 9007199254740991
const maxSQLTime int64 = 8640000000000

type scalarField struct {
	kind, target string
	nullable     bool
	min, max     int64
}

type referenceType struct{ intent, target, kind, relation string }
type storageType struct {
	key, idKey           string
	fields               map[string]scalarField
	unique, activeUnique [][]string
	reference            *referenceType
}

var referenceFields = []string{
	"relationTypeKey", "sourceDomainKey", "sourceEntityTypeKey", "sourceId",
	"sourceKey", "sourceKind", "sourceProvider", "targetDomainKey",
	"targetEntityTypeKey", "targetId", "targetKind",
}

func machineKey(key string) bool {
	return len(key) <= 128 && domainKeyPattern.MatchString(key)
}

func exactObject(value any, keys ...string) (map[string]any, bool) {
	object, ok := value.(map[string]any)
	if !ok || len(object) != len(keys) {
		return nil, false
	}
	for _, key := range keys {
		if _, ok := object[key]; !ok {
			return nil, false
		}
	}
	return object, true
}

func declaredInteger(value any) (int64, bool) {
	number, ok := value.(json.Number)
	if !ok {
		return 0, false
	}
	result, err := number.Int64()
	return result, err == nil
}

func decodeField(value any) (scalarField, error) {
	raw, ok := value.(map[string]any)
	if !ok {
		return scalarField{}, ErrDeclaration
	}
	kind, _ := raw["type"].(string)
	nullable, validNullable := raw["nullable"].(bool)
	keys := []string{"type", "nullable"}
	switch kind {
	case "text":
		keys = append(keys, "minLength", "maxLength")
	case "integer":
		keys = append(keys, "minimum", "maximum")
	case "reference":
		keys = append(keys, "targetType")
	case "timestamp", "boolean":
	default:
		return scalarField{}, ErrDeclaration
	}
	if _, ok := exactObject(raw, keys...); !ok || !validNullable {
		return scalarField{}, ErrDeclaration
	}
	result := scalarField{kind: kind, nullable: nullable}
	if kind == "text" || kind == "integer" {
		lowKey, highKey, min, max := "minimum", "maximum", -maxSafeInteger, maxSafeInteger
		if kind == "text" {
			lowKey, highKey, min, max = "minLength", "maxLength", 0, 4096
		}
		low, lowOK := declaredInteger(raw[lowKey])
		high, highOK := declaredInteger(raw[highKey])
		if !lowOK || !highOK || low > high || low < min || high > max {
			return scalarField{}, ErrDeclaration
		}
		result.min, result.max = low, high
	}
	if kind == "reference" {
		target, ok := raw["targetType"].(string)
		if !ok || !machineKey(target) {
			return scalarField{}, ErrDeclaration
		}
		result.target = target
	}
	return result, nil
}

func (f scalarField) value() map[string]any {
	value := map[string]any{"type": f.kind, "nullable": f.nullable}
	switch f.kind {
	case "text":
		value["minLength"], value["maxLength"] = f.min, f.max
	case "integer":
		value["minimum"], value["maximum"] = f.min, f.max
	case "reference":
		value["targetType"] = f.target
	}
	return value
}

func decodeStorageType(value any) (storageType, error) {
	raw, ok := value.(map[string]any)
	if !ok {
		return storageType{}, ErrDeclaration
	}
	key, ok := raw["key"].(string)
	if !ok || !machineKey(key) {
		return storageType{}, ErrDeclaration
	}
	result := storageType{key: key, fields: make(map[string]scalarField)}
	if reference, exists := raw["reference"]; exists {
		if _, ok := exactObject(raw, "key", "reference"); !ok {
			return storageType{}, ErrDeclaration
		}
		spec, ok := exactObject(reference, "sourceIntent", "targetType", "targetKind", "relationType")
		if !ok {
			return storageType{}, ErrDeclaration
		}
		values := make([]string, 4)
		for i, name := range []string{"sourceIntent", "targetType", "targetKind", "relationType"} {
			value, valid := spec[name].(string)
			if !valid || !machineKey(value) {
				return storageType{}, ErrDeclaration
			}
			values[i] = value
		}
		result.reference = &referenceType{values[0], values[1], values[2], values[3]}
		result.idKey = "relationId"
		for _, key := range referenceFields {
			result.fields[key] = scalarField{kind: "text", min: 1, max: 128}
		}
		result.unique = [][]string{{"relationTypeKey", "sourceId", "sourceKind", "targetId", "targetKind"}}
		return result, nil
	}
	keys := []string{"key", "idKey", "fields"}
	for _, optional := range []string{"uniqueKeys", "activeUniqueKeys"} {
		if _, exists := raw[optional]; exists {
			keys = append(keys, optional)
		}
	}
	if _, ok := exactObject(raw, keys...); !ok {
		return storageType{}, ErrDeclaration
	}
	id, idOK := raw["idKey"].(string)
	fields, fieldsOK := raw["fields"].(map[string]any)
	reserved := func(key string) bool {
		return slices.Contains([]string{recordSchemaField, "revision", "createdAt", "updatedAt", "deletedAt"}, key)
	}
	if !idOK || !fieldKeyPattern.MatchString(id) || reserved(id) || id == "relationId" ||
		!fieldsOK || len(fields) == 0 || len(fields) > 32 {
		return storageType{}, ErrDeclaration
	}
	result.idKey = id
	for key, value := range fields {
		if !fieldKeyPattern.MatchString(key) || key == id || reserved(key) {
			return storageType{}, ErrDeclaration
		}
		field, err := decodeField(value)
		if err != nil {
			return storageType{}, err
		}
		result.fields[key] = field
	}
	var err error
	result.unique, err = decodeUnique(raw, "uniqueKeys", result.fields)
	if err != nil {
		return storageType{}, err
	}
	result.activeUnique, err = decodeUnique(raw, "activeUniqueKeys", result.fields)
	if err != nil || len(result.unique)+len(result.activeUnique) > 8 {
		return storageType{}, ErrDeclaration
	}
	for _, active := range result.activeUnique {
		for _, unique := range result.unique {
			if slices.Equal(active, unique) {
				return storageType{}, ErrDeclaration
			}
		}
	}
	return result, nil
}

func decodeUnique(raw map[string]any, name string, fields map[string]scalarField) ([][]string, error) {
	value, exists := raw[name]
	if !exists {
		return nil, nil
	}
	keys, ok := value.([]any)
	if !ok || len(keys) > 8 {
		return nil, ErrDeclaration
	}
	var result [][]string
	seen := make(map[string]bool)
	for _, value := range keys {
		items, ok := value.([]any)
		if !ok || len(items) == 0 || len(items) > 8 {
			return nil, ErrDeclaration
		}
		key := make([]string, len(items))
		members := make(map[string]bool)
		for i, item := range items {
			field, ok := item.(string)
			if _, exists := fields[field]; !ok || !exists || members[field] {
				return nil, ErrDeclaration
			}
			key[i], members[field] = field, true
		}
		sort.Strings(key)
		identity := strings.Join(key, ",")
		if seen[identity] {
			return nil, ErrDeclaration
		}
		seen[identity] = true
		result = append(result, key)
	}
	sort.Slice(result, func(i, j int) bool { return strings.Join(result[i], ",") < strings.Join(result[j], ",") })
	return result, nil
}

func (t storageType) value() map[string]any {
	if ref := t.reference; ref != nil {
		return map[string]any{"key": t.key, "reference": map[string]any{
			"sourceIntent": ref.intent, "targetType": ref.target, "targetKind": ref.kind, "relationType": ref.relation,
		}}
	}
	fields := make(map[string]any, len(t.fields))
	for key, field := range t.fields {
		fields[key] = field.value()
	}
	value := map[string]any{"key": t.key, "idKey": t.idKey, "fields": fields}
	for name, keys := range map[string][][]string{"uniqueKeys": t.unique, "activeUniqueKeys": t.activeUnique} {
		if len(keys) > 0 {
			outer := make([]any, len(keys))
			for i, key := range keys {
				inner := make([]any, len(key))
				for j, field := range key {
					inner[j] = field
				}
				outer[i] = inner
			}
			value[name] = outer
		}
	}
	return value
}

func decodeStorageSchema(source []byte) ([]storageType, []byte, error) {
	var raw map[string]any
	if len(source) > 65536 || contract.Decode(source, &raw) != nil {
		return nil, nil, ErrDeclaration
	}
	if _, ok := exactObject(raw, "format", "types"); !ok {
		return nil, nil, ErrDeclaration
	}
	format, _ := declaredInteger(raw["format"])
	rawTypes, ok := raw["types"].([]any)
	if format != 1 || !ok || len(rawTypes) == 0 || len(rawTypes) > 16 {
		return nil, nil, ErrDeclaration
	}
	types, byKey := make([]storageType, 0, len(rawTypes)), make(map[string]storageType)
	for _, value := range rawTypes {
		item, err := decodeStorageType(value)
		if _, exists := byKey[item.key]; err != nil || exists {
			return nil, nil, ErrDeclaration
		}
		types, byKey[item.key] = append(types, item), item
	}
	done, visiting := make(map[string]bool), make(map[string]bool)
	var visit func(string) bool
	visit = func(key string) bool {
		if done[key] {
			return true
		}
		item, exists := byKey[key]
		// shortcut: multi-type cycles need a proven Codec apply plan; preserve the original rejection.
		if !exists || visiting[key] {
			return false
		}
		visiting[key] = true
		for _, field := range item.fields {
			if field.target == "" || field.target == key {
				continue
			}
			if !visit(field.target) {
				return false
			}
		}
		delete(visiting, key)
		done[key] = true
		return true
	}
	for _, item := range types {
		if item.reference != nil {
			target, exists := byKey[item.reference.target]
			if !exists || target.reference != nil {
				return nil, nil, ErrDeclaration
			}
		}
		if !visit(item.key) {
			return nil, nil, ErrDeclaration
		}
	}
	sort.Slice(types, func(i, j int) bool { return types[i].key < types[j].key })
	values := make([]any, len(types))
	for i, item := range types {
		values[i] = item.value()
	}
	canonical, err := contract.CanonicalJSON(map[string]any{"format": 1, "types": values})
	return types, canonical, err
}
