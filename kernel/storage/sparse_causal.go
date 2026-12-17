package storage

import (
	"crypto/ed25519"
	"encoding/json"
	"fmt"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"maps"
	"slices"
	"strings"
)

type SparseMember struct {
	Hub               bool
	Key               ed25519.PublicKey
	Dataset, Source   string
	Schema, Lifecycle bool
	Declared, Granted f.Grants
}
type sparseEvent struct {
	v.SparseEnvelope
	id            string
	past          map[string]bool
	reads, writes map[string]bool
	blocked       string
}
type sparseGraph []*sparseEvent

func (e *sparseEvent) head(i int) string {
	return sparseDerivedID(fmt.Sprintf("%s/%d", e.id, i))
}

func sparseDerivedID(identity string) string {
	h := digest([]byte(identity))
	return h[:8] + "-" + h[8:12] + "-7" + h[13:16] + "-8" + h[17:20] + "-" + h[20:32]
}
func (g sparseGraph) tips() []string {
	tips := map[string]bool{}
	for _, e := range g {
		tips[e.id] = true
		for _, p := range e.Transaction.Parents {
			delete(tips, p)
		}
	}
	return slices.Sorted(maps.Keys(tips))
}
func (g sparseGraph) basis(parents []string) (sparseGraph, map[string]bool, error) {
	seen := map[string]bool{}
	for _, id := range parents {
		seen[id] = true
	}
	var prior sparseGraph
	for i := len(g) - 1; i >= 0; i-- {
		e := g[i]
		if seen[e.id] {
			prior = append(prior, e)
			for _, p := range e.Transaction.Parents {
				seen[p] = true
			}
		}
	}
	if len(prior) != len(seen) {
		return nil, nil, f.ErrParent
	}
	slices.Reverse(prior)
	if !slices.Equal(prior.tips(), parents) {
		return nil, nil, f.ErrDependencies
	}
	return prior, seen, nil
}
func (m SparseMember) check(t v.SparseTransaction) error {
	if t.Dataset != m.Dataset {
		return f.ErrDenied
	}
	for _, op := range t.Operations {
		if op.Manifest == nil && (op.Predecessor != "" || op.Name != "" || op.MIME != "") {
			return f.ErrInvalid
		}
		if op.Action == "describe" || op.Action == "reinstate" {
			if !m.Schema || op.Descriptor == nil || op.Descriptor.Source != m.Source || op.Entity != "" || op.Collection != "" || len(op.Writes)+len(op.Reads) != 0 || op.Strict || op.Manifest != nil {
				return f.ErrDenied
			}
			continue
		}
		if op.Descriptor != nil || !contract.IsID(op.Entity) || strings.ToLower(op.Entity) != op.Entity {
			return f.ErrInvalid
		}
		switch op.Action {
		case "create", "patch", "resolve":
			if op.Action == "create" && !m.Lifecycle {
				return f.ErrDenied
			}
			if len(op.Writes) == 0 {
				return f.ErrInvalid
			}
		case "delete", "restore", "check":
			if len(op.Writes) != 0 || op.Action == "check" && len(op.Reads) == 0 || op.Action != "check" && !m.Lifecycle {
				return f.ErrDenied
			}
		default:
			return f.ErrInvalid
		}
		for _, purpose := range []f.Purpose{f.Read, f.Write} {
			fields := op.Reads
			if purpose == f.Write {
				fields = slices.Collect(maps.Keys(op.Writes))
			}
			for _, id := range fields {
				if !(f.Scope{Subject: t.Author, Dataset: t.Dataset, Field: id, Purpose: purpose, Channel: f.Local}).Allowed(m.Declared, m.Granted) {
					return f.ErrDenied
				}
			}
		}
		if op.Manifest != nil {
			if err := op.Manifest.Validate(); err != nil {
				return err
			}
			if len(op.Writes) != 1 {
				return f.ErrInvalid
			}
			for _, value := range op.Writes {
				if value.Kind != f.Reference || value.Scalar != op.Manifest.VersionID || !validFileLeaf(op.Name) || strings.ContainsAny(op.Name, "/\\") || len(op.MIME) > 255 || !strings.Contains(op.MIME, "/") || strings.ContainsAny(op.MIME, "\r\n") {
					return f.ErrInvalid
				}
			}
		}
	}
	return nil
}

type sparseBasis struct {
	catalog  sparseCatalog
	registry f.Registry
	life     map[string]bool
	heads    map[string][]string
}

