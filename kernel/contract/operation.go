package contract

import (
	"bytes"
	"encoding/json"
	"errors"
	"maps"
	"math"
	"math/big"
	"slices"
	"strconv"
	"unicode/utf16"
	"unicode/utf8"
)

var ErrOperationSchema = errors.New("invalid_operation_schema")

type OperationSchema struct {
	source               []byte
	kind                 string
	properties           map[string]*OperationSchema
	required             []string
	items                *OperationSchema
	enum                 []any
	minimum, maximum     *big.Rat
	minLength, maxLength *int
	oneOf                []*OperationSchema
}

func (s *OperationSchema) MarshalJSON() ([]byte, error) { return bytes.Clone(s.source), nil }

func DecodeOperationSchema(value any) (*OperationSchema, error) {
	source, err := CanonicalJSON(value)
	if err != nil || len(source) > 8192 {
		return nil, ErrOperationSchema
	}
	nodes := 0
	var parse func(any, int) (*OperationSchema, error)
	parse = func(value any, depth int) (*OperationSchema, error) {
		nodes++
		raw, ok := value.(map[string]any)
		if !ok || nodes > 256 || depth > 8 {
			return nil, ErrOperationSchema
		}
		schema := &OperationSchema{}
		kind, _ := raw["type"].(string)
		schema.kind = kind
		keys := []string{"type"}
		switch kind {
		case "":
			if _, exists := raw["type"]; exists || len(raw) > 1 {
				return nil, ErrOperationSchema
			}
			keys = []string{"enum", "oneOf"}
		case "object":
			keys = append(keys, "properties", "required", "additionalProperties", "oneOf")
			fields, fieldsOK := raw["properties"].(map[string]any)
			required, requiredOK := pluginStrings(raw["required"], 64)
			if !fieldsOK || !requiredOK || len(fields) > 64 || raw["additionalProperties"] != false {
				return nil, ErrOperationSchema
			}
			schema.required = required
			schema.properties = make(map[string]*OperationSchema, len(fields))
			for name, value := range fields {
				if name == "" || len(utf16.Encode([]rune(name))) > 128 {
					return nil, ErrOperationSchema
				}
				field, err := parse(value, depth+1)
				if err != nil {
					return nil, err
				}
				schema.properties[name] = field
			}
			for _, name := range required {
				if schema.properties[name] == nil {
					return nil, ErrOperationSchema
				}
			}
		case "array":
			keys = append(keys, "items")
			items, err := parse(raw["items"], depth+1)
			if err != nil {
				return nil, err
			}
			schema.items = items
		case "null", "boolean":
			keys = append(keys, "enum")
		case "number", "integer":
			keys = append(keys, "enum", "minimum", "maximum")
			for name, target := range map[string]**big.Rat{"minimum": &schema.minimum, "maximum": &schema.maximum} {
				if value, exists := raw[name]; exists {
					bound := schemaNumber(value)
					if bound == nil || kind == "integer" && !safeSchemaInteger(bound) {
						return nil, ErrOperationSchema
					}
					*target = bound
				}
			}
			if schema.minimum != nil && schema.maximum != nil && schema.minimum.Cmp(schema.maximum) > 0 {
				return nil, ErrOperationSchema
			}
		case "string":
			keys = append(keys, "enum", "minLength", "maxLength")
			for name, target := range map[string]**int{"minLength": &schema.minLength, "maxLength": &schema.maxLength} {
				if value, exists := raw[name]; exists {
					length, ok := pluginNumber(value)
					if !ok || length < 0 || length > 65536 || length != math.Trunc(length) {
						return nil, ErrOperationSchema
					}
					count := int(length)
					*target = &count
				}
			}
			if schema.minLength != nil && schema.maxLength != nil && *schema.minLength > *schema.maxLength {
				return nil, ErrOperationSchema
			}
		default:
			return nil, ErrOperationSchema
		}
		if !objectFields(raw, nil, keys) {
			return nil, ErrOperationSchema
		}
		if rawEnum, exists := raw["enum"]; exists {
			entries, ok := pluginList(rawEnum, 32)
			if !ok || len(entries) == 0 {
				return nil, ErrOperationSchema
			}
			for _, entry := range entries {
				if !schemaScalar(entry) || !schema.Accepts(entry) {
					return nil, ErrOperationSchema
				}
			}
			for index, entry := range entries {
				if slices.ContainsFunc(entries[:index], func(previous any) bool { return schemaScalarEqual(entry, previous) }) {
					return nil, ErrOperationSchema
				}
			}
			schema.enum = entries
		}
		if rawChoices, exists := raw["oneOf"]; exists {
			choices, ok := pluginList(rawChoices, 8)
			if !ok || len(choices) < 2 {
				return nil, ErrOperationSchema
			}
			for _, choice := range choices {
				if kind == "" {
					alternative, err := parse(choice, depth+1)
					if err != nil {
						return nil, err
					}
					schema.oneOf = append(schema.oneOf, alternative)
				} else {
					nodes++
					if nodes > 256 || depth+1 > 8 {
						return nil, ErrOperationSchema
					}
					alternative, err := schema.objectAlternative(choice, depth+2, parse)
					if err != nil {
						return nil, err
					}
					schema.oneOf = append(schema.oneOf, alternative)
				}
			}
		}
		schema.source, err = CanonicalJSON(raw)
		return schema, err
	}
	return parse(value, 0)
}

