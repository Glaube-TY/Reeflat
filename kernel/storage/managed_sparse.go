package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	"reflect"
	"strconv"
	"time"
)

func recordSourceID(key string) string { return sparseDerivedID("reeflat/records/source/" + key) }
func recordCollectionID(module, key string) string {
	return sparseDerivedID("reeflat/records/collection/" + module + "/" + key)
}
func (p *RowPlan) collectionID() string { return recordCollectionID(p.module, p.spec.key) }
func (p *RowPlan) fieldID(key string) string {
	return sparseDerivedID("reeflat/records/field/" + p.module + "/" + p.spec.key + "/" + key)
}
func (p *RowPlan) recordKind(key string) f.Kind {
	switch p.spec.fields[key].kind {
	case "text":
		return f.Text
	case "reference":
		return f.Reference
	case "timestamp":
		return f.Instant
	case "boolean":
		return f.Boolean
	case "integer":
		return f.Integer
	}
	return f.Missing
}

func declareRecordFields(ctx context.Context, tx *sql.Tx, plan *ModulePlan) error {
	catalog, err := readSparseCatalog(ctx, tx, "")
	if err != nil {
		return err
	}
	var base string
	if err = tx.QueryRowContext(ctx, "SELECT catalog FROM sparse_clock").Scan(&base); err != nil {
		return err
	}
	source := recordSourceID(plan.key)
	dataset := sparseDerivedID("reeflat/records/dataset/" + plan.key)
	var changes []SparseDescriptor
	describe := func(kind f.IdentityKind, id, parent, title string) SparseDescriptor {
		return SparseDescriptor{Description: f.Description{Title: title, Identity: f.Identity{Kind: kind, ID: id, Parent: parent, Source: source, CreatedBy: sparseDerivedID("reeflat/records/create/" + id)}}}
	}
	add := func(d SparseDescriptor) error {
		if old, present := catalog[d.ID]; present {
			if old.Identity != d.Identity || old.Retired || old.Definition != nil && (d.Definition == nil || old.Definition.Kind != d.Definition.Kind) {
				return f.ErrReuse
			}
			return nil
		}
		changes = append(changes, d)
		return nil
	}
	if err = add(describe(f.Dataset, dataset, "", plan.key)); err != nil {
		return err
	}
	for _, key := range plan.order {
		p := plan.rows[key]
		if err = add(describe(f.Collection, p.collectionID(), dataset, key)); err != nil {
			return err
		}
	}
	for _, key := range plan.order {
		p := plan.rows[key]
		if p.open {
			continue
		}
		for _, col := range p.columns[5:] {
			d := describe(f.Field, p.fieldID(col.field), p.collectionID(), col.field)
			d.Definition = &f.Definition{ID: d.ID, Kind: p.recordKind(col.field)}
			if err = add(d); err != nil {
				return err
			}
		}
	}
	if len(changes) == 0 {
		return nil
	}
	edition, err := contract.NewID()
	if err != nil {
		return err
	}
	return defineSparse(ctx, tx, f.SourceBinding{SourceID: source}, base, edition, false, changes)
}

func (p *RowPlan) cellValue(col rowColumn, raw any) (f.Value, error) {
	if raw == nil {
		return f.Value{Kind: f.Null}, nil
	}
	value := f.Value{Kind: p.recordKind(col.field)}
	switch value.Kind {
	case f.Integer, f.Boolean, f.Instant:
		n, ok := sqlInteger(raw)
		if !ok {
			return f.Value{}, ErrTypedRow
		}
		switch value.Kind {
		case f.Integer:
			value.Scalar = strconv.FormatInt(n, 10)
		case f.Boolean:
			value.Scalar = strconv.FormatBool(n != 0)
		case f.Instant:
			value.Time.UTC = time.Unix(n, 0).UTC().Format(time.RFC3339)
		}
	case f.Text, f.Reference:
		switch v := raw.(type) {
		case []byte:
			value.Scalar = string(v)
		case string:
			value.Scalar = v
		default:
			return f.Value{}, ErrTypedRow
		}
	default:
		return f.Value{}, ErrTypedRow
	}
	return value, nil
}

