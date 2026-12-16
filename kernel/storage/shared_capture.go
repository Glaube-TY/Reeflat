package storage

import (
	"context"
	"database/sql"
	"errors"
	"sort"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type sharedRowAdapter struct {
	plan                        *RowPlan
	wireType, table, primaryKey string
	columns, ordered            []rowColumn
	selectByIDSQL, upsertSQL    string
}

type sharedLookupKey struct{}

func (adapter sharedRowAdapter) withLookup() sharedRowAdapter {
	columns := make([]string, len(adapter.columns))
	for i, column := range adapter.columns {
		columns[i] = quoteSQL(column.name)
	}
	if adapter.plan == nil {
		updates := make([]string, 0, len(columns))
		for i, name := range columns {
			if adapter.columns[i].name != adapter.primaryKey {
				updates = append(updates, name+"=excluded."+name)
			}
		}
		adapter.upsertSQL = "INSERT INTO " + quoteSQL(adapter.table) + "(" + strings.Join(columns, ",") + ") VALUES(" + strings.TrimSuffix(strings.Repeat("?,", len(columns)), ",") + ") ON CONFLICT(" + quoteSQL(adapter.primaryKey) + ") DO UPDATE SET " + strings.Join(updates, ",")
	}
	adapter.ordered = append([]rowColumn(nil), adapter.columns...)
	sort.Slice(adapter.ordered, func(i, j int) bool {
		return contract.CanonicalKeyLess(adapter.ordered[i].field, adapter.ordered[j].field)
	})
	adapter.selectByIDSQL = "SELECT " + strings.Join(columns, ",") + " FROM " + adapter.source() + " WHERE " + quoteSQL(adapter.primaryKey) + "=? LIMIT 1"
	return adapter
}

func platformSharedAdapters(definition *platformDefinition) ([]sharedRowAdapter, error) {
	byTable := make(map[string]sharedRowAdapter)
	for _, source := range definition.State.Adapters {
		wire, wireOK := source["wireType"].(string)
		table, tableOK := source["table"].(string)
		keys, keysOK := source["primaryKey"].([]any)
		columns, columnsOK := source["columns"].([]any)
		if !wireOK || !tableOK || !keysOK || !columnsOK || len(keys) != 1 || len(columns) == 0 {
			return nil, ErrIncompatible
		}
		primary, ok := keys[0].(string)
		if !ok {
			return nil, ErrIncompatible
		}
		adapter := sharedRowAdapter{wireType: wire, table: table, primaryKey: primary}
		fields, names := map[string]bool{}, map[string]bool{}
		for _, value := range columns {
			spec, ok := value.(map[string]any)
			if !ok {
				return nil, ErrIncompatible
			}
			name, nameOK := spec["name"].(string)
			field, fieldOK := spec["field"].(string)
			kind, kindOK := spec["type"].(string)
			nullable, nullableOK := spec["nullable"].(bool)
			blob, blobOK := spec["utf8Blob"].(bool)
			if !nameOK || !fieldOK || !kindOK || !nullableOK || !blobOK || fields[field] || names[name] {
				return nil, ErrIncompatible
			}
			switch kind {
			case "string", "int", "bool", "dateTime":
			default:
				return nil, ErrIncompatible
			}
			adapter.columns = append(adapter.columns, rowColumn{name, field, kind, nullable, blob})
			fields[field] = true
			names[name] = true
		}
		if !names[primary] || byTable[table].table != "" {
			return nil, ErrIncompatible
		}
		byTable[table] = adapter.withLookup()
	}
	result := make([]sharedRowAdapter, 0, len(byTable))
	for _, table := range definition.State.TableOrder {
		adapter, ok := byTable[table]
		if !ok {
			return nil, ErrIncompatible
		}
		result = append(result, adapter)
		delete(byTable, table)
	}
	if len(byTable) != 0 {
		return nil, ErrIncompatible
	}
	if definition.universal {
		for _, key := range definition.moduleKeys() {
			module := definition.modules[key]
			for _, kind := range module.order {
				result = append(result, module.rows[kind].adapter())
			}
		}
	}
	return result, nil
}
func captureSharedRows(ctx context.Context, db sqlQueryer, adapters []sharedRowAdapter) ([]contract.Mutation, error) {
	entries := make([]contract.Mutation, 0)
	for _, adapter := range adapters {
		rows, err := adapter.captureRows(ctx, db)
		if err != nil {
			return nil, err
		}
		for _, value := range rows {
			row := value.(map[string]any)
			mutation, err := adapter.mutation(row)
			if err != nil {
				return nil, err
			}
			entries = append(entries, mutation)
		}
	}
	sort.Slice(entries, func(i, j int) bool { return contract.MutationLess(entries[i], entries[j]) })
	return entries, nil
}

func (adapter sharedRowAdapter) captureRows(ctx context.Context, db sqlQueryer) ([]any, error) {
	names := make([]string, len(adapter.columns))
	for i, column := range adapter.columns {
		names[i] = quoteSQL(column.name)
	}
	return queryRows(ctx, db, "SELECT "+strings.Join(names, ",")+" FROM "+adapter.source()+" ORDER BY "+quoteSQL(adapter.primaryKey))
}

func (adapter sharedRowAdapter) mutation(row map[string]any) (contract.Mutation, error) {
	if len(adapter.ordered) == 0 || len(row) != len(adapter.ordered) {
		return contract.Mutation{}, ErrTypedRow
	}
	payload := make(contract.OrderedObject, len(adapter.ordered))
	for i, column := range adapter.ordered {
		raw, ok := row[column.name]
		value, err := column.encode(raw)
		if !ok || err != nil {
			return contract.Mutation{}, ErrTypedRow
		}
		payload[i].Key, payload[i].Value = column.field, value
	}
	id, ok := row[adapter.primaryKey].(string)
	if !ok {
		return contract.Mutation{}, ErrTypedRow
	}
	operation := "upsert"
	if row["deleted_at"] != nil {
		operation = "delete"
	}
	return contract.NewOrderedMutation(adapter.wireType, id, operation, payload)
}

// Decode the same declared columns used by capture; row and graph validators retain the storage constraints.
func (adapter sharedRowAdapter) decodeMutation(mutation contract.Mutation) (map[string]any, error) {
	if mutation.EntityType() != adapter.wireType {
		return nil, ErrTypedRow
	}
	payload := mutation.Payload()
	if len(payload) != len(adapter.columns) {
		return nil, ErrTypedRow
	}
	row := make(map[string]any, len(payload))
	for _, column := range adapter.columns {
		value, known := payload[column.field]
		if !known {
			return nil, ErrTypedRow
		}
		decoded, err := column.decode(value)
		if err != nil {
			return nil, err
		}
		row[column.name] = decoded
	}
	actual, err := adapter.mutation(row)
	if err != nil {
		return nil, err
	}
	first, err := contract.MutationFingerprint(actual)
	if err != nil {
		return nil, err
	}
	expected, err := contract.MutationFingerprint(mutation)
	if err != nil || first != expected {
		return nil, ErrTypedRow
	}
	return row, nil
}

func (r *Root) captureJournalRow(ctx context.Context, db sqlQueryer, wire, id string) (*contract.Mutation, error) {
	adapter, ok := r.sharedRows[wire]
	if !ok {
		return nil, ErrIncompatible
	}
	query := adapter.selectByIDSQL
	rows, err := queryRows(context.WithValue(ctx, sharedLookupKey{}, query), db, query, id)
	if err != nil || len(rows) == 0 {
		return nil, err
	}
	value, err := adapter.mutation(rows[0].(map[string]any))
	if err != nil {
		return nil, err
	}
	return &value, nil
}

// CaptureShared is trusted host authority; Root and complete-space snapshots never enter the plugin SDK.
func (r *Root) CaptureShared(ctx context.Context) (_ []contract.Mutation, resultErr error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		return nil, ErrForbidden
	}
	adapters, err := platformSharedAdapters(r.definition)
	if err != nil {
		return nil, err
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return nil, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(resultErr, err)
		}
	}()
	if err := r.guardState(ctx, tx); err != nil {
		return nil, err
	}
	if err := r.validateManagedGraph(tx); err != nil {
		return nil, err
	}
	entries, err := captureSharedRows(ctx, tx, adapters)
	if err != nil {
		return nil, err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return nil, err
	}
	return entries, nil
}