func (s *OperationSchema) objectAlternative(value any, depth int, parse func(any, int) (*OperationSchema, error)) (*OperationSchema, error) {
	branch, ok := value.(map[string]any)
	if !ok || len(branch) == 0 || !objectFields(branch, nil, []string{"required", "properties"}) {
		return nil, ErrOperationSchema
	}
	alternative := &OperationSchema{kind: "object", properties: maps.Clone(s.properties), required: slices.Clone(s.required)}
	if value, exists := branch["required"]; exists {
		names, ok := pluginStrings(value, len(s.properties))
		if !ok {
			return nil, ErrOperationSchema
		}
		for _, name := range names {
			if s.properties[name] == nil {
				return nil, ErrOperationSchema
			}
			if !slices.Contains(alternative.required, name) {
				alternative.required = append(alternative.required, name)
			}
		}
	}
	if value, exists := branch["properties"]; exists {
		fields, ok := value.(map[string]any)
		if !ok || len(fields) > len(s.properties) {
			return nil, ErrOperationSchema
		}
		for name, value := range fields {
			parent := s.properties[name]
			if parent == nil {
				return nil, ErrOperationSchema
			}
			field, err := parse(value, depth)
			if err != nil || !parent.includes(field) {
				return nil, ErrOperationSchema
			}
			alternative.properties[name] = field
		}
	}
	return alternative, nil
}

func schemaNumber(value any) *big.Rat {
	number, ok := value.(json.Number)
	if !ok {
		return nil
	}
	canonical, err := canonicalNumber(number)
	if err != nil {
		return nil
	}
	switch n := canonical.(type) {
	case int64:
		return new(big.Rat).SetInt64(n)
	case float64:
		decimal, _ := new(big.Rat).SetString(strconv.FormatFloat(n, 'g', -1, 64))
		return decimal
	}
	return nil
}

func safeSchemaInteger(number *big.Rat) bool {
	return number.IsInt() && number.Num().BitLen() <= 53
}

func schemaScalar(value any) bool {
	switch value.(type) {
	case nil, bool, string:
		return true
	case json.Number:
		return schemaNumber(value) != nil
	}
	return false
}

func schemaScalarEqual(left, right any) bool {
	if number, ok := left.(json.Number); ok {
		first, second := schemaNumber(number), schemaNumber(right)
		return first != nil && second != nil && first.Cmp(second) == 0
	}
	switch left.(type) {
	case nil, string, bool:
		return left == right
	}
	return false
}

func (s *OperationSchema) Accepts(value any) bool {
	_, constraint := s.InputViolation(value)
	return constraint == ""
}

