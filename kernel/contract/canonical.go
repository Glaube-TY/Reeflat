package contract

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"sort"
	"strconv"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

// CanonicalJSON preserves the original codec's UTF-16 key order and Dart number encoding.
func CanonicalJSON(value any) ([]byte, error) {
	var out bytes.Buffer
	err := appendCanonical(&out, value, 0)
	return out.Bytes(), err
}

type OrderedObject []struct {
	Key   string
	Value any
}

func CanonicalKeyLess(a, b string) bool {
	for i := 0; i < len(a) && i < len(b); i++ {
		if a[i] == b[i] {
			continue
		}
		if a[i] < utf8.RuneSelf || b[i] < utf8.RuneSelf {
			return a[i] < b[i]
		}
		return slicesLess(utf16.Encode([]rune(a)), utf16.Encode([]rune(b)))
	}
	return len(a) < len(b)
}

func appendCanonical(out *bytes.Buffer, value any, depth int) error {
	if depth > 128 {
		return errors.New("canonical JSON depth exceeded")
	}
	switch v := value.(type) {
	case nil:
		out.WriteString("null")
	case bool:
		out.WriteString(strconv.FormatBool(v))
	case string:
		return appendString(out, v)
	case int:
		out.WriteString(strconv.Itoa(v))
	case int64:
		out.WriteString(strconv.FormatInt(v, 10))
	case json.Number:
		number, err := canonicalNumber(v)
		if err != nil {
			return err
		}
		return appendCanonical(out, number, depth)
	case float64:
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return errors.New("non-finite canonical JSON number")
		}
		style := byte('f')
		if v != 0 && (math.Abs(v) < 1e-6 || math.Abs(v) >= 1e21) {
			style = 'e'
		}
		number := strconv.FormatFloat(v, style, -1, 64)
		if style == 'f' && !strings.Contains(number, ".") {
			number += ".0"
		}
		if i := strings.IndexByte(number, 'e'); i >= 0 {
			exponent, err := strconv.Atoi(number[i+1:])
			if err != nil {
				return err
			}
			sign := ""
			if exponent >= 0 {
				sign = "+"
			}
			number = number[:i+1] + sign + strconv.Itoa(exponent)
		}
		out.WriteString(number)
	case []any:
		out.WriteByte('[')
		for i, item := range v {
			if i != 0 {
				out.WriteByte(',')
			}
			if err := appendCanonical(out, item, depth+1); err != nil {
				return err
			}
		}
		out.WriteByte(']')
	case OrderedObject:
		out.WriteByte('{')
		for i, field := range v {
			if i > 0 {
				if !CanonicalKeyLess(v[i-1].Key, field.Key) {
					return errors.New("invalid canonical field order")
				}
				out.WriteByte(',')
			}
			if err := appendString(out, field.Key); err != nil {
				return err
			}
			out.WriteByte(':')
			if err := appendCanonical(out, field.Value, depth+1); err != nil {
				return err
			}
		}
		out.WriteByte('}')
	case map[string]any:
		keys := make([]string, 0, len(v))
		for key := range v {
			keys = append(keys, key)
		}
		sort.Slice(keys, func(i, j int) bool { return CanonicalKeyLess(keys[i], keys[j]) })
		out.WriteByte('{')
		for i, key := range keys {
			if i != 0 {
				out.WriteByte(',')
			}
			if err := appendString(out, key); err != nil {
				return err
			}
			out.WriteByte(':')
			if err := appendCanonical(out, v[key], depth+1); err != nil {
				return err
			}
		}
		out.WriteByte('}')
	default:
		return fmt.Errorf("unsupported canonical JSON value %T", value)
	}
	return nil
}

func canonicalNumber(value json.Number) (any, error) {
	if len(value) == 0 || !json.Valid([]byte(value)) {
		return nil, errors.New("invalid JSON number")
	}
	if !strings.ContainsAny(string(value), ".eE") {
		if integer, err := value.Int64(); err == nil {
			return integer, nil
		}
		// Dart JSON decoding uses a finite double when an integer literal exceeds int64.
	}
	number, err := value.Float64()
	if err != nil || math.IsNaN(number) || math.IsInf(number, 0) {
		return nil, errors.New("non-finite JSON number")
	}
	return number, nil
}

func slicesLess(a, b []uint16) bool {
	for i := 0; i < len(a) && i < len(b); i++ {
		if a[i] != b[i] {
			return a[i] < b[i]
		}
	}
	return len(a) < len(b)
}

func appendString(out *bytes.Buffer, text string) error {
	if !utf8.ValidString(text) {
		return errors.New("invalid canonical JSON UTF-8")
	}
	out.WriteByte('"')
	start := 0
	for i := 0; i < len(text); i++ {
		r := text[i]
		if r >= 0x20 && r != '"' && r != '\\' {
			continue
		}
		out.WriteString(text[start:i])
		switch r {
		case '"', '\\':
			out.WriteByte('\\')
			out.WriteByte(r)
		case '\b':
			out.WriteString("\\b")
		case '\f':
			out.WriteString("\\f")
		case '\n':
			out.WriteString("\\n")
		case '\r':
			out.WriteString("\\r")
		case '\t':
			out.WriteString("\\t")
		default:
			fmt.Fprintf(out, "\\u%04x", r)
		}
		start = i + 1
	}
	out.WriteString(text[start:])
	out.WriteByte('"')
	return nil
}
