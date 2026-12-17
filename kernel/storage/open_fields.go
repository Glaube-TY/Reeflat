package storage

import (
	"context"
	"database/sql"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
)

const maxFlexibleValuesBytes = 12 * 1024

func flexibleTypeKey(key string) bool { return contract.CollectionTypeKey(key) }

func flexibleRecordKey(key string) bool {
	return key != "" && len(key) <= 128 && utf8.ValidString(key) && !strings.ContainsRune(key, 0)
}

func flexibleRecordMetadata(key string) bool {
	switch key {
	case "entityId", "revision", "createdAt", "updatedAt", "deletedAt":
		return true
	}
	return false
}

func flexibleRecordValues(values map[string]any) error {
	if values == nil {
		return errors.New("invalid_argument")
	}
	for key := range values {
		if !flexibleRecordKey(key) || flexibleRecordMetadata(key) {
			return errors.New("invalid_argument")
		}
	}
	encoded, err := contract.CanonicalJSON(values)
	if err != nil {
		return errors.New("invalid_argument")
	}
	if len(encoded) > maxFlexibleValuesBytes {
		return ErrBodyTooLarge
	}
	return nil
}

func flexibleRecordTime(stamp int64) string { return time.Unix(stamp, 0).UTC().Format(time.RFC3339) }
func flexibleRecordResult(values map[string]any, id string, revision, created, updated int64, deleted bool) map[string]any {
	result := maps.Clone(values)
	result["entityId"], result["revision"] = id, revision
	result["createdAt"], result["updatedAt"] = flexibleRecordTime(created), flexibleRecordTime(updated)
	result["deletedAt"] = nil
	if deleted {
		result["deletedAt"] = result["updatedAt"]
	}
	return result
}

func openRow(module, key string) *RowPlan {
	if !flexibleTypeKey(key) || !contract.PluginKey(module) {
		return nil
	}
	return &RowPlan{open: true, module: module, spec: storageType{key: key, idKey: "entityId", fields: map[string]scalarField{"valuesJson": {kind: "text", max: maxFlexibleValuesBytes}}}, columns: []rowColumn{
		{"entity_id", "entityId", "string", false, false},
		{"revision", "revision", "int", false, false},
		{"created_at", "createdAt", "dateTime", false, false},
		{"updated_at", "updatedAt", "dateTime", false, false},
		{"deleted_at", "deletedAt", "dateTime", true, false},
		{"values_json", "valuesJson", "string", false, true},
	}}
}

func (s *Session) hiddenFields(key string) map[string]bool {
	if s.recordDeclaration == nil {
		return nil
	}
	return s.recordDeclaration.RetiredFields[key]
}
func (s *Session) recordView(key string) *RowPlan {
	if s.dataPlan != nil && s.dataPlan.rows[key] != nil {
		return s.dataPlan.rows[key]
	}
	return openRow(s.owner, key)
}

func includeOpenRow(plan *ModulePlan, p *RowPlan) *ModulePlan {
	if plan == nil {
		plan = &ModulePlan{key: p.module, rows: map[string]*RowPlan{}}
	}
	next := *plan
	next.rows = maps.Clone(plan.rows)
	next.rows[p.spec.key] = p
	next.order = slices.Sorted(maps.Keys(next.rows))
	return &next
}

func (s *Session) registerFields(ctx context.Context, commands []RecordMutation) error {
	r := s.root
	plan := r.definition.modules[s.owner]
	var additions []*RowPlan
	for _, command := range commands {
		p := s.recordView(command.TypeKey)
		if p == nil {
			return ErrForbidden
		}
		if !p.open {
			continue
		}
		if plan != nil && plan.rows[command.TypeKey] != nil {
			if !plan.rows[command.TypeKey].open {
				return ErrForbidden
			}
			continue
		}
		if command.Operation != "create" {
			return ErrNotFound
		}
		plan = includeOpenRow(plan, p)
		additions = append(additions, p)
	}
	if len(additions) == 0 {
		return nil
	}
	if len(plan.rows) > 128 || len(r.definition.modules) >= 128 && r.definition.modules[s.owner] == nil {
		return ErrDeclaration
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = declareRecordFields(ctx, tx, plan); err != nil {
		return err
	}
	for _, p := range additions {
		declaration, err := contract.CanonicalJSON(map[string]any{"key": p.spec.key, "open": true})
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO record_collections VALUES(?,?,?,?,?)", s.owner, p.spec.key, recordSourceID(s.owner), p.collectionID(), string(declaration)); err != nil {
			return err
		}
	}
	epoch, err := contract.NewID()
	if err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT OR IGNORE INTO domain_query_states VALUES(?,?,0)", s.owner, epoch); err != nil {
		return err
	}
	if err = tx.Commit(); err != nil {
		return err
	}
	r.registerRecordPlan(plan)
	return nil
}

