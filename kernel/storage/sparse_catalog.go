package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"maps"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
)

type SparseDescriptor struct {
	f.Description
	Definition        *f.Definition
	Timeline, Unique  bool
	Target, Successor string
}

type sparseCatalog map[string]SparseDescriptor

func (r *Root) SparseCatalog(ctx context.Context) (string, map[string]SparseDescriptor, error) {
	var edition string
	var catalog sparseCatalog
	err := r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		if err := tx.QueryRowContext(ctx, "SELECT catalog FROM sparse_clock").Scan(&edition); err != nil {
			return err
		}
		var err error
		catalog, err = readSparseCatalog(ctx, tx, "")
		return err
	})
	return edition, catalog, err
}

func readSparseCatalog(ctx context.Context, tx *sql.Tx, edition string) (sparseCatalog, error) {
	query := "SELECT body FROM sparse_catalog"
	var args []any
	if edition != "" {
		query = "SELECT d.body FROM sparse_descriptions d JOIN (SELECT id,max(version) version FROM sparse_descriptions WHERE version<=(SELECT version FROM sparse_editions WHERE id=?) GROUP BY id) USING(id,version)"
		args = append(args, edition)
	}
	rows, err := tx.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	catalog := sparseCatalog{}
	for rows.Next() {
		var body []byte
		var entry SparseDescriptor
		if err = rows.Scan(&body); err != nil {
			return nil, err
		}
		if err = json.Unmarshal(body, &entry); err != nil {
			return nil, err
		}
		catalog[entry.ID] = entry
	}
	return catalog, rows.Err()
}

func claimSparseID(ctx context.Context, tx *sql.Tx, id f.Identity) error {
	result, err := tx.ExecContext(ctx, "INSERT INTO sparse_ids VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING", id.ID, id.Kind, id.Source, id.Parent, id.CreatedBy)
	if err != nil {
		return err
	}
	n, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if n != 1 {
		return f.ErrReuse
	}
	return nil
}

func (c sparseCatalog) timeline(collection string) string {
	for id, d := range c {
		if d.Parent == collection && d.Timeline && !d.Retired {
			return id
		}
	}
	return ""
}

func (c sparseCatalog) validate(d SparseDescriptor, confirmed bool) error {
	prior, exists := c[d.ID]
	if !utf8.ValidString(d.Title) || strings.TrimSpace(d.Title) == "" || prior.Retired && !d.Retired {
		return f.ErrInvalid
	}
	for parent := d.Parent; parent != ""; parent = c[parent].Parent {
		if c[parent].Retired {
			return f.ErrDenied
		}
	}
	switch d.Kind {
	case f.Collection, f.Dataset, f.Option:
		if d.Definition != nil || d.Unique || d.Timeline || d.Target != "" || d.Successor != "" {
			return f.ErrInvalid
		}
		return nil
	case f.Field:
	default:
		return f.ErrInvalid
	}
	field := d.Definition
	if field == nil || field.ID != d.ID || field.Retired != d.Retired || field.Validate() != nil {
		return f.ErrInvalid
	}
	if field.Default != nil && (d.Unique || d.Timeline || d.Target != "") {
		return f.ErrInvalid
	}
	if d.Timeline {
		if axis := c.timeline(d.Parent); field.Kind != f.Instant || !d.Retired && axis != "" && axis != d.ID {
			return f.ErrInvalid
		}
	}
	if d.Unique && (field.Kind == f.Struct || field.Kind == f.Sequence || field.Kind == f.Set) {
		return f.ErrInvalid
	}
	if d.Target != "" {
		target := c[d.Target]
		if target.Kind != f.Collection || target.Parent != c[d.Parent].Parent || target.Retired || field.Kind != f.Reference && field.Kind != f.Sequence && field.Kind != f.Set {
			return f.ErrInvalid
		}
	}
	if d.Successor != "" {
		successor := c[d.Successor]
		if !exists || !d.Retired || successor.ID == d.ID || successor.Parent != d.Parent || successor.Kind != f.Field || successor.Retired || successor.Source != d.Source {
			return f.ErrInvalid
		}
		if err := field.Evolve(*successor.Definition, confirmed || prior.Successor == d.Successor); err != nil {
			return err
		}
	}
	if exists {
		if prior.Unique != d.Unique || prior.Timeline != d.Timeline || prior.Target != d.Target || prior.Successor != "" && prior.Successor != d.Successor {
			return f.ErrSuccessor
		}
		return prior.Definition.Evolve(*field, confirmed)
	}
	return nil
}

