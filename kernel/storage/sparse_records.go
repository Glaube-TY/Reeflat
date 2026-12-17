package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
)

type SparseRow struct {
	Entity    string
	Revision  int64
	Cells     map[string]f.Cell
	ReadOnly  map[string]bool
	Conflicts map[string][]f.Cell
}

type sparseRecord struct {
	SparseRow
	Collection, BusinessTime string
	CreatedAt                int64
	Deleted                  bool
}

const sparseColumns = "entity_id,collection,deleted,business_time,created_at,revision,payload"

func sparseRows(ctx context.Context, tx *sql.Tx, query string, args ...any) ([]sparseRecord, error) {
	rows, err := tx.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var records []sparseRecord
	ids := []any{}
	positions := map[string]int{}
	for rows.Next() {
		var row sparseRecord
		var payload []byte
		if err = rows.Scan(&row.Entity, &row.Collection, &row.Deleted, &row.BusinessTime, &row.CreatedAt, &row.Revision, &payload); err != nil {
			return nil, err
		}
		if err = json.Unmarshal(payload, &row.Cells); err != nil {
			return nil, err
		}
		positions[row.Entity] = len(records)
		ids = append(ids, row.Entity)
		records = append(records, row)
	}
	if err = rows.Err(); err != nil || len(ids) == 0 {
		return nil, err
	}
	in := " WHERE entity IN (" + strings.Repeat("?,", len(ids)-1) + "?)"
	for childIndex, children := range []string{"SELECT entity,field,element,body FROM sparse_items" + in + " ORDER BY entity,field,position", "SELECT entity,field,head,body FROM sparse_conflicts" + in + " ORDER BY entity,field,head"} {
		childrenRows, err := tx.QueryContext(ctx, children, ids...)
		if err != nil {
			return nil, err
		}
		defer childrenRows.Close()
		for childrenRows.Next() {
			var entity, field, id string
			var body []byte
			if err = childrenRows.Scan(&entity, &field, &id, &body); err != nil {
				return nil, err
			}
			row := &records[positions[entity]]
			var value f.Value
			if err = json.Unmarshal(body, &value); err != nil {
				return nil, err
			}
			if childIndex == 0 {
				cell := row.Cells[field]
				cell.Value.Items = append(cell.Value.Items, f.Item{ID: id, Value: value})
				row.Cells[field] = cell
			} else {
				if row.Conflicts == nil {
					row.Conflicts = map[string][]f.Cell{}
				}
				row.Conflicts[field] = append(row.Conflicts[field], f.Cell{Head: id, Value: value})
			}
		}
		if err = childrenRows.Err(); err != nil {
			return nil, err
		}
	}
	return records, nil
}

func sparseTerm(value f.Value) (string, error) {
	switch value.Kind {
	case f.Instant:
		instant, err := time.Parse(time.RFC3339Nano, value.Time.UTC)
		if err != nil {
			return "", err
		}
		return instant.UTC().Format("2006-01-02T15:04:05.000000000Z"), nil
	case f.Text, f.Boolean, f.Reference, f.Integer, f.Decimal:
		return value.Scalar, nil
	default:
		return "", f.ErrInvalid
	}
}

func sparseBody(value any) (string, error) {
	body, err := json.Marshal(value)
	return string(body), err
}

func storeSparseField(ctx context.Context, tx *sql.Tx, entity string, d SparseDescriptor, previous, next f.Cell) error {
	for _, table := range []string{"sparse_items", "sparse_claims", "sparse_links"} {
		if _, err := tx.ExecContext(ctx, "DELETE FROM "+table+" WHERE entity=? AND field=?", entity, d.ID); err != nil {
			return err
		}
	}
	value := next.Value
	if value.Kind == f.Clear || value.Kind == f.Null {
		return nil
	}
	if d.Unique {
		term, err := sparseTerm(value)
		if err != nil {
			return err
		}
		result, err := tx.ExecContext(ctx, "INSERT INTO sparse_claims VALUES(?,?,?) ON CONFLICT DO NOTHING", d.ID, term, entity)
		if err != nil {
			return err
		}
		if n, err := result.RowsAffected(); err != nil || n != 1 {
			return errors.Join(f.ErrConflict, err)
		}
	}
	old := map[string]bool{}
	for _, item := range previous.Value.Items {
		old[item.ID] = true
	}
	targets := map[string]bool{}
	if value.Kind == f.Reference {
		targets[value.Scalar] = true
	}
	for position, item := range value.Items {
		if !old[item.ID] {
			if err := claimSparseID(ctx, tx, f.Identity{ID: item.ID, Kind: f.Element, Parent: d.ID, Source: d.Source, CreatedBy: next.Head}); err != nil {
				return err
			}
		}
		body, err := sparseBody(item.Value)
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_items VALUES(?,?,?,?,?)", entity, d.ID, item.ID, position, body); err != nil {
			return err
		}
		if d.Target != "" && item.Value.Kind != f.Reference {
			return f.ErrInvalid
		}
		targets[item.Value.Scalar] = true
	}
	if d.Target != "" {
		for target := range targets {
			result, err := tx.ExecContext(ctx, "INSERT INTO sparse_links SELECT ?,?,entity_id FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0", entity, d.ID, target, d.Target)
			if err != nil {
				return err
			}
			if n, err := result.RowsAffected(); err != nil || n != 1 {
				return errors.Join(f.ErrParent, err)
			}
		}
	}
	return nil
}

