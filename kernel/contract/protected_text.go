package contract

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"unicode/utf16"
	"unicode/utf8"
)

// ProtectedText is local recovery input; lone UTF-16 units never become canonical UTF-8.
type ProtectedText struct {
	encoded json.RawMessage
	units   []uint16
}

func DecodeProtectedText(raw json.RawMessage, maximum int) (*ProtectedText, error) {
	raw = bytes.TrimSpace(raw)
	if len(raw) < 2 || len(raw) > 8*1024*1024 || raw[0] != '"' || !utf8.Valid(raw) || !json.Valid(raw) {
		return nil, errors.New("invalid_argument")
	}
	units := []uint16{}
	for at := 1; at < len(raw)-1; {
		if raw[at] != '\\' {
			r, size := utf8.DecodeRune(raw[at:])
			at += size
			units = append(units, utf16.Encode([]rune{r})...)
		} else {
			at++
			escape := raw[at]
			at++
			switch escape {
			case '"', '\\', '/':
				units = append(units, uint16(escape))
			case 'b':
				units = append(units, '\b')
			case 'f':
				units = append(units, '\f')
			case 'n':
				units = append(units, '\n')
			case 'r':
				units = append(units, '\r')
			case 't':
				units = append(units, '\t')
			case 'u':
				n, err := strconv.ParseUint(string(raw[at:at+4]), 16, 16)
				if err != nil {
					return nil, err
				}
				at += 4
				units = append(units, uint16(n))
			default:
				return nil, errors.New("invalid_argument")
			}
		}
		if len(units) > maximum {
			return nil, errors.New("body_too_large")
		}
	}
	return protectedUnits(units), nil
}

func protectedUnits(units []uint16) *ProtectedText {
	output := []byte{'"'}
	for at := 0; at < len(units); at++ {
		u := units[at]
		switch u {
		case '"', '\\':
			output = append(output, '\\', byte(u))
		case '\b':
			output = append(output, '\\', 'b')
		case '\f':
			output = append(output, '\\', 'f')
		case '\n':
			output = append(output, '\\', 'n')
		case '\r':
			output = append(output, '\\', 'r')
		case '\t':
			output = append(output, '\\', 't')
		default:
			if u >= 0xd800 && u <= 0xdbff && at+1 < len(units) && units[at+1] >= 0xdc00 && units[at+1] <= 0xdfff {
				output = utf8.AppendRune(output, utf16.DecodeRune(rune(u), rune(units[at+1])))
				at++
			} else if u < 0x20 || u >= 0xd800 && u <= 0xdfff {
				output = append(output, fmt.Sprintf("\\u%04x", u)...)
			} else {
				output = utf8.AppendRune(output, rune(u))
			}
		}
	}
	return &ProtectedText{append(output, '"'), units}
}

// Splice uses browser UTF-16 offsets, including incomplete composition input.
func (text *ProtectedText) Splice(start, end int, insert *ProtectedText, maximum int) (*ProtectedText, error) {
	if insert == nil || start < 0 || end < start || end > len(text.units) {
		return nil, errors.New("invalid_argument")
	}
	size := len(text.units) - (end - start) + len(insert.units)
	if size > maximum {
		return nil, errors.New("body_too_large")
	}
	units := make([]uint16, 0, size)
	units = append(units, text.units[:start]...)
	units = append(units, insert.units...)
	units = append(units, text.units[end:]...)
	return protectedUnits(units), nil
}
func (text *ProtectedText) JSON() json.RawMessage { return bytes.Clone(text.encoded) }
func (text *ProtectedText) Units() int            { return len(text.units) }
func (text *ProtectedText) UTF8() (string, error) {
	for at := 0; at < len(text.units); at++ {
		u := text.units[at]
		if u >= 0xd800 && u <= 0xdbff && at+1 < len(text.units) && text.units[at+1] >= 0xdc00 && text.units[at+1] <= 0xdfff {
			at++
			continue
		}
		if u >= 0xd800 && u <= 0xdfff {
			return "", errors.New("invalid_argument")
		}
	}
	return string(utf16.Decode(text.units)), nil
}
