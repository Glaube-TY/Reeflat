package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"regexp"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var sqlIdentifier = regexp.MustCompile("^[a-z_][a-z0-9_]*$")

// schemaDescription matches the original Shape contract, including constraints and index order.
func schemaDescription(db *sql.DB) ([]byte, error) {
	master, err := schemaRows(db, "SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT GLOB 'sqlite_*' ORDER BY type,name")
	if err != nil {
		return nil, err
	}
	tables := make(map[string]any)
	for _, value := range master {
		row := value.(map[string]any)
		if row["type"] != "table" {
			continue
		}
		name, ok := row["name"].(string)
		if !ok || !sqlIdentifier.MatchString(name) {
			return nil, ErrIncompatible
		}
		columns, err := schemaRows(db, "PRAGMA table_info(\""+name+"\")")
		if err != nil {
			return nil, err
		}
		foreignKeys, err := schemaRows(db, "PRAGMA foreign_key_list(\""+name+"\")")
		if err != nil {
			return nil, err
		}
		indexes, err := schemaRows(db, "PRAGMA index_list(\""+name+"\")")
		if err != nil {
			return nil, err
		}
		for _, value := range indexes {
			index := value.(map[string]any)
			indexName, ok := index["name"].(string)
			if !ok || !sqlIdentifier.MatchString(indexName) {
				return nil, ErrIncompatible
			}
			index["columns"], err = schemaRows(db, "PRAGMA index_xinfo(\""+indexName+"\")")
			if err != nil {
				return nil, err
			}
		}
		tables[name] = map[string]any{"columns": columns, "foreignKeys": foreignKeys, "indexes": indexes}
	}
	return contract.CanonicalJSON(map[string]any{"master": master, "tables": tables})
}

type sqlQueryer interface {
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
}

type stateReader interface {
	sqlQueryer
	QueryRowContext(context.Context, string, ...any) *sql.Row
}

func schemaRows(db sqlQueryer, query string) ([]any, error) {
	return queryRows(context.Background(), db, query)
}

func queryRows(ctx context.Context, db sqlQueryer, query string, arguments ...any) ([]any, error) {
	rows, err := db.QueryContext(ctx, query, arguments...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	names, err := rows.Columns()
	if err != nil {
		return nil, err
	}
	result := make([]any, 0)
	for rows.Next() {
		values, pointers := make([]any, len(names)), make([]any, len(names))
		for i := range pointers {
			pointers[i] = &values[i]
		}
		if err := rows.Scan(pointers...); err != nil {
			return nil, err
		}
		row := make(map[string]any, len(names))
		for i, name := range names {
			row[name] = values[i]
		}
		result = append(result, row)
	}
	return result, rows.Err()
}

func shapeFingerprint(description []byte, contracts map[string]any) (string, error) {
	return canonicalHash(map[string]any{"ddl": string(description), "contracts": contracts})
}

func canonicalHash(value any) (string, error) {
	encoded, err := contract.CanonicalJSON(value)
	if err != nil {
		return "", err
	}
	hash := sha256.Sum256(encoded)
	return hex.EncodeToString(hash[:]), nil
}

const sparseFeature = syncv1.SparseFeature

type storeFeatures = syncv1.RequiredFeatures

const sparseFeatures = syncv1.CurrentFeatures

func (r *Root) sparseTx(ctx context.Context, write bool, run func(*sql.Tx) error) error {
	return r.sparseTransaction(ctx, write, false, run)
}
func (r *Root) sparseTransaction(ctx context.Context, write, replica bool, run func(*sql.Tx) error) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if write {
		if contract.IsReadOnly(ctx) {
			return ErrForbidden
		}
		if err := r.beginSharedWrite(ctx); err != nil {
			return err
		}
		defer r.sharedWrites.Unlock()
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() || r.generation == nil || !r.generation.Features.Sparse() {
		return ErrForbidden
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: !write})
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	if write && !replica {
		var bound bool
		if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sparse_replica)").Scan(&bound); err != nil {
			return err
		}
		if bound {
			return ErrForbidden
		}
	}
	if err = run(tx); err != nil {
		return err
	}
	if !write {
		return nil
	}
	return r.commitSharedState(tx)
}