func (p *RowPlan) expandFields(ctx context.Context, declaration *contract.PluginDeclaration, tx *sql.Tx, command RecordMutation, row map[string]any) (map[string]any, error) {
	values := map[string]any{}
	if row != nil {
		if err := contract.Decode(row["values_json"].([]byte), &values); err != nil {
			return nil, ErrIncompatible
		}
	}
	hidden := map[string]any{}
	if declaration != nil {
		for key := range declaration.RetiredFields[command.TypeKey] {
			if value, ok := values[key]; ok {
				hidden[key] = value
				delete(values, key)
			}
		}
	}
	if command.Replace {
		clear(values)
	}
	maps.Copy(values, command.Values)
	if declaration != nil {
		if schema := declaration.CollectionSchema(command.TypeKey); schema != nil && !schema.Accepts(values) {
			return nil, errors.New("invalid_argument")
		}
	}
	maps.Copy(values, hidden)
	if err := flexibleRecordValues(values); err != nil {
		return nil, err
	}
	encoded, err := contract.CanonicalJSON(values)
	if err != nil {
		return nil, err
	}
	var changes []SparseDescriptor
	for _, field := range slices.Sorted(maps.Keys(command.Values)) {
		id := p.fieldID(field)
		var exists bool
		if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sparse_catalog WHERE id=?)", id).Scan(&exists); err != nil {
			return nil, err
		}
		if exists {
			continue
		}
		changes = append(changes, SparseDescriptor{Description: f.Description{Identity: f.Identity{Kind: f.Field, ID: id, Parent: p.collectionID(), Source: recordSourceID(p.module), CreatedBy: sparseDerivedID("reeflat/records/create/" + id)}, Title: field}, Definition: &f.Definition{ID: id, Kind: f.Text}})
	}
	if len(changes) > 0 {
		var base string
		if err = tx.QueryRowContext(ctx, "SELECT catalog FROM sparse_clock").Scan(&base); err != nil {
			return nil, err
		}
		edition, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		if err = defineSparse(ctx, tx, f.SourceBinding{SourceID: recordSourceID(p.module)}, base, edition, false, changes); err != nil {
			return nil, err
		}
	}
	return map[string]any{"valuesJson": string(encoded)}, nil
}

func (p *RowPlan) openPayload(row map[string]any, old map[string]f.Cell) (string, error) {
	var fields map[string]any
	if contract.Decode(row["values_json"].([]byte), &fields) != nil || flexibleRecordValues(fields) != nil {
		return "", ErrIncompatible
	}
	cells := map[string]f.Cell{}
	for name, value := range fields {
		body, err := contract.CanonicalJSON(value)
		if err != nil {
			return "", err
		}
		field := p.fieldID(name)
		cell := old[field]
		if cell.Head == "" || cell.Value.Scalar != string(body) {
			identity, err := sparseBody([]any{row["entity_id"], field, cell.Head, string(body)})
			if err != nil {
				return "", err
			}
			cell = f.Cell{Head: sparseDerivedID(identity), Value: f.Value{Kind: f.Text, Scalar: string(body)}}
		}
		cells[field] = cell
	}
	for field, prior := range old {
		if _, present := cells[field]; present {
			continue
		}
		if prior.Value.Kind != f.Clear {
			identity, err := sparseBody([]any{row["entity_id"], field, prior.Head, nil})
			if err != nil {
				return "", err
			}
			prior = f.Cell{Head: sparseDerivedID(identity), Value: f.Value{Kind: f.Clear}}
		}
		cells[field] = prior
	}
	return sparseBody(cells)
}

func (s *Session) validateCollectionInput(ctx context.Context, commands []RecordMutation) error {
	if s.recordDeclaration == nil {
		return nil
	}
	for _, command := range commands {
		schema := s.recordDeclaration.CollectionSchema(command.TypeKey)
		if schema == nil || command.Operation == "delete" || command.Operation == "check" {
			continue
		}
		values := map[string]any{}
		if command.Operation != "create" && !command.Replace {
			var raw []byte
			err := s.root.db["state"].QueryRowContext(ctx, "SELECT values_json FROM "+s.recordView(command.TypeKey).source()+" WHERE entity_id=? AND revision=?", command.EntityID, command.ExpectedRevision).Scan(&raw)
			if errors.Is(err, sql.ErrNoRows) {
				continue
			}
			if err != nil {
				return err
			}
			if contract.Decode(raw, &values) != nil {
				return ErrIncompatible
			}
		}
		maps.Copy(values, command.Values)
		for key := range s.hiddenFields(command.TypeKey) {
			delete(values, key)
		}
		if !schema.Accepts(values) {
			return errors.New("invalid_argument")
		}
	}
	return nil
}

const openValuesSQL = "(SELECT json_group_object(json_extract(d.body,'$.Title'),json(json_extract(j.value,'$.Value.Scalar'))) FROM json_each(r.payload) j JOIN sparse_catalog d ON j.key=d.id WHERE json_extract(j.value,'$.Value.Kind')!='clear')"
