package storage

import (
	"context"
	"database/sql"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
)

const flexibleOwnedRecords = "SELECT f.file_id,f.revision,f.created_at,f.updated_at,f.deleted_at,o.object_id,o.content_hash,o.size " +
	"FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o ON o.object_id=v.object_id " +
	"WHERE f.module_key='platform' AND " + managedFileLogicalPath + ">=?1 AND " + managedFileLogicalPath + "<?2 " +
	"AND f.logical_path=?1||f.file_id||'.json' AND (f.deleted_at IS NOT NULL)=?3"

// shortcut: retain three collections of up to 8192 records and 4 MiB of source each; revisit the budget with larger real spaces.
const flexibleIndexCollections = 3
const flexibleIndexRecords = 8192
const flexibleIndexSourceBytes = 4 * 1024 * 1024

type flexibleRecordIndex struct {
	scopes   map[string]flexibleIndexProjection
	clock    uint64
	building bool
}

type flexibleIndexProjection struct {
	db    *sql.DB
	state journalValidation
	used  uint64
}

type flexibleIndexHead struct {
	id                         string
	revision, created, updated int64
	deleted                    sql.NullInt64
	object, hash               string
	size                       int64
}

func newFlexibleRecordIndex(ctx context.Context) (*sql.DB, error) {
	db, err := driver.Open(":memory:")
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(1)
	for _, statement := range []string{
		"PRAGMA temp_store=MEMORY",
		"PRAGMA foreign_keys=ON",
		"PRAGMA max_page_count=12288",
		"CREATE TABLE record_heads(scope TEXT NOT NULL,file_id TEXT NOT NULL,revision INTEGER NOT NULL,created_at INTEGER NOT NULL," +
			"updated_at INTEGER NOT NULL,deleted_at INTEGER,object_id TEXT NOT NULL,content_hash TEXT NOT NULL,size INTEGER NOT NULL," +
			"PRIMARY KEY(scope,file_id)) WITHOUT ROWID",
		"CREATE TABLE record_fields(scope TEXT NOT NULL,file_id TEXT NOT NULL,field TEXT NOT NULL,kind TEXT NOT NULL,scalar," +
			"PRIMARY KEY(scope,file_id,field),FOREIGN KEY(scope,file_id) REFERENCES record_heads(scope,file_id) ON DELETE CASCADE) WITHOUT ROWID",
		"CREATE INDEX record_fields_lookup ON record_fields(scope,field,kind,scalar,file_id)",
	} {
		if _, err := db.ExecContext(ctx, statement); err != nil {
			return nil, errors.Join(err, db.Close())
		}
	}
	return db, nil
}

func readFlexibleIndexHeads(ctx context.Context, db *sql.DB, statement string, args ...any) (map[string]flexibleIndexHead, error) {
	rows, err := db.QueryContext(ctx, statement, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := map[string]flexibleIndexHead{}
	var size int64
	for rows.Next() {
		var head flexibleIndexHead
		if err := rows.Scan(&head.id, &head.revision, &head.created, &head.updated, &head.deleted, &head.object, &head.hash, &head.size); err != nil {
			return nil, err
		}
		if !contract.IsID(head.id) || !contract.IsID(head.object) || !bareHashPattern.MatchString(head.hash) ||
			head.size < 1 || head.size > maxFlexibleDocumentBytes || head.revision < 1 || head.revision > maxSafeInteger {
			return nil, ErrIncompatible
		}
		size += head.size
		if len(result) >= flexibleIndexRecords || size > flexibleIndexSourceBytes {
			return nil, nil
		}
		result[head.id] = head
	}
	return result, rows.Err()
}

func (r *Root) indexFlexibleRecords(ctx context.Context, scope string, args []any, build bool) (*sql.DB, error) {
	if r.flexibleIndex == nil {
		if !build {
			return nil, nil
		}
		r.flexibleIndex = &flexibleRecordIndex{scopes: map[string]flexibleIndexProjection{}}
	}
	idx := r.flexibleIndex
	proof, err := r.journalValidationState(ctx, r.db["state"])
	if err != nil {
		return nil, err
	}
	cached, found := idx.scopes[scope]
	if found && cached.state == proof {
		idx.clock++
		cached.used = idx.clock
		idx.scopes[scope] = cached
		return cached.db, nil
	}
	if build && !idx.building && !r.closed.Load() {
		parent, done := r.UpdateGate.Enter(context.Background(), true)
		if done == nil {
			return nil, nil
		}
		ctx, cancel := context.WithTimeout(parent, 30*time.Second)
		r.cancelIndex = cancel
		r.indexWorkers.Add(1)
		idx.building = true
		delete(idx.scopes, scope)
		arguments := slices.Clone(args)
		go func(generation uint64) {
			defer r.indexWorkers.Done()
			defer done()
			defer cancel()
			r.rebuildFlexibleIndex(ctx, scope, arguments, proof, generation, cached.db)
		}(r.stateGeneration)
	}
	return nil, nil
}

func (r *Root) rebuildFlexibleIndex(ctx context.Context, scope string, args []any, proof journalValidation, generation uint64, db *sql.DB) {
	db, err := r.refreshFlexibleIndex(ctx, scope, args, proof, generation, db)
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		if db != nil {
			_ = db.Close()
		}
		return
	}
	idx := r.flexibleIndex
	idx.building = false
	current, proofErr := r.journalValidationState(ctx, r.db["state"])
	if err != nil || proofErr != nil || current != proof || generation != r.stateGeneration {
		if db != nil {
			_ = db.Close()
			db = nil
		}
		if proofErr != nil || current != proof || generation != r.stateGeneration {
			return
		}
	}
	if len(idx.scopes) >= flexibleIndexCollections {
		oldest := ""
		for key, entry := range idx.scopes {
			if oldest == "" || entry.used < idx.scopes[oldest].used {
				oldest = key
			}
		}
		if old := idx.scopes[oldest].db; old != nil {
			_ = old.Close()
		}
		delete(idx.scopes, oldest)
	}
	idx.clock++
	idx.scopes[scope] = flexibleIndexProjection{db, proof, idx.clock}
}

