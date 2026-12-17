package foundation

import (
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/json"
	"maps"
	"slices"
)

type Snapshot struct {
	Dataset, Collection, Record, Catalog string
	Revision                             int64
	Fields                               map[string]Definition
	Cells                                map[string]Cell
	Applied                              map[string][32]byte
}

type Patch struct {
	Request, Author, Dataset, Collection, Record, Catalog string
	Channel                                               Channel
	Strict                                                bool
	Revision                                              int64
	ReadHeads                                             map[string]string
	Writes                                                map[string]Value
	Parents                                               []string
}

type Authority struct {
	Author            string
	Key               ed25519.PublicKey
	Declared, Granted Grants
}

func (p Patch) SigningBytes() ([]byte, error) {
	body, err := json.Marshal(p)
	if err != nil {
		return nil, err
	}
	return append([]byte("reeflat/field-patch/1\n"), body...), nil
}

func (a Authority) Verify(p Patch, signature []byte, basis Snapshot) error {
	message, err := p.SigningBytes()
	if err != nil || p.Author != a.Author || len(a.Key) != ed25519.PublicKeySize || !ed25519.Verify(a.Key, message, signature) {
		return ErrSignature
	}
	return p.Validate(basis, a.Declared, a.Granted)
}

func (p Patch) Validate(basis Snapshot, declared, granted Grants) error {
	for _, id := range []string{p.Author, p.Request, p.Dataset, p.Collection, p.Record, p.Catalog} {
		if !validID(id) {
			return ErrInvalid
		}
	}
	if p.Dataset != basis.Dataset || p.Collection != basis.Collection || p.Record != basis.Record {
		return ErrDenied
	}
	if p.Catalog != basis.Catalog {
		return ErrParent
	}
	if basis.Revision < 1 || basis.Revision > maxSafeInteger {
		return ErrInvalid
	}
	if p.Strict {
		if p.Revision <= 0 {
			return ErrBasis
		}
		if p.Revision != basis.Revision {
			return ErrConflict
		}
	} else if p.Revision != 0 {
		return ErrInvalid
	}
	if len(p.Writes) == 0 {
		return ErrInvalid
	}
	required := map[string]bool{p.Catalog: true}
	for id, head := range p.ReadHeads {
		purpose := Read
		if _, writing := p.Writes[id]; writing {
			purpose = Write
		}
		if !(Scope{p.Author, p.Dataset, id, purpose, p.Channel}).Allowed(declared, granted) {
			return ErrDenied
		}
		field, known := basis.Fields[id]
		if !known || field.ID != id || field.Retired || field.Validate() != nil {
			return ErrDenied
		}
		if head == p.Request || head != basis.Cells[id].Head || basis.Cells[id].Validate() != nil {
			return ErrParent
		}
		if head != "" {
			required[head] = true
		}
	}
	for id, value := range p.Writes {
		if _, ok := p.ReadHeads[id]; !ok {
			return ErrBasis
		}
		field := basis.Fields[id]
		if value.Kind == Missing || value.validate(0) != nil {
			return ErrInvalid
		}
		if value.Kind == Null || value.Kind == Clear {
			if field.Required {
				return ErrRequired
			}
		} else if value.Kind != field.Kind || value.Measure != field.Measure {
			return ErrInvalid
		}
	}
	if !slices.Equal(p.Parents, slices.Sorted(maps.Keys(required))) {
		return ErrDependencies
	}
	return nil
}

func (p Patch) Apply(current Snapshot, declared, granted Grants) (Snapshot, error) {
	if err := p.Validate(current, declared, granted); err != nil {
		return current, err
	}
	return p.applyChecked(current)
}

func (a Authority) Replay(p Patch, signature []byte, basis, current Snapshot) (Snapshot, error) {
	if err := a.Verify(p, signature, basis); err != nil {
		return current, err
	}
	if current.Dataset != basis.Dataset || current.Collection != basis.Collection || current.Record != basis.Record {
		return current, ErrDenied
	}
	message, err := p.SigningBytes()
	if err != nil {
		return current, ErrInvalid
	}
	digest := sha256.Sum256(message)
	if previous, seen := current.Applied[p.Request]; seen {
		if previous != digest {
			return current, ErrReuse
		}
		return current, nil
	}
	if p.Strict && p.Revision != current.Revision {
		return current, ErrConflict
	}
	p.Writes = maps.Clone(p.Writes)
	for id, head := range p.ReadHeads {
		if current.Cells[id].Head != head {
			return current, ErrConflict
		}
		field, known := current.Fields[id]
		if !known || field.ID != id || field.Validate() != nil {
			return current, ErrParent
		}
		prior := basis.Fields[id]
		if prior.Kind == field.Kind && prior.Measure == field.Measure {
			continue
		}
		if !prior.CanWiden(field) {
			return current, ErrSuccessor
		}
		value, writes := p.Writes[id]
		if !writes {
			continue
		}
		var elementID string
		if field.Kind == Sequence {
			items := current.Cells[id].Value.Items
			if len(items) != 1 {
				return current, ErrConflict
			}
			elementID = items[0].ID
		}
		converted, err := prior.Widen(field, Cell{Head: p.Request, Value: value}, elementID)
		if err != nil {
			return current, err
		}
		p.Writes[id] = converted.Value
	}
	next, err := p.applyChecked(current)
	if err != nil {
		return current, err
	}
	next.Applied = maps.Clone(current.Applied)
	if next.Applied == nil {
		next.Applied = map[string][32]byte{}
	}
	next.Applied[p.Request] = digest
	return next, nil
}

func (p Patch) applyChecked(current Snapshot) (Snapshot, error) {
	if current.Revision < 1 || current.Revision >= maxSafeInteger {
		return current, ErrInvalid
	}
	next := current
	next.Cells = maps.Clone(current.Cells)
	if next.Cells == nil {
		next.Cells = map[string]Cell{}
	}
	for id, value := range p.Writes {
		next.Cells[id] = Cell{p.Request, value.clone()}
	}
	next.Revision++
	return next, nil
}

func (s Snapshot) ReadField(scope Scope, declared, granted Grants) (Value, error) {
	if scope.Dataset != s.Dataset || scope.Purpose != Read || !scope.Allowed(declared, granted) {
		return Value{}, ErrDenied
	}
	field, ok := s.Fields[scope.Field]
	if !ok || field.ID != scope.Field || field.Retired {
		return Value{}, ErrDenied
	}
	value, err := field.Resolve(s.Cells[scope.Field], false)
	return value.clone(), err
}
