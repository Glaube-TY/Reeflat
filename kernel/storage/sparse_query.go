package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
)

var ErrSparseIndex = errors.New("sparse_index_not_ready")

type SparseMatch struct {
	Field string
	Equal f.Value
}

type SparseCursor struct {
	Time, Entity, Scope string
	CreatedAt           int64
}

type SparseQuery struct {
	Fields            []string
	Sort, From, Until string
	Match             *SparseMatch
	After             *SparseCursor
	Count             bool
	Limit             int
}

type SparsePage struct {
	Rows  []SparseRow
	Next  *SparseCursor
	Total *int64
}

func (v *SparseView) selectFields(fields []string) error {
	if len(fields) == 0 {
		return f.ErrDenied
	}
	for _, id := range fields {
		if !v.allowed(id, f.Read) {
			return f.ErrDenied
		}
	}
	return nil
}

func (v *SparseView) visible(row sparseRecord, catalog sparseCatalog, fields []string) (SparseRow, error) {
	visible := SparseRow{Entity: row.Entity, Revision: row.Revision, Cells: map[string]f.Cell{}, ReadOnly: map[string]bool{}, Conflicts: map[string][]f.Cell{}}
	for _, id := range fields {
		d := catalog[id]
		cell, err := sparseCellForDefinition(d.Definition, row.Cells[id])
		if err != nil {
			return SparseRow{}, err
		}
		if _, err := d.Definition.Resolve(cell, false); err != nil {
			return SparseRow{}, err
		}
		visible.Cells[id] = cell
		if len(row.Conflicts[id]) != 0 {
			for _, candidate := range row.Conflicts[id] {
				converted, err := sparseCellForDefinition(d.Definition, candidate)
				if err != nil {
					return SparseRow{}, err
				}
				visible.Conflicts[id] = append(visible.Conflicts[id], converted)
			}
		}
		if !v.allowed(id, f.Write) || len(row.Conflicts[id]) != 0 || d.Successor != "" || sparseTypeChanged(v.catalog[id], d) {
			visible.ReadOnly[id] = true
		}
	}
	return visible, nil
}

func (v *SparseView) Read(ctx context.Context, entity string, fields ...string) (SparseRow, error) {
	if err := v.selectFields(fields); err != nil {
		return SparseRow{}, err
	}
	var result SparseRow
	err := v.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		catalog, _, err := v.current(ctx, tx)
		if err != nil {
			return err
		}
		rows, err := sparseRows(ctx, tx, "SELECT "+sparseColumns+" FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0", entity, v.access.Collection)
		if err != nil {
			return err
		}
		if len(rows) == 0 {
			return sql.ErrNoRows
		}
		result, err = v.visible(rows[0], catalog, fields)
		return err
	})
	return result, err
}

func (v *SparseView) RebuildProjection(ctx context.Context, field string) error {
	a := v.access
	scope := f.Scope{Subject: a.Subject, Dataset: a.Dataset, Field: field, Purpose: f.Read, Channel: f.SearchIndex}
	if contract.IsReadOnly(ctx) || !v.allowed(field, f.Read) || !scope.Allowed(a.Declared, a.Granted) {
		return f.ErrDenied
	}
	return v.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		catalog, revision, err := v.current(ctx, tx)
		if err != nil {
			return err
		}
		d := catalog[field].Definition
		if d.Kind == f.Struct || d.Kind == f.Set || d.Kind == f.Sequence {
			return f.ErrInvalid
		}
		index, err := v.root.db["index"].BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		defer index.Rollback()
		if _, err = index.ExecContext(ctx, "DELETE FROM sparse_terms WHERE field=?", field); err != nil {
			return err
		}
		insert, err := index.PrepareContext(ctx, "INSERT INTO sparse_terms VALUES(?,?,?,?,?,?)")
		if err != nil {
			return err
		}
		defer insert.Close()
		axis := catalog.timeline(a.Collection)
		err = walkSparse(ctx, tx, a.Collection, func(row sparseRecord) error {
			if len(row.Conflicts[field]) != 0 {
				return f.ErrConflict
			}
			cell, err := sparseCellForDefinition(d, row.Cells[field])
			if err != nil {
				return err
			}
			value, err := d.Resolve(cell, false)
			if err != nil || value.Kind == f.Null || value.Kind == f.Missing {
				return err
			}
			term, err := sparseTerm(value)
			if err != nil {
				return err
			}
			if row.Cells[axis].Value.Kind != f.Instant {
				row.BusinessTime = ""
			}
			_, err = insert.ExecContext(ctx, field, value.Kind, term, row.BusinessTime, row.CreatedAt, row.Entity)
			return err
		})
		if err != nil {
			return err
		}
		if _, err = index.ExecContext(ctx, "INSERT OR REPLACE INTO sparse_projection VALUES(?,?)", field, revision); err != nil {
			return err
		}
		return index.Commit()
	})
}