func (b sparseBasis) note(key string, e *sparseEvent, i int) {
	b.heads[key] = slices.DeleteFunc(b.heads[key], func(prior string) bool { return e.past[prior[:64]] })
	b.heads[key] = append(b.heads[key], fmt.Sprintf("%s/%d", e.id, i))
}
func (g sparseGraph) snapshot() sparseBasis {
	b := sparseBasis{sparseCatalog{}, f.Registry{}, map[string]bool{}, map[string][]string{}}
	for _, e := range g {
		if e.blocked != "" {
			for i, op := range e.Transaction.Operations {
				if op.Action == "delete" {
					b.life[op.Entity] = false
					b.note(op.Entity, e, i)
				}
			}
			continue
		}
		for i, op := range e.Transaction.Operations {
			id := op.Entity
			if d := op.Descriptor; d != nil {
				b.catalog[d.ID] = *d
				b.registry[d.ID] = d.Identity
				b.note("catalog/"+d.ID, e, i)
				continue
			}
			if op.Action == "create" {
				b.registry[id] = f.Identity{ID: id, Parent: op.Collection, Kind: f.Record, Source: b.catalog[op.Collection].Source, CreatedBy: e.Transaction.Request}
			}
			if op.Action != "patch" && op.Action != "check" && op.Action != "resolve" {
				b.life[id] = op.Action != "delete"
				b.note(id, e, i)
			}
			if op.Action != "check" {
				b.note("row/"+id, e, i)
			}
			for field, value := range op.Writes {
				b.note(id+"/"+field, e, i)
				for _, item := range value.Items {
					b.note(id+"/"+field+"/"+item.ID, e, i)
				}
			}
		}
	}
	return b
}
func (e *sparseEvent) derive(prior sparseGraph, member SparseMember) ([][]string, error) {
	t := e.Transaction
	if err := member.check(t); err != nil {
		return nil, err
	}
	b := prior.snapshot()
	e.reads = map[string]bool{}
	e.writes = map[string]bool{}
	touched := map[string]bool{}
	result := make([][]string, len(t.Operations))
	for i, op := range t.Operations {
		deps := map[string]bool{}
		need := func(key string) {
			if len(b.heads[key]) == 0 {
				deps[key+"="] = true
			}
			for _, head := range b.heads[key] {
				deps[key+"="+head] = true
			}
		}
		id := op.Entity
		if d := op.Descriptor; d != nil {
			if touched[d.ID] {
				return nil, f.ErrReuse
			}
			touched[d.ID] = true
			if err := b.registry.Register(d.Identity); err != nil {
				return nil, err
			}
			root := d.Identity
			for root.Parent != "" {
				root = b.registry[root.Parent]
			}
			if root.ID != t.Dataset {
				return nil, f.ErrDenied
			}
			if op.Action == "reinstate" {
				previous := b.catalog[d.ID]
				if !previous.Retired || d.Retired || previous.Successor != "" {
					return nil, f.ErrInvalid
				}
				previous.Retired = false
				b.catalog[d.ID] = previous
			}
			if err := b.catalog.validate(*d, true); err != nil {
				return nil, err
			}
			need("catalog/" + d.ID)
			if d.Parent != "" {
				need("catalog/" + d.Parent)
			}
			for _, other := range []string{d.Target, d.Successor} {
				if other != "" {
					need("catalog/" + other)
				}
			}
			b.catalog[d.ID] = *d
			e.writes["catalog/"+d.ID] = true
		} else {
			c := b.catalog[op.Collection]
			if c.Kind != f.Collection || c.Parent != t.Dataset || c.Retired || b.catalog[t.Dataset].Retired {
				return nil, f.ErrDenied
			}
			need("catalog/" + t.Dataset)
			need("catalog/" + op.Collection)
			need(id)
			if touched[id] {
				return nil, f.ErrReuse
			}
			touched[id] = true
			if op.Action == "create" {
				if _, exists := b.registry[id]; exists {
					return nil, f.ErrReuse
				}
				b.registry[id] = f.Identity{ID: id, Kind: f.Record, Parent: c.ID, Source: c.Source, CreatedBy: t.Request}
				b.life[id] = true
				for key, d := range b.catalog {
					if d.Parent == c.ID && d.Kind == f.Field && !d.Retired && d.Definition.Required && d.Definition.Default == nil {
						if _, ok := op.Writes[key]; !ok {
							return nil, f.ErrRequired
						}
					}
				}
			} else if b.registry[id].Parent != op.Collection || b.life[id] == (op.Action == "restore") {
				return nil, f.ErrParent
			}
			if op.Action == "delete" || op.Action == "restore" || op.Action == "create" {
				e.writes[id] = true
			} else {
				e.reads[id] = true
			}
			if op.Action != "check" {
				e.writes["row/"+id] = true
			}
			if op.Strict || op.Action == "delete" || op.Action == "restore" {
				need("row/" + id)
				e.reads["row/"+id] = true
			}
			for _, key := range op.Reads {
				if b.catalog[key].Parent != op.Collection || b.catalog[key].Kind != f.Field || b.catalog[key].Retired {
					return nil, f.ErrDenied
				}
				need(id + "/" + key)
				need("catalog/" + key)
				e.reads[id+"/"+key] = true
			}
			for field, value := range op.Writes {
				d := b.catalog[field]
				if e.id != "" && value.Kind == f.Set {
					for _, item := range value.Items {
						original := b.heads[id+"/"+field+"/"+item.ID]
						if len(original) == 0 {
							continue
						}
						for _, ancestor := range prior {
							for _, priorOp := range ancestor.Transaction.Operations {
								if priorOp.Entity != id {
									continue
								}
								for _, before := range priorOp.Writes[field].Items {
									if before.ID == item.ID {
										first, _ := sparseBody(before)
										next, _ := sparseBody(item)
										if first != next {
											return nil, f.ErrReuse
										}
									}
								}
							}
						}
					}
				}
				if d.Kind != f.Field || d.Parent != op.Collection || d.Retired || d.Source != c.Source && member.Source != d.Source {
					return nil, f.ErrDenied
				}
				key := id + "/" + field
				if m := op.Manifest; m != nil {
					if d.Target != "" {
						return nil, f.ErrInvalid
					}
					found := false
					for _, ancestor := range prior {
						for j, other := range ancestor.Transaction.Operations {
							old := other.Manifest
							if old == nil || old.AttachmentID != m.AttachmentID {
								continue
							}
							if other.Entity != id || other.Writes[field].Kind != f.Reference || op.Predecessor == "" {
								return nil, f.ErrReuse
							}
							if old.VersionID == op.Predecessor && slices.Contains(b.heads[key], fmt.Sprintf("%s/%d", ancestor.id, j)) {
								found = true
							}
						}
					}
					if op.Predecessor != "" && !found {
						return nil, f.ErrParent
					}
				}
				need("catalog/" + field)
				need(key)
				if len(b.heads[key]) > 1 && op.Action != "resolve" && d.Definition.Kind != f.Set {
					variants := map[string]bool{}
					for _, p := range prior {
						for j, other := range p.Transaction.Operations {
							if slices.Contains(b.heads[key], fmt.Sprintf("%s/%d", p.id, j)) {
								body, _ := sparseBody(other.Writes[field])
								variants[body] = true
							}
						}
					}
					if len(variants) > 1 {
						return nil, f.ErrConflict
					}
				}
				e.writes[key] = true
				if value.Kind == f.Missing || d.Definition.Required && (value.Kind == f.Clear || value.Kind == f.Null) {
					return nil, f.ErrInvalid
				}
				if _, err := d.Definition.Resolve(f.Cell{Head: t.Request, Value: value}, false); err != nil {
					return nil, err
				}
				if d.Unique && value.Kind != f.Null && value.Kind != f.Clear {
					term, err := sparseTerm(value)
					if err != nil {
						return nil, err
					}
					claim := "unique/" + field + "/" + term
					if e.writes[claim] {
						return nil, f.ErrConflict
					}
					e.writes[claim] = true
					e.reads[key] = true
				}
				for k := range b.heads {
					if strings.HasPrefix(k, key+"/") {
						need(k)
					}
				}
				for _, item := range value.Items {
					need(key + "/" + item.ID)
				}
				if d.Target != "" {
					targets := value.Items
					if value.Kind == f.Reference {
						targets = []f.Item{{Value: value}}
					}
					for _, item := range targets {
						target := item.Value.Scalar
						if item.Value.Kind != f.Reference || !b.life[target] || b.registry[target].Parent != d.Target {
							return nil, f.ErrParent
						}
						need(target)
						e.reads[target] = true
					}
				}
			}
		}
		result[i] = slices.Sorted(maps.Keys(deps))
	}
	return result, nil
}