func (p *RowPlan) recordPayload(row map[string]any, previous string) (string, error) {
	if _, err := p.EncodeRow(row); err != nil {
		return "", err
	}
	cells := map[string]f.Cell{}
	if previous != "" {
		if err := json.Unmarshal([]byte(previous), &cells); err != nil || cells == nil {
			return "", ErrIncompatible
		}
	}
	if p.open {
		return p.openPayload(row, cells)
	}
	entity := row[sqlField(p.spec.idKey)].(string)
	_, ok := sqlInteger(row["revision"])
	if !ok {
		return "", ErrIncompatible
	}
	for _, col := range p.columns[5:] {
		field := p.fieldID(col.field)
		value, err := p.cellValue(col, row[col.name])
		if err != nil {
			return "", err
		}
		old, exists := cells[field]
		if !exists && value.Kind == f.Null || exists && reflect.DeepEqual(old.Value, value) {
			continue
		}
		body, err := sparseBody(value)
		if err != nil {
			return "", err
		}
		cells[field] = f.Cell{Head: sparseDerivedID(entity + "/" + field + "/" + old.Head + "/" + body), Value: value}
	}
	return sparseBody(cells)
}

func (p *RowPlan) saveRecord(ctx context.Context, tx stateWriter, row map[string]any, prior any) error {
	id := row[sqlField(p.spec.idKey)].(string)
	collection := p.collectionID()
	var previous string
	if prior != nil {
		reader, ok := tx.(*sql.Tx)
		if !ok {
			return ErrIncompatible
		}
		if err := reader.QueryRowContext(ctx, "SELECT payload FROM sparse_records WHERE entity_id=? AND collection=? AND revision=?", id, collection, prior).Scan(&previous); err != nil {
			if errors.Is(err, sql.ErrNoRows) {
				return ErrConflict
			}
			return err
		}
	}
	payload, err := p.recordPayload(row, previous)
	if err != nil {
		return err
	}
	if _, direct := tx.(*sql.Tx); direct {
		if _, err = tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=revision+1"); err != nil {
			return err
		}
	}
	if prior == nil {
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_ids VALUES(?,?,?,?,?)", id, string(f.Record), recordSourceID(p.module), collection, sparseDerivedID("reeflat/records/create/"+id)); err != nil {
			return dataConstraint(err)
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO sparse_records(entity_id,collection,deleted,business_time,created_at,revision,payload,updated_at,deleted_at) VALUES(?,?,?,?,?,?,?,?,?)", id, collection, row["deleted_at"] != nil, "", row["created_at"], row["revision"], payload, row["updated_at"], row["deleted_at"])
		return dataConstraint(err)
	}
	result, err := tx.ExecContext(ctx, "UPDATE sparse_records SET revision=?,updated_at=?,deleted_at=?,deleted=?,payload=? WHERE entity_id=? AND collection=? AND revision=? AND created_at=?", row["revision"], row["updated_at"], row["deleted_at"], row["deleted_at"] != nil, payload, id, collection, prior, row["created_at"])
	if err != nil {
		return dataConstraint(err)
	}
	if n, err := result.RowsAffected(); err != nil || n != 1 {
		return errors.Join(ErrConflict, err)
	}
	return nil
}
func (p *RowPlan) readHeads(ctx context.Context, tx *sql.Tx, entity string) (map[string]string, error) {
	var raw []byte
	if err := tx.QueryRowContext(ctx, "SELECT payload FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0", entity, p.collectionID()).Scan(&raw); err != nil {
		return nil, err
	}
	var cells map[string]f.Cell
	if err := json.Unmarshal(raw, &cells); err != nil {
		return nil, err
	}
	heads := map[string]string{}
	if p.open {
		rows, err := tx.QueryContext(ctx, "SELECT id,json_extract(body,\x27$.Title\x27) FROM sparse_catalog WHERE id IN (SELECT id FROM sparse_ids WHERE parent=? AND kind=\x27field\x27)", p.collectionID())
		if err != nil {
			return nil, err
		}
		defer rows.Close()
		for rows.Next() {
			var id, name string
			if err = rows.Scan(&id, &name); err != nil {
				return nil, err
			}
			heads[name] = cells[id].Head
		}
		return heads, rows.Err()
	}
	for _, col := range p.columns[5:] {
		heads[col.field] = cells[p.fieldID(col.field)].Head
	}
	return heads, nil
}

func (p *RowPlan) checkHeads(ctx context.Context, tx *sql.Tx, command RecordMutation) error {
	heads, err := p.readHeads(ctx, tx, command.EntityID)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrConflict
	}
	if err != nil {
		return err
	}
	for key, head := range command.ReadHeads {
		current, ok := heads[key]
		if !ok {
			return ErrForbidden
		}
		if head != current {
			return ErrConflict
		}
	}
	return nil
}
