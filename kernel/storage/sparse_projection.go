package storage

import (
	"context"
	"database/sql"
	"fmt"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"maps"
	"slices"
)

type sparseChoice struct {
	event *sparseEvent
	cell  f.Cell
}

func mergeSparseSet(versions []sparseChoice) (f.Value, error) {
	live := map[string]f.Item{}
	original := map[string]string{}
	for _, add := range versions {
		for _, item := range add.cell.Value.Items {
			body, err := sparseBody(item)
			if err != nil {
				return f.Value{}, err
			}
			if previous, ok := original[item.ID]; ok {
				if previous != body {
					return f.Value{}, f.ErrReuse
				}
				continue
			}
			original[item.ID] = body
			removed := false
			for _, later := range versions {
				if later.event.past[add.event.id] && !slices.ContainsFunc(later.cell.Value.Items, func(other f.Item) bool { return other.ID == item.ID }) {
					removed = true
					break
				}
			}
			if !removed {
				live[item.ID] = item
			}
		}
	}
	merged := f.Value{Kind: f.Set, Items: []f.Item{}}
	for _, id := range slices.Sorted(maps.Keys(live)) {
		merged.Items = append(merged.Items, live[id])
	}
	return merged, nil
}

func (g sparseGraph) project(ctx context.Context, tx *sql.Tx) (string, bool, error) {
	if _, err := tx.ExecContext(ctx, "DELETE FROM sparse_groups"); err != nil {
		return "", false, err
	}
	for _, table := range []string{"assets", "attachments", "objects", "links", "claims", "items", "history", "conflicts", "receipts", "records", "descriptions", "catalog", "editions", "ids"} {
		if _, err := tx.ExecContext(ctx, "DELETE FROM sparse_"+table); err != nil {
			return "", false, err
		}
	}
	b := g.snapshot()
	rows := map[string]*sparseRecord{}
	versions := map[string]map[string][]sparseChoice{}
	edition := ""
	var proof []string
	for n, e := range g {
		t := e.Transaction
		proof = append(proof, e.id+e.blocked)
		if e.blocked != "" {
			continue
		}
		for i, op := range t.Operations {
			head := e.head(i)
			if d := op.Descriptor; d != nil {
				if _, ok := b.registry[d.ID]; !ok {
					return "", false, f.ErrInvalid
				}
				if _, err := tx.ExecContext(ctx, "INSERT OR IGNORE INTO sparse_ids VALUES(?,?,?,?,?)", d.ID, d.Kind, d.Source, d.Parent, d.CreatedBy); err != nil {
					return "", false, err
				}
				body, err := sparseBody(d)
				if err != nil {
					return "", false, err
				}
				version := n*256 + i + 1
				if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_catalog VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET version=excluded.version,body=excluded.body", d.ID, body, version); err != nil {
					return "", false, err
				}
				if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_descriptions VALUES(?,?,?)", d.ID, version, body); err != nil {
					return "", false, err
				}
				edition = head
				if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_editions VALUES(?,?)", edition, version); err != nil {
					return "", false, err
				}
				continue
			}
			if op.Action == "check" {
				continue
			}
			id := op.Entity
			if op.Action == "create" {
				if err := claimSparseID(ctx, tx, b.registry[id]); err != nil {
					return "", false, err
				}
				rows[id] = &sparseRecord{Collection: op.Collection, CreatedAt: int64(n*256 + i + 1), SparseRow: SparseRow{Entity: id, Cells: map[string]f.Cell{}}}
				versions[id] = map[string][]sparseChoice{}
			}
			row := rows[id]
			if row == nil {
				return "", false, f.ErrParent
			}
			row.Revision++
			row.Deleted = !b.life[id]
			for key, value := range op.Writes {
				d := b.catalog[key].Definition
				cell := f.Cell{Head: head, Value: value}
				if value.Kind != f.Null && value.Kind != f.Clear && (value.Kind != d.Kind || value.Measure != d.Measure) {
					prior := f.Definition{ID: key, Kind: value.Kind, Measure: value.Measure, Required: d.Required}
					converted, err := prior.Widen(*d, cell, e.head(i+256))
					if err != nil {
						return "", false, err
					}
					cell = converted
				}
				versions[id][key] = append(versions[id][key], sparseChoice{e, cell})
			}
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO sparse_receipts VALUES(?,?,?,?)", t.Request, e.id, t.Operations[0].Entity, n+1); err != nil {
			return "", false, err
		}
	}
	for _, row := range rows {
		if _, err := tx.ExecContext(ctx, "INSERT INTO sparse_records VALUES(?,?,?,'',?,?,'{}')", row.Entity, row.Collection, row.Deleted, row.CreatedAt, row.Revision); err != nil {
			return "", false, err
		}
	}
	conflicted := false
	for id, row := range rows {
		changes := map[string]f.Value{}
		for field, history := range versions[id] {
			var active []sparseChoice
			variants := map[string]bool{}
			for i, choice := range history {
				body, err := sparseBody(choice.cell)
				if err != nil {
					return "", false, err
				}
				if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_history VALUES(?,?,?,?)", id, field, i+1, body); err != nil {
					return "", false, err
				}
				if slices.ContainsFunc(history[i+1:], func(later sparseChoice) bool { return later.event.past[choice.event.id] }) {
					continue
				}
				active = append(active, choice)
				raw, _ := sparseBody(choice.cell.Value)
				variants[raw] = true
			}
			cell := active[0].cell
			if b.catalog[field].Definition.Kind == f.Set && len(active) > 1 {
				merged, err := mergeSparseSet(history)
				if err != nil {
					return "", false, err
				}
				cell.Value = merged
			} else if len(variants) > 1 {
				conflicted = true
				var candidates []string
				for _, choice := range active {
					body, err := sparseBody(choice.cell.Value)
					if err != nil {
						return "", false, err
					}
					candidates = append(candidates, choice.cell.Head+digest([]byte(body)))
					if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_conflicts VALUES(?,?,?,?)", id, field, choice.cell.Head, body); err != nil {
						return "", false, err
					}
				}
				slices.Sort(candidates)
				group, err := v.SparseHash(candidates)
				if err != nil {
					return "", false, err
				}
				proof = append(proof, fmt.Sprintf("%s/%s/%s", id, field, group))
				if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_groups VALUES(?,?,?)", id, field, group); err != nil {
					return "", false, err
				}
			}
			row.Cells[field] = cell
			if !row.Deleted {
				changes[field] = cell.Value
			}
		}
		if err := saveSparseRow(ctx, tx, b.catalog, *row, nil, changes); err != nil {
			return "", false, err
		}
		if row.Deleted {
			for field, cell := range row.Cells {
				for position, item := range cell.Value.Items {
					if err := claimSparseID(ctx, tx, f.Identity{ID: item.ID, Kind: f.Element, Parent: field, Source: b.catalog[field].Source, CreatedBy: cell.Head}); err != nil {
						return "", false, err
					}
					body, err := sparseBody(item.Value)
					if err != nil {
						return "", false, err
					}
					if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_items VALUES(?,?,?,?,?)", id, field, item.ID, position, body); err != nil {
						return "", false, err
					}
				}
			}
		}
	}
	for _, e := range g {
		if e.blocked != "" {
			continue
		}
		for _, op := range e.Transaction.Operations {
			m := op.Manifest
			if m == nil {
				continue
			}
			for id, kind := range map[string]f.IdentityKind{m.AttachmentID: f.Attachment, m.VersionID: f.Version, m.ObjectID: f.Object} {
				if kind == f.Attachment && op.Predecessor != "" {
					continue
				}
				parent := e.Transaction.Dataset
				if kind == f.Version {
					parent = m.AttachmentID
				}
				if err := claimSparseID(ctx, tx, f.Identity{ID: id, Kind: kind, Source: b.catalog[op.Collection].Source, Parent: parent, CreatedBy: e.Transaction.Request}); err != nil {
					return "", false, err
				}
			}
			if _, err := tx.ExecContext(ctx, "INSERT INTO sparse_objects VALUES(?,?,?,?)", m.ObjectID, m.SHA256, m.Bytes, m.Layout); err != nil {
				return "", false, err
			}
			if _, err := tx.ExecContext(ctx, "INSERT INTO sparse_attachments VALUES(?,?,?,NULLIF(?,''),?,?,0)", m.VersionID, m.AttachmentID, m.ObjectID, op.Predecessor, op.Name, op.MIME); err != nil {
				return "", false, err
			}
			for field := range op.Writes {
				if _, err := tx.ExecContext(ctx, "INSERT INTO sparse_assets VALUES(?,?,?)", op.Entity, field, m.VersionID); err != nil {
					return "", false, err
				}
			}
		}
	}
	if _, err := tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=?,catalog=?", len(g), edition); err != nil {
		return "", false, err
	}
	slices.Sort(proof)
	sum, err := v.SparseHash([]any{proof, rows, b.catalog})
	return sum, conflicted, err
}