func saveSparseRow(ctx context.Context, tx *sql.Tx, catalog sparseCatalog, row sparseRecord, previous map[string]f.Cell, changes map[string]f.Value) error {
	payload := maps.Clone(row.Cells)
	for id, cell := range payload {
		if cell.Value.Items != nil {
			cell.Value.Items = []f.Item{}
			payload[id] = cell
		}
	}
	if axis := catalog.timeline(row.Collection); axis != "" {
		row.BusinessTime = ""
		if stamp := payload[axis].Value; stamp.Kind == f.Instant {
			key, err := sparseTerm(stamp)
			if err != nil {
				return err
			}
			row.BusinessTime = key
		}
	}
	body, err := sparseBody(payload)
	if err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_records VALUES(?,?,?,?,?,?,?) ON CONFLICT(entity_id) DO UPDATE SET revision=excluded.revision,business_time=excluded.business_time,payload=excluded.payload", row.Entity, row.Collection, row.Deleted, row.BusinessTime, row.CreatedAt, row.Revision, body); err != nil {
		return err
	}
	for field := range changes {
		prior := previous[field]
		if prior.Head != "" {
			original, err := sparseBody(prior)
			if err != nil {
				return err
			}
			if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_history VALUES(?,?,?,?)", row.Entity, field, row.Revision-1, original); err != nil {
				return err
			}
		}
		if err = storeSparseField(ctx, tx, row.Entity, catalog[field], prior, row.Cells[field]); err != nil {
			return err
		}
	}
	return nil
}

func walkSparse(ctx context.Context, tx *sql.Tx, collection string, visit func(sparseRecord) error) error {
	after := ""
	for {
		query := "SELECT " + sparseColumns + " FROM sparse_records WHERE entity_id>?"
		args := []any{after}
		if collection != "" {
			query += " AND collection=? AND deleted=0"
			args = append(args, collection)
		}
		records, err := sparseRows(ctx, tx, query+" ORDER BY entity_id LIMIT 128", args...)
		if err != nil {
			return err
		}
		for _, row := range records {
			if err = visit(row); err != nil {
				return err
			}
			after = row.Entity
		}
		if len(records) < 128 {
			return nil
		}
	}
}

func widenSparseField(ctx context.Context, tx *sql.Tx, catalog sparseCatalog, prior, next SparseDescriptor) error {
	catalog[next.ID] = next
	if prior.Unique {
		if _, err := tx.ExecContext(ctx, "DELETE FROM sparse_claims WHERE field=?", prior.ID); err != nil {
			return err
		}
	}
	return walkSparse(ctx, tx, next.Parent, func(row sparseRecord) error {
		if len(row.Conflicts[next.ID]) != 0 {
			return f.ErrConflict
		}
		cell := row.Cells[next.ID]
		if cell.Head == "" || cell.Value.Kind == f.Clear || cell.Value.Kind == f.Null {
			return nil
		}
		var element string
		var err error
		if next.Definition.Kind == f.Sequence {
			if element, err = contract.NewID(); err != nil {
				return err
			}
		}
		converted, err := prior.Definition.Widen(*next.Definition, cell, element)
		if err != nil {
			return err
		}
		row.Cells[next.ID] = converted
		row.Revision++
		return saveSparseRow(ctx, tx, catalog, row, map[string]f.Cell{next.ID: cell}, map[string]f.Value{next.ID: converted.Value})
	})
}

