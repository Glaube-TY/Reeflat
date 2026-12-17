package contract

import (
	"bytes"
	"encoding/json"
	"encoding/json/jsontext"
	"errors"
	"io"
	"strconv"
	"unicode/utf8"
)

// Decode rejects duplicate keys before binding an untrusted request to a typed handler.
// DecodePackageControl bounds the Base64 envelope around an already bounded package.
func DecodePackageControl(source []byte, target any) error {
	return decodeBoundedObject(source, target, 6*1024*1024)
}

func Decode(source []byte, target any) error {
	return decodeBoundedObject(source, target, 2*1024*1024)
}

// DecodeControlMetadata shares strict decoding with a bounded aggregate of local control records.
func DecodeControlMetadata(source []byte, target any) error {
	return decodeBoundedNodes(source, target, 1024*1024, 524288)
}
func decodeBoundedObject(source []byte, target any, maximum int) error {
	return decodeBoundedNodes(source, target, maximum, 65536)
}
func decodeBoundedNodes(source []byte, target any, maximum, maximumNodes int) error {
	if len(source) > maximum || !utf8.Valid(source) || !validJSONUnicode(source) {
		return errors.New("invalid_argument")
	}
	trimmed := bytes.TrimSpace(source)
	if len(trimmed) == 0 || trimmed[0] != '{' {
		return errors.New("invalid_argument")
	}
	check := jsontext.NewDecoder(bytes.NewReader(source))
	nodes := 0
	for {
		depth := check.StackDepth()
		token, err := check.ReadToken()
		if errors.Is(err, jsontext.ErrDuplicateName) {
			return errors.New("duplicate_json_key")
		}
		if err != nil {
			return err
		}
		kind := token.Kind()
		if kind == '"' {
			if container, index := check.StackIndex(depth); container == '{' && index%2 == 1 {
				continue
			}
		}
		if kind != '}' && kind != ']' {
			nodes++
			if depth > 64 || nodes > maximumNodes {
				return errors.New("invalid_argument")
			}
			if kind == '0' {
				if _, err := canonicalNumber(json.Number(token.String())); err != nil {
					return err
				}
			}
		}
		if check.StackDepth() == 0 {
			break
		}
	}
	if _, err := check.ReadToken(); err != io.EOF {
		return errors.New("trailing_json_data")
	}
	decoder := json.NewDecoder(bytes.NewReader(source))
	decoder.UseNumber()
	decoder.DisallowUnknownFields()
	return decoder.Decode(target)
}

// encoding/json replaces unpaired UTF-16 escapes; reject them before they can alter retained input.
func validJSONUnicode(source []byte) bool {
	for i := 0; i < len(source); i++ {
		if source[i] != '\\' {
			continue
		}
		if i+1 >= len(source) {
			return false
		}
		if source[i+1] != 'u' {
			i++
			continue
		}
		if i+6 > len(source) {
			return false
		}
		unit, err := strconv.ParseUint(string(source[i+2:i+6]), 16, 16)
		if err != nil {
			return false
		}
		if unit >= 0xD800 && unit <= 0xDBFF {
			if i+12 > len(source) || source[i+6] != '\\' || source[i+7] != 'u' {
				return false
			}
			low, err := strconv.ParseUint(string(source[i+8:i+12]), 16, 16)
			if err != nil || low < 0xDC00 || low > 0xDFFF {
				return false
			}
			i += 11
		} else if unit >= 0xDC00 && unit <= 0xDFFF {
			return false
		} else {
			i += 5
		}
	}
	return true
}