func (s *OperationSchema) InputViolation(value any) (field, constraint string) {
	switch s.kind {
	case "null":
		if value != nil {
			return "", "type"
		}
	case "boolean":
		if _, ok := value.(bool); !ok {
			return "", "type"
		}
	case "string":
		text, ok := value.(string)
		if !ok {
			return "", "type"
		}
		if s.minLength != nil || s.maxLength != nil {
			length := utf8.RuneCountInString(text)
			if s.minLength != nil && length < *s.minLength {
				return "", "minLength"
			}
			if s.maxLength != nil && length > *s.maxLength {
				return "", "maxLength"
			}
		}
	case "number", "integer":
		number := schemaNumber(value)
		if number == nil || s.kind == "integer" && !safeSchemaInteger(number) {
			return "", "type"
		}
		if s.minimum != nil && number.Cmp(s.minimum) < 0 {
			return "", "minimum"
		}
		if s.maximum != nil && number.Cmp(s.maximum) > 0 {
			return "", "maximum"
		}
	case "array":
		values, ok := value.([]any)
		if !ok {
			return "", "type"
		}
		for index, item := range values {
			if name, failure := s.items.InputViolation(item); failure != "" {
				return joinSchemaField(strconv.Itoa(index), name), failure
			}
		}
	case "object":
		values, ok := value.(map[string]any)
		if !ok {
			return "", "type"
		}
		for _, name := range s.required {
			if _, present := values[name]; !present {
				return name, "required"
			}
		}
		for name, item := range values {
			property := s.properties[name]
			if property == nil {
				return name, "additionalProperties"
			}
			if field, failure := property.InputViolation(item); failure != "" {
				return joinSchemaField(name, field), failure
			}
		}
	}
	if s.enum != nil && !slices.ContainsFunc(s.enum, func(entry any) bool { return schemaScalarEqual(entry, value) }) {
		return "", "enum"
	}
	if s.oneOf != nil {
		matches := 0
		for _, option := range s.oneOf {
			if option.Accepts(value) {
				matches++
			}
		}
		if matches != 1 {
			return "", "oneOf"
		}
	}
	return "", ""
}

func joinSchemaField(parent, child string) string {
	if child == "" {
		return parent
	}
	return parent + "." + child
}

func (p *PluginDeclaration) PreservesPublishedContract(previous *PluginDeclaration) bool {
	return p.PreservesInstallationContract(previous) && p.PreservesPublicAPIs(previous)
}

func (p *PluginDeclaration) PreservesInstallationContract(previous *PluginDeclaration) bool {
	if p.Key != previous.Key || p.ExtensionKind() != previous.ExtensionKind() ||
		!preservesEnvironment(previous.Environments, nil, p.Environments, nil) {
		return false
	}
	for _, old := range previous.Views {
		if !slices.ContainsFunc(p.Views, func(view PluginView) bool {
			return view.Key == old.Key && view.Kind == old.Kind &&
				preservesEnvironment(previous.Environments, old.Environments, p.Environments, view.Environments)
		}) {
			return false
		}
	}
	for _, old := range previous.Configuration {
		if !slices.ContainsFunc(p.Configuration, func(field PluginConfigurationField) bool {
			return field.Key == old.Key && field.Kind == old.Kind
		}) {
			return false
		}
	}
	return true
}

// PreservesPublicAPIs checks the declared wire shape of already exported operations.
func (p *PluginDeclaration) PreservesPublicAPIs(previous *PluginDeclaration) bool {
	for _, old := range previous.ProvidedAPIs {
		index := slices.IndexFunc(p.ProvidedAPIs, func(api PluginAPI) bool { return api.APIContractKey == old.APIContractKey })
		if index < 0 {
			return false
		}
		next := p.ProvidedAPIs[index]
		for _, transport := range old.Transports {
			if !slices.Contains(next.Transports, transport) {
				return false
			}
		}
		for _, key := range old.Operations {
			before, _ := previous.Operation(key)
			after, found := p.Operation(key)
			if !found || !slices.Contains(next.Operations, key) || before.DomainOperationKey != after.DomainOperationKey ||
				!after.InputSchema.includes(before.InputSchema) || !before.OutputSchema.includes(after.OutputSchema) ||
				!p.preservesCollection(previous, after, before) ||
				!preservesEnvironment(previous.Environments, before.Environments, p.Environments, after.Environments) {
				return false
			}
		}
	}
	return true
}