func (r *Root) refreshFlexibleIndex(ctx context.Context, scope string, args []any, proof journalValidation, generation uint64, db *sql.DB) (*sql.DB, error) {
	r.mu.Lock()
	if r.RequireRuntime() != nil || generation != r.stateGeneration {
		r.mu.Unlock()
		return db, ErrConflict
	}
	current, err := r.journalValidationState(ctx, r.db["state"])
	if err != nil || current != proof {
		r.mu.Unlock()
		return db, errors.Join(ErrConflict, err)
	}
	heads, err := readFlexibleIndexHeads(ctx, r.db["state"], flexibleOwnedRecords, args...)
	r.mu.Unlock()
	if err != nil || heads == nil {
		return db, errors.Join(ErrBodyTooLarge, err)
	}
	if db == nil {
		db, err = newFlexibleRecordIndex(ctx)
		if err != nil {
			return nil, err
		}
	}
	return db, updateFlexibleIndex(ctx, db, scope, heads, func(head flexibleIndexHead) ([]byte, error) {
		r.mu.Lock()
		if ctx.Err() != nil || r.RequireRuntime() != nil || generation != r.stateGeneration {
			r.mu.Unlock()
			return nil, ErrConflict
		}
		body, err := r.flexibleRecordBytes(head.object, head.hash, head.size)
		r.mu.Unlock()
		if err != nil {
			return nil, err
		}
		document, err := decodeFlexibleRecord(body)
		if err != nil {
			return nil, err
		}
		return contract.CanonicalJSON(document.Values)
	})
}

func updateFlexibleIndex(ctx context.Context, db *sql.DB, scope string, heads map[string]flexibleIndexHead, payload func(flexibleIndexHead) ([]byte, error)) error {
	previous, err := readFlexibleIndexHeads(ctx, db,
		"SELECT file_id,revision,created_at,updated_at,deleted_at,object_id,content_hash,size FROM record_heads WHERE scope=?", scope)
	if err != nil {
		return err
	}
	if previous == nil {
		return ErrIncompatible
	}
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for id := range previous {
		if _, ok := heads[id]; !ok {
			if _, err := tx.ExecContext(ctx, "DELETE FROM record_heads WHERE scope=? AND file_id=?", scope, id); err != nil {
				return err
			}
		}
	}
	for id, head := range heads {
		old, exists := previous[id]
		if exists && old == head {
			continue
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO record_heads VALUES(?,?,?,?,?,?,?,?,?) "+
			"ON CONFLICT(scope,file_id) DO UPDATE SET revision=excluded.revision,created_at=excluded.created_at,"+
			"updated_at=excluded.updated_at,deleted_at=excluded.deleted_at,object_id=excluded.object_id,content_hash=excluded.content_hash,size=excluded.size",
			scope, head.id, head.revision, head.created, head.updated, head.deleted, head.object, head.hash, head.size); err != nil {
			return err
		}
		if exists && old.object == head.object && old.hash == head.hash && old.size == head.size {
			continue
		}
		body, err := payload(head)
		if err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM record_fields WHERE scope=? AND file_id=?", scope, id); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO record_fields SELECT ?,?,key,"+
			"CASE type WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number' ELSE type END,"+
			"CASE WHEN type IN ('array','object') THEN NULL ELSE value END FROM json_each(?)", scope, id, string(body)); err != nil {
			return err
		}
	}
	return tx.Commit()
}

func (q *flexibleRecordQuery) indexedFilter(filter RecordFilter, encoded string) (string, error) {
	source := "SELECT file_id FROM record_fields WHERE scope=?1 AND field=" + q.bind(filter.Field)
	if encoded == "null" {
		switch filter.Op {
		case "eq":
			return "file_id NOT IN (" + source + " AND kind<>'null')", nil
		case "ne":
			return "file_id IN (" + source + " AND kind<>'null')", nil
		default:
			return "", errors.New("invalid_argument")
		}
	}
	arg := q.bind(encoded)
	bound := "json_extract(" + arg + ",'$')"
	wanted := "CASE json_type(" + arg + ") WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number' ELSE json_type(" + arg + ") END"
	source += " AND kind=" + wanted
	switch filter.Op {
	case "eq":
		return "file_id IN (" + source + " AND scalar IS " + bound + ")", nil
	case "ne":
		return "file_id NOT IN (" + source + " AND scalar IS " + bound + ")", nil
	case "contains":
		if _, ok := filter.Value.(string); ok {
			return "file_id IN (" + source + " AND instr(lower(scalar),lower(" + bound + "))>0)", nil
		}
	case "gt", "gte", "lt", "lte":
		if encoded[0] != 't' && encoded[0] != 'f' {
			op := map[string]string{"gt": ">", "gte": ">=", "lt": "<", "lte": "<="}[filter.Op]
			return "file_id IN (" + source + " AND scalar" + op + bound + ")", nil
		}
	}
	return "", errors.New("invalid_argument")
}
