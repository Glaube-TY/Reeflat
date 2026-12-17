package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"io"
	"maps"
	"slices"
	"strings"

	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
)

type sparseLine struct {
	Type    string `json:"type"`
	Content any    `json:"content"`
}

func (r *Root) ExportSparse(ctx context.Context, out io.Writer) error {
	return r.exportSparse(ctx, out, nil, nil)
}

func (v *SparseView) Export(ctx context.Context, out io.Writer, fields ...string) error {
	if err := v.selectFields(fields); err != nil {
		return err
	}
	return v.root.exportSparse(ctx, out, v, slices.Clone(fields))
}

func (r *Root) exportSparse(ctx context.Context, out io.Writer, view *SparseView, fields []string) error {
	if out == nil {
		return f.ErrInvalid
	}
	return r.sparseTx(ctx, false, sparseExportWriter(ctx, out, view, fields, false))
}

func sparseExportWriter(ctx context.Context, out io.Writer, view *SparseView, fields []string, replicated bool) func(*sql.Tx) error {
	return func(tx *sql.Tx) error {
		hash := sha256.New()
		encoder := json.NewEncoder(io.MultiWriter(out, hash))
		emit := func(kind string, content any) error {
			if err := ctx.Err(); err != nil {
				return err
			}
			return encoder.Encode(sparseLine{kind, content})
		}
		var collection string
		var catalog sparseCatalog
		var err error
		if view == nil {
			catalog, err = readSparseCatalog(ctx, tx, "")
		} else {
			collection = view.access.Collection
			catalog, _, err = view.current(ctx, tx)
		}
		if err != nil {
			return err
		}
		if replicated {
			rows, err := tx.QueryContext(ctx, "SELECT id FROM sparse_catalog WHERE version>=0")
			if err != nil {
				return err
			}
			defer rows.Close()
			for rows.Next() {
				var id string
				if err = rows.Scan(&id); err != nil {
					return err
				}
				delete(catalog, id)
			}
			if err = rows.Err(); err != nil {
				return err
			}
		}
		if err = emit("format", map[string]any{"version": sparseFeature, "restricted": view != nil, "checksum": "sha256 of preceding UTF-8 lines including LF", "numbers": "coefficient * 10^-Scale", "missing": "absent cell", "time": "UTC with precision, zone and local day"}); err != nil {
			return err
		}
		for _, id := range slices.Sorted(maps.Keys(catalog)) {
			d := catalog[id]
			if view != nil {
				switch d.Kind {
				case f.Dataset:
					if id != view.access.Dataset {
						continue
					}
				case f.Collection:
					if id != collection {
						continue
					}
				case f.Field:
					if !slices.Contains(fields, id) {
						continue
					}
					if !slices.Contains(fields, d.Successor) {
						d.Successor = ""
					}
					if d.Target != collection {
						d.Target = ""
					}
				case f.Option:
					if !slices.Contains(fields, d.Parent) {
						continue
					}
				default:
					continue
				}
			}
			if err = emit("descriptor", d); err != nil {
				return err
			}
		}
		err = walkSparse(ctx, tx, collection, func(row sparseRecord) error {
			if view == nil {
				if replicated && catalog[row.Collection].ID == "" {
					return nil
				}
				if row.Cells[catalog.timeline(row.Collection)].Value.Kind != f.Instant {
					row.BusinessTime = ""
				}
				for _, id := range slices.Sorted(maps.Keys(row.Cells)) {
					original := row.Cells[id]
					field := catalog[id].Definition
					if field == nil {
						return f.ErrInvalid
					}
					cell, err := sparseCellForDefinition(field, original)
					if err != nil {
						return err
					}
					if cell.Value.Kind != original.Value.Kind || cell.Value.Measure != original.Value.Measure {
						if err = emit("originalCell", map[string]any{"entity": row.Entity, "field": id, "cell": original}); err != nil {
							return err
						}
						row.Cells[id] = cell
					}
				}
				return emit("record", row)
			}
			filtered, err := view.visible(row, catalog, fields)
			if err != nil {
				return err
			}
			filtered.Revision = 0
			return emit("record", filtered)
		})
		if err != nil {
			return err
		}
		if view == nil {
			for _, part := range []struct{ kind, query string }{
				{"signedTransaction", "SELECT json_object('id',id,'isolation',isolation,'envelope',json(envelope)) FROM sparse_journal WHERE pending=0 ORDER BY id"},
				{"fieldConflict", "SELECT json_object('entity',entity,'field',field,'id',group_id) FROM sparse_groups ORDER BY entity,field"},
				{"edition", "SELECT json_object('id',id,'version',version) FROM sparse_editions ORDER BY version"},
				{"description", "SELECT json_object('version',version,'descriptor',json(body)) FROM sparse_descriptions ORDER BY version,id"},
				{"identity", "SELECT json_object('id',id,'kind',kind,'source',source,'parent',parent,'createdBy',created_by) FROM sparse_ids ORDER BY id"},
				{"history", "SELECT json_object('entity',entity,'field',field,'revision',revision,'cell',json(body)) FROM sparse_history ORDER BY entity,field,revision"},
				{"relation", "SELECT json_object('entity',entity,'field',field,'target',target) FROM sparse_links ORDER BY entity,field,target"},
				{"object", "SELECT json_object('id',object_id,'sha256',sha256,'bytes',bytes,'layout',layout) FROM sparse_objects ORDER BY object_id"},
				{"attachment", "SELECT json_object('id',attachment,'version',version_id,'object',object_id,'predecessor',predecessor,'name',name,'mime',mime,'deleted',deleted) FROM sparse_attachments ORDER BY version_id"},
				{"asset", "SELECT json_object('entity',entity,'field',field,'version',version_id) FROM sparse_assets ORDER BY entity,field,version_id"},
			} {
				if replicated {
					switch part.kind {
					case "edition", "description":
						part.query = strings.Replace(part.query, " ORDER BY", " WHERE version<0 ORDER BY", 1)
					case "attachment", "asset":
						part.query = strings.Replace(part.query, " ORDER BY", " WHERE version_id NOT IN (SELECT id FROM sparse_ids WHERE source IN (SELECT source FROM record_collections)) ORDER BY", 1)
					case "object":
						part.query = strings.Replace(part.query, " ORDER BY", " WHERE object_id NOT IN (SELECT id FROM sparse_ids WHERE source IN (SELECT source FROM record_collections)) ORDER BY", 1)
					case "identity":
						part.query = strings.Replace(part.query, " ORDER BY", " WHERE source NOT IN (SELECT source FROM record_collections) ORDER BY", 1)
					}
				}
				rows, err := tx.QueryContext(ctx, part.query)
				if err != nil {
					return err
				}
				defer rows.Close()
				for rows.Next() {
					var body []byte
					if err = rows.Scan(&body); err != nil {
						return err
					}
					if err = emit(part.kind, json.RawMessage(body)); err != nil {
						return err
					}
				}
				if err = rows.Err(); err != nil {
					return err
				}
			}
		}
		if err = ctx.Err(); err != nil {
			return err
		}
		return json.NewEncoder(out).Encode(sparseLine{"sha256", hex.EncodeToString(hash.Sum(nil))})
	}
}