func (r *Root) RecordSparseConflict(ctx context.Context, entity, field, head string, candidate f.Cell) error {
	if head == "" || candidate.Head == "" || candidate.Head == head || candidate.Validate() != nil {
		return f.ErrInvalid
	}
	return r.sparseTx(ctx, true, func(tx *sql.Tx) error {
		catalog, err := readSparseCatalog(ctx, tx, "")
		if err != nil {
			return err
		}
		d := catalog[field]
		if d.Definition == nil {
			return f.ErrInvalid
		}
		if _, err = d.Definition.Resolve(candidate, false); err != nil {
			return err
		}
		rows, err := sparseRows(ctx, tx, "SELECT "+sparseColumns+" FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0", entity, d.Parent)
		if err != nil {
			return err
		}
		if len(rows) != 1 || rows[0].Cells[field].Head != head {
			return f.ErrParent
		}
		body, err := sparseBody(candidate.Value)
		if err != nil {
			return err
		}
		for _, existing := range rows[0].Conflicts[field] {
			if existing.Head == candidate.Head {
				previous, err := sparseBody(existing.Value)
				if err != nil {
					return err
				}
				if previous != body {
					return f.ErrReuse
				}
				return nil
			}
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_conflicts VALUES(?,?,?,?)", entity, field, candidate.Head, body); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "UPDATE sparse_records SET revision=revision+1 WHERE entity_id=?", entity); err != nil {
			return err
		}
		_, err = tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=revision+1")
		return err
	})
}

func (v *SparseView) Apply(ctx context.Context, p f.Patch, create bool) (int64, error) {
	a := v.access
	if p.Dataset != a.Dataset || p.Collection != a.Collection || p.Catalog != a.Catalog || p.Author != a.Subject || p.Channel != a.Channel {
		return 0, f.ErrDenied
	}
	if create && p.Strict {
		return 0, f.ErrBasis
	}
	message, err := p.SigningBytes()
	if err != nil {
		return 0, err
	}
	if create {
		message = append(message, '+')
	}
	hash := digest(message)
	var revision int64
	err = v.root.sparseTx(ctx, true, func(tx *sql.Tx) error {
		catalog, _, err := v.current(ctx, tx)
		if err != nil {
			return err
		}
		for field := range p.ReadHeads {
			if _, writing := p.Writes[field]; !writing && !v.allowed(field, f.Read) {
				return f.ErrDenied
			}
		}
		for id := range p.Writes {
			if !v.allowed(id, f.Write) {
				return f.ErrDenied
			}
		}
		var original string
		err = tx.QueryRowContext(ctx, "SELECT digest,revision FROM sparse_receipts WHERE request=?", p.Request).Scan(&original, &revision)
		if err == nil {
			if hash != original {
				return f.ErrReuse
			}
			return nil
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		rows, err := sparseRows(ctx, tx, "SELECT "+sparseColumns+" FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0", p.Record, a.Collection)
		if err != nil {
			return err
		}
		var row sparseRecord
		if create {
			if len(rows) != 0 {
				return f.ErrReuse
			}
			row = sparseRecord{Collection: a.Collection, CreatedAt: time.Now().UnixMicro(), SparseRow: SparseRow{Entity: p.Record, Revision: 1, Cells: map[string]f.Cell{}}}
		} else {
			if len(rows) != 1 {
				return f.ErrParent
			}
			row = rows[0]
		}
		fields := map[string]f.Definition{}
		for id, d := range v.catalog {
			if d.Parent == a.Collection && d.Kind == f.Field {
				fields[id] = *d.Definition
			}
		}
		for id := range p.ReadHeads {
			if len(row.Conflicts[id]) != 0 {
				return f.ErrConflict
			}
			if _, writes := p.Writes[id]; writes && (catalog[id].Successor != "" || sparseTypeChanged(v.catalog[id], catalog[id])) {
				return f.ErrSuccessor
			}
		}
		basis := f.Snapshot{Dataset: a.Dataset, Collection: a.Collection, Record: p.Record, Catalog: a.Catalog, Revision: row.Revision, Fields: fields, Cells: row.Cells}
		next, err := p.Apply(basis, a.Declared, a.Granted)
		if err != nil {
			return err
		}
		if create {
			for id, d := range catalog {
				if d.Parent != a.Collection || d.Kind != f.Field || d.Retired {
					continue
				}
				if _, err = d.Definition.Resolve(next.Cells[id], true); err != nil {
					return err
				}
			}
			identity := f.Identity{Kind: f.Record, ID: p.Record, Parent: a.Collection, Source: catalog[a.Collection].Source, CreatedBy: p.Request}
			registry := f.Registry{a.Collection: catalog[a.Collection].Identity}
			if err = registry.Register(identity); err != nil {
				return err
			}
			if err = claimSparseID(ctx, tx, identity); err != nil {
				return err
			}
			next.Revision = 1
		}
		revision = next.Revision
		row.Revision = revision
		row.Cells = next.Cells
		if err = saveSparseRow(ctx, tx, catalog, row, basis.Cells, p.Writes); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_receipts VALUES(?,?,?,?)", p.Request, hash, p.Record, revision); err != nil {
			return err
		}
		_, err = tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=revision+1")
		return err
	})
	if err != nil {
		return 0, err
	}
	return revision, nil
}
