package foundation

import (
	"maps"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

type Kind string

const (
	Missing   Kind = ""
	Null      Kind = "null"
	Clear     Kind = "clear"
	Text      Kind = "text"
	Boolean   Kind = "boolean"
	Integer   Kind = "integer"
	Decimal   Kind = "decimal"
	Instant   Kind = "instant"
	Reference Kind = "reference"
	Sequence  Kind = "sequence"
	Set       Kind = "set"
	Struct    Kind = "struct"
)
const maxSafeInteger = 1<<53 - 1

var (
	coefficient  = regexp.MustCompile("^(0|-?[1-9][0-9]*)$")
	currencyCode = regexp.MustCompile("^[A-Z]{3}$")
)

type Measure struct {
	Unit, Currency string
	Additive       bool
	Scale          uint16
}
type BusinessTime struct {
	UTC       string
	Precision int
	Zone, Day string
}

func (stamp BusinessTime) valid() bool {
	if stamp.Precision < 0 || stamp.Precision > 9 {
		return false
	}
	layout := "2006-01-02T15:04:05"
	if stamp.Precision > 0 {
		layout += "." + strings.Repeat("0", stamp.Precision)
	}
	instant, err := time.Parse(layout+"Z", stamp.UTC)
	if err != nil || instant.Format(layout+"Z") != stamp.UTC || stamp.Zone == "Local" {
		return false
	}
	if stamp.Zone != "" {
		location, err := time.LoadLocation(stamp.Zone)
		if err != nil {
			return false
		}
		instant = instant.In(location)
	}
	return stamp.Day == "" || instant.Format(time.DateOnly) == stamp.Day
}

type Item struct {
	ID    string
	Value Value
}
type Value struct {
	Kind    Kind
	Scalar  string
	Measure Measure
	Time    BusinessTime
	Items   []Item
	Members map[string]Value
}
type Cell struct {
	Head  string
	Value Value
}

func (v Value) clone() Value {
	v.Items = slices.Clone(v.Items)
	for i, item := range v.Items {
		v.Items[i].Value = item.Value.clone()
	}
	v.Members = maps.Clone(v.Members)
	for id, member := range v.Members {
		v.Members[id] = member.clone()
	}
	return v
}

func (c Cell) Validate() error {
	if c.Value.Kind == Missing {
		if c.Head != "" {
			return ErrInvalid
		}
	} else if !validID(c.Head) {
		return ErrInvalid
	}
	return c.Value.validate(0)
}

func (v Value) validate(depth int) error {
	if depth > 8 || !utf8.ValidString(v.Scalar) || !utf8.ValidString(v.Measure.Unit) {
		return ErrInvalid
	}
	switch v.Kind {
	case Missing, Clear:
		if depth != 0 {
			return ErrInvalid
		}
	case Null:
	case Text:
		v.Scalar = ""
	case Boolean:
		if v.Scalar != "true" && v.Scalar != "false" {
			return ErrInvalid
		}
		v.Scalar = ""
	case Reference:
		if !validID(v.Scalar) {
			return ErrInvalid
		}
		v.Scalar = ""
	case Integer, Decimal:
		if !coefficient.MatchString(v.Scalar) || v.Measure.Currency != "" && !currencyCode.MatchString(v.Measure.Currency) {
			return ErrInvalid
		}
		if v.Kind == Integer {
			n, err := strconv.ParseInt(v.Scalar, 10, 64)
			if err != nil || n < -maxSafeInteger || n > maxSafeInteger || v.Measure.Scale != 0 {
				return ErrInvalid
			}
		}
		v.Scalar = ""
		v.Measure = Measure{}
	case Instant:
		if !v.Time.valid() {
			return ErrInvalid
		}
		v.Time = BusinessTime{}
	case Sequence, Set:
		if v.Items == nil {
			return ErrInvalid
		}
		seen := map[string]bool{}
		for i, item := range v.Items {
			if !validID(item.ID) || seen[item.ID] || item.Value.validate(depth+1) != nil {
				return ErrInvalid
			}
			if v.Kind == Set && i > 0 && v.Items[i-1].ID >= item.ID {
				return ErrInvalid
			}
			seen[item.ID] = true
		}
		v.Items = nil
	case Struct:
		if v.Members == nil {
			return ErrInvalid
		}
		for id, member := range v.Members {
			if !validID(id) || member.validate(depth+1) != nil {
				return ErrInvalid
			}
		}
		v.Members = nil
	default:
		return ErrInvalid
	}
	if v.Scalar != "" || v.Measure != (Measure{}) || v.Time != (BusinessTime{}) || v.Items != nil || v.Members != nil {
		return ErrInvalid
	}
	return nil
}

type Definition struct {
	ID                string
	Kind              Kind
	Measure           Measure
	Required, Retired bool
	Default           *Value
}

func (d Definition) Validate() error {
	if !validID(d.ID) {
		return ErrInvalid
	}
	switch d.Kind {
	case Integer, Decimal:
		if (Value{Kind: d.Kind, Scalar: "0", Measure: d.Measure}).validate(0) != nil {
			return ErrInvalid
		}
	case Text, Boolean, Reference, Instant, Sequence, Set, Struct:
		if d.Measure != (Measure{}) {
			return ErrInvalid
		}
	default:
		return ErrInvalid
	}
	if d.Default != nil && (d.Default.Kind != d.Kind || d.Default.Measure != d.Measure || d.Default.validate(0) != nil) {
		return ErrInvalid
	}
	return nil
}

func (d Definition) Resolve(cell Cell, creating bool) (Value, error) {
	if d.Validate() != nil || cell.Validate() != nil {
		return Value{}, ErrInvalid
	}
	value := cell.Value
	if value.Kind == Missing || value.Kind == Clear {
		if d.Default != nil {
			return *d.Default, nil
		}
		if creating && d.Required {
			return Value{}, ErrRequired
		}
		return Value{}, nil
	}
	if value.Kind == Null {
		if creating && d.Required {
			return Value{}, ErrRequired
		}
		return value, nil
	}
	if value.Kind != d.Kind || value.Measure != d.Measure {
		return Value{}, ErrInvalid
	}
	return value, nil
}

func (d Definition) CanWiden(next Definition) bool {
	if d.Validate() != nil || next.Validate() != nil || d.ID != next.ID || !d.Required && next.Required {
		return false
	}
	if next.Kind == Sequence && (d.Kind == Integer || d.Kind == Decimal || d.Kind == Text || d.Kind == Boolean || d.Kind == Reference || d.Kind == Instant) {
		return true
	}
	before, after := d.Measure, next.Measure
	if before.Scale > after.Scale {
		return false
	}
	before.Scale = after.Scale
	return before == after && (d.Kind == next.Kind || d.Kind == Integer && next.Kind == Decimal)
}

func (d Definition) Evolve(next Definition, confirmed bool) error {
	if d.Validate() != nil || next.Validate() != nil {
		return ErrInvalid
	}
	if d.ID == next.ID {
		if !d.CanWiden(next) {
			return ErrSuccessor
		}
		return nil
	}
	if !confirmed {
		return ErrConfirmation
	}
	return nil
}

func (d Definition) Widen(next Definition, cell Cell, elementID string) (Cell, error) {
	if !d.CanWiden(next) {
		return cell, ErrSuccessor
	}
	if _, err := d.Resolve(cell, false); err != nil {
		return cell, err
	}
	previous := cell.Value
	if previous.Kind == Missing || previous.Kind == Clear || previous.Kind == Null {
		return cell, nil
	}
	if next.Kind == Sequence && d.Kind != Sequence {
		if !validID(elementID) {
			return cell, ErrInvalid
		}
		cell.Value = Value{Kind: Sequence, Items: []Item{{elementID, previous}}}
	} else if next.Kind == Decimal {
		extra := next.Measure.Scale - d.Measure.Scale
		if previous.Scalar != "0" {
			cell.Value.Scalar += strings.Repeat("0", int(extra))
		}
		cell.Value.Kind = Decimal
		cell.Value.Measure = next.Measure
	}
	return cell, nil
}