func (r *Root) DefineSparse(ctx context.Context, source f.SourceBinding, base string, confirmed bool, changes ...SparseDescriptor) (string, error) {
	if len(changes) == 0 {
		return "", f.ErrInvalid
	}
	edition, err := contract.NewID()
	if err != nil {
		return "", err
	}
	err = r.sparseTx(ctx, true, func(tx *sql.Tx) error {
		var version int64
		var current string
		if err := tx.QueryRowContext(ctx, "SELECT revision,catalog FROM sparse_clock").Scan(&version, &current); err != nil {
			return err
		}
		if base != current {
			return f.ErrConflict
		}
		catalog, err := readSparseCatalog(ctx, tx, "")
		if err != nil {
			return err
		}
		registry := f.Registry{}
		for id, d := range catalog {
			registry[id] = d.Identity
		}
		version++
		changed := map[string]bool{}
		for _, d := range changes {
			if changed[d.ID] {
				return f.ErrReuse
			}
			changed[d.ID] = true
			if err = source.Register(registry, d.Identity); err != nil {
				return err
			}
			if err = catalog.validate(d, confirmed); err != nil {
				return err
			}
			prior, exists := catalog[d.ID]
			if !exists {
				if err = claimSparseID(ctx, tx, d.Identity); err != nil {
					return err
				}
			} else if d.Kind == f.Field && sparseTypeChanged(prior, d) {
				if err = widenSparseField(ctx, tx, catalog, prior, d); err != nil {
					return err
				}
			}
			if prior.Timeline && !prior.Retired && d.Retired {
				if _, err = tx.ExecContext(ctx, "UPDATE sparse_records SET business_time='' WHERE collection=?", d.Parent); err != nil {
					return err
				}
			}
			body, err := json.Marshal(d)
			if err != nil {
				return err
			}
			if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_catalog VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body,version=excluded.version", d.ID, string(body), version); err != nil {
				return err
			}
			if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_descriptions VALUES(?,?,?)", d.ID, version, string(body)); err != nil {
				return err
			}
			catalog[d.ID] = d
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_editions VALUES(?,?)", edition, version); err != nil {
			return err
		}
		_, err = tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=?,catalog=?", version, edition)
		return err
	})
	if err != nil {
		return "", err
	}
	return edition, nil
}

func sparseTypeChanged(a, b SparseDescriptor) bool {
	return a.Definition.Kind != b.Definition.Kind || a.Definition.Measure != b.Definition.Measure
}

type SparseAccess struct {
	Subject, Dataset, Collection, Catalog string
	Channel                               f.Channel
	Declared, Granted                     f.Grants
}

type SparseView struct {
	root        *Root
	access      SparseAccess
	catalog     sparseCatalog
	permissions string
}

func (r *Root) SparseView(ctx context.Context, access SparseAccess) (*SparseView, error) {
	access.Declared = maps.Clone(access.Declared)
	access.Granted = maps.Clone(access.Granted)
	view := &SparseView{root: r, access: access}
	err := r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		var current string
		if err := tx.QueryRowContext(ctx, "SELECT catalog FROM sparse_clock").Scan(&current); err != nil {
			return err
		}
		edition := access.Catalog
		if edition == "" || edition == current {
			view.access.Catalog = current
			edition = ""
		}
		catalog, err := readSparseCatalog(ctx, tx, edition)
		if err != nil {
			return err
		}
		if catalog[access.Dataset].Kind != f.Dataset || catalog[access.Dataset].Retired || catalog[access.Collection].Kind != f.Collection || catalog[access.Collection].Parent != access.Dataset || catalog[access.Collection].Retired {
			return f.ErrDenied
		}
		view.catalog = catalog
		var permissions []string
		for id := range catalog {
			for _, purpose := range []f.Purpose{f.Read, f.Write} {
				if view.allowed(id, purpose) {
					permissions = append(permissions, string(purpose)+id)
				}
			}
		}
		slices.Sort(permissions)
		view.permissions = digest([]byte(strings.Join(permissions, "/")))
		return nil
	})
	if err != nil {
		return nil, err
	}
	return view, nil
}

func (v *SparseView) CatalogID() string { return v.access.Catalog }

func (v *SparseView) allowed(id string, purpose f.Purpose) bool {
	a := v.access
	d := v.catalog[id]
	if d.Kind != f.Field || d.Parent != a.Collection || d.Retired {
		return false
	}
	if purpose == f.Write && d.Source != v.catalog[a.Collection].Source && d.Source != a.Subject {
		return false
	}
	return (f.Scope{Subject: a.Subject, Dataset: a.Dataset, Field: id, Purpose: purpose, Channel: a.Channel}).Allowed(a.Declared, a.Granted)
}

func (v *SparseView) current(ctx context.Context, tx *sql.Tx) (sparseCatalog, int64, error) {
	var edition string
	var revision int64
	if err := tx.QueryRowContext(ctx, "SELECT catalog,revision FROM sparse_clock").Scan(&edition, &revision); err != nil {
		return nil, 0, err
	}
	if edition == v.access.Catalog {
		return v.catalog, revision, nil
	}
	catalog, err := readSparseCatalog(ctx, tx, "")
	if err != nil {
		return nil, 0, err
	}
	if catalog[v.access.Dataset].Retired || catalog[v.access.Collection].Retired {
		return nil, 0, f.ErrDenied
	}
	return catalog, revision, nil
}