func (v *SparseView) Query(ctx context.Context, queries ...SparseQuery) ([]SparsePage, error) {
	if len(queries) == 0 || len(queries) > 32 {
		return nil, f.ErrInvalid
	}
	pages := make([]SparsePage, len(queries))
	err := v.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		catalog, revision, err := v.current(ctx, tx)
		if err != nil {
			return err
		}
		seen := map[string]int{}
		for i, q := range queries {
			if err = ctx.Err(); err != nil {
				return err
			}
			key, err := sparseBody(q)
			if err != nil {
				return err
			}
			if first, ok := seen[key]; ok {
				body, err := json.Marshal(pages[first])
				if err != nil {
					return err
				}
				if err = json.Unmarshal(body, &pages[i]); err != nil {
					return err
				}
				continue
			}
			seen[key] = i
			pages[i], err = v.page(ctx, tx, catalog, revision, q)
			if err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return pages, nil
}

const sparseOrder = " ORDER BY business_time,created_at,entity_id LIMIT ?"
const sparseRange = " FROM sparse_records INDEXED BY sparse_timeline WHERE collection=? AND deleted=0"

func sparseBounds(q SparseQuery) (string, []any, error) {
	var bounds string
	var args []any
	for i, stamp := range []string{q.From, q.Until} {
		if stamp == "" {
			continue
		}
		instant, err := time.Parse(time.RFC3339Nano, stamp)
		if err != nil {
			return "", nil, f.ErrInvalid
		}
		key := instant.UTC().Format("2006-01-02T15:04:05.000000000Z")
		if i == 0 && q.After != nil {
			if q.After.Time < key {
				return "", nil, f.ErrInvalid
			}
			continue
		}
		bounds += []string{" AND business_time>=?", " AND business_time<?"}[i]
		args = append(args, key)
	}
	return bounds, args, nil
}

func sparseSeek(q SparseQuery) (string, []any) {
	if q.After == nil {
		return sparseOrder, []any{q.Limit + 1}
	}
	return " AND (business_time,created_at,entity_id)>(?,?,?)" + sparseOrder, []any{q.After.Time, q.After.CreatedAt, q.After.Entity, q.Limit + 1}
}

func (v *SparseView) page(ctx context.Context, tx *sql.Tx, catalog sparseCatalog, revision int64, q SparseQuery) (SparsePage, error) {
	var page SparsePage
	collection := v.access.Collection
	axis := catalog.timeline(collection)
	if q.Limit < 1 || q.Limit > 256 {
		return page, f.ErrInvalid
	}
	if v.selectFields(q.Fields) != nil || axis != "" && !v.allowed(axis, f.Read) || q.Sort != "" && q.Sort != axis || axis == "" && (q.From != "" || q.Until != "") {
		return page, f.ErrDenied
	}
	bounds, args, err := sparseBounds(q)
	if err != nil {
		return page, err
	}
	after := q.After
	q.After = nil
	scope, err := sparseBody([]any{revision, v.access.Subject, v.access.Channel, v.permissions, v.access.Catalog, collection, q})
	if err != nil {
		return page, err
	}
	scope = digest([]byte(scope))
	if after != nil && after.Scope != scope {
		return page, f.ErrConflict
	}
	q.After = after
	recordSource := "sparse_records"
	for _, descriptor := range catalog {
		if descriptor.Parent != collection || !descriptor.Timeline || !descriptor.Retired {
			continue
		}
		stamp := "''"
		if axis != "" {
			if !contract.IsID(axis) {
				return page, f.ErrInvalid
			}
			stamp = "CASE WHEN json_type(payload,'$.\"" + axis + "\"') IS NOT NULL THEN business_time ELSE '' END"
		}
		recordSource = "(SELECT " + strings.Replace(sparseColumns, "business_time", stamp+" AS business_time", 1) + " FROM sparse_records)"
		break
	}
	source := sparseRange
	if recordSource != "sparse_records" {
		source = " FROM " + recordSource + " WHERE collection=? AND deleted=0"
	}
	prefix := []any{collection}
	connection := tx
	if match := q.Match; match != nil {
		if !v.allowed(match.Field, f.Read) {
			return page, f.ErrDenied
		}
		d := catalog[match.Field].Definition
		if match.Equal.Kind != d.Kind || match.Equal.Measure != d.Measure {
			return page, f.ErrInvalid
		}
		if _, err = d.Resolve(f.Cell{Head: v.access.Catalog, Value: match.Equal}, false); err != nil {
			return page, err
		}
		term, err := sparseTerm(match.Equal)
		if err != nil {
			return page, err
		}
		index, err := v.root.db["index"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
		if err != nil {
			return page, err
		}
		defer index.Rollback()
		var built int64
		if err = index.QueryRowContext(ctx, "SELECT revision FROM sparse_projection WHERE field=?", match.Field).Scan(&built); err != nil || built != revision {
			return page, errors.Join(ErrSparseIndex, err)
		}
		connection = index
		source = " FROM sparse_terms WHERE field=? AND kind=? AND term=?"
		prefix = []any{match.Field, match.Equal.Kind, term}
	}
	if q.Count {
		page.Total = new(int64)
		full := q
		full.After = nil
		countBounds, countArgs, err := sparseBounds(full)
		if err != nil {
			return page, err
		}
		if err = connection.QueryRowContext(ctx, "SELECT count(*)"+source+countBounds, append(prefix, countArgs...)...).Scan(page.Total); err != nil {
			return page, err
		}
	}
	seek, tail := sparseSeek(q)
	args = append(append(prefix, args...), tail...)
	source += bounds + seek
	if connection != tx {
		rows, err := connection.QueryContext(ctx, "SELECT entity_id"+source, args...)
		if err != nil {
			return page, err
		}
		defer rows.Close()
		args = []any{collection}
		for rows.Next() {
			var id string
			if err = rows.Scan(&id); err != nil {
				return page, err
			}
			args = append(args, id)
		}
		if err = rows.Err(); err != nil || len(args) == 1 {
			return page, err
		}
		source = " FROM " + recordSource + " WHERE collection=? AND deleted=0 AND entity_id IN (" + strings.Repeat("?,", len(args)-2) + "?) ORDER BY business_time,created_at,entity_id"
	}
	records, err := sparseRows(ctx, tx, "SELECT "+sparseColumns+source, args...)
	if err != nil {
		return page, err
	}
	if connection != tx && len(records) != len(args)-1 {
		return page, ErrSparseIndex
	}
	if len(records) > q.Limit {
		last := records[q.Limit-1]
		page.Next = &SparseCursor{Scope: scope, Entity: last.Entity, Time: last.BusinessTime, CreatedAt: last.CreatedAt}
		records = slices.Clip(records[:q.Limit])
	}
	for _, row := range records {
		visible, err := v.visible(row, catalog, q.Fields)
		if err != nil {
			return page, err
		}
		page.Rows = append(page.Rows, visible)
	}
	return page, nil
}