func sparseIntersects(a, b map[string]bool) bool {
	for k := range a {
		if b[k] {
			return true
		}
	}
	return false
}
func (g sparseGraph) isolate() {
	groups := map[string]map[string]bool{}
	for _, e := range g {
		e.blocked = ""
	}
	for i, e := range g {
		for _, p := range g[:i] {
			if e.past[p.id] {
				continue
			}
			conflict := sparseIntersects(e.reads, p.writes) || sparseIntersects(p.reads, e.writes)
			for k := range e.writes {
				if p.writes[k] && (strings.HasPrefix(k, "unique/") || strings.HasPrefix(k, "catalog/") || !strings.Contains(k, "/")) {
					conflict = true
				}
			}
			if conflict {
				group := map[string]bool{p.id: true, e.id: true}
				maps.Copy(group, groups[p.id])
				maps.Copy(group, groups[e.id])
				for id := range group {
					groups[id] = group
				}
			}
		}
	}
	for _, e := range g {
		if group := groups[e.id]; group != nil {
			raw, _ := json.Marshal(slices.Sorted(maps.Keys(group)))
			e.blocked = digest(raw)
			continue
		}
		for i, deps := range e.Transaction.Dependencies {
			for _, dep := range deps {
				_, source, _ := strings.Cut(dep, "=")
				if len(source) < 64 {
					continue
				}
				if group := groups[source[:64]]; group != nil && e.Transaction.Operations[i].Action != "restore" {
					groups[e.id] = group
					raw, _ := json.Marshal(slices.Sorted(maps.Keys(group)))
					e.blocked = digest(raw)
				}
			}
		}
	}
}