func (s *OperationSchema) includes(other *OperationSchema) bool {
	if s == other || len(s.source) != 0 && bytes.Equal(s.source, other.source) {
		return true
	}
	if other.enum != nil {
		return !slices.ContainsFunc(other.enum, func(value any) bool { return !s.Accepts(value) })
	}
	if other.oneOf != nil {
		return !slices.ContainsFunc(other.oneOf, func(choice *OperationSchema) bool { return !s.includes(choice) })
	}
	if s.oneOf != nil {
		included := false
		for _, choice := range s.oneOf {
			if !included && choice.includes(other) {
				included = true
			} else if !choice.disjoint(other) {
				return false
			}
		}
		return included
	}
	if s.enum != nil {
		return other.kind == "null" && s.Accepts(nil) || other.kind == "boolean" && s.Accepts(true) && s.Accepts(false)
	}
	if s.kind == "" {
		return true
	}
	if s.kind != other.kind && !(s.kind == "number" && other.kind == "integer") {
		return false
	}
	switch s.kind {
	case "number", "integer":
		return (s.minimum == nil || other.minimum != nil && s.minimum.Cmp(other.minimum) <= 0) &&
			(s.maximum == nil || other.maximum != nil && s.maximum.Cmp(other.maximum) >= 0)
	case "string":
		return (s.minLength == nil || other.minLength != nil && *s.minLength <= *other.minLength) &&
			(s.maxLength == nil || other.maxLength != nil && *s.maxLength >= *other.maxLength)
	case "object":
		for _, name := range s.required {
			if !slices.Contains(other.required, name) {
				return false
			}
		}
		for name, property := range other.properties {
			if own := s.properties[name]; own == nil || !own.includes(property) {
				return false
			}
		}
	case "array":
		return s.items.includes(other.items)
	}
	return true
}

func (s *OperationSchema) disjoint(other *OperationSchema) bool {
	if s.enum != nil {
		return !slices.ContainsFunc(s.enum, other.Accepts)
	}
	if other.enum != nil {
		return !slices.ContainsFunc(other.enum, s.Accepts)
	}
	if s.oneOf != nil {
		return !slices.ContainsFunc(s.oneOf, func(choice *OperationSchema) bool { return !choice.disjoint(other) })
	}
	if other.oneOf != nil {
		return other.disjoint(s)
	}
	if s.kind == "" || other.kind == "" {
		return false
	}
	if s.kind != other.kind && !(s.kind == "integer" && other.kind == "number" || s.kind == "number" && other.kind == "integer") {
		return true
	}
	switch s.kind {
	case "integer", "number":
		return s.minimum != nil && other.maximum != nil && s.minimum.Cmp(other.maximum) > 0 ||
			other.minimum != nil && s.maximum != nil && other.minimum.Cmp(s.maximum) > 0
	case "string":
		return s.minLength != nil && other.maxLength != nil && *s.minLength > *other.maxLength ||
			other.minLength != nil && s.maxLength != nil && *other.minLength > *s.maxLength
	case "object":
		for _, pair := range [][2]*OperationSchema{{s, other}, {other, s}} {
			for _, name := range pair[0].required {
				if property := pair[1].properties[name]; property == nil || pair[0].properties[name].disjoint(property) {
					return true
				}
			}
		}
	}
	return false
}

func objectFields(value map[string]any, required, optional []string) bool {
	if len(value) < len(required) || len(value) > len(required)+len(optional) {
		return false
	}
	for _, key := range required {
		if _, ok := value[key]; !ok {
			return false
		}
	}
	for key := range value {
		if !slices.Contains(required, key) && !slices.Contains(optional, key) {
			return false
		}
	}
	return true
}
