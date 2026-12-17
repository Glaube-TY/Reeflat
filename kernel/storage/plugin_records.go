package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"strings"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
	"github.com/ncruces/go-sqlite3/ext/fts5"
)

const bindingDDL = `CREATE TABLE store_generation (
 role TEXT PRIMARY KEY NOT NULL CHECK(role IN ('core','state','runtime','index')),
 space_id TEXT NOT NULL, device_id TEXT NOT NULL, generation TEXT NOT NULL,
 store_group_id TEXT NOT NULL, core_id TEXT NOT NULL, state_id TEXT NOT NULL,
 committed INTEGER NOT NULL CHECK(committed IN (0,1))
) STRICT`

var recordDDL = []string{
	`CREATE TABLE plugin_contracts (
 plugin_key TEXT PRIMARY KEY NOT NULL, declaration TEXT NOT NULL CHECK(json_valid(declaration))
 ) STRICT`,
	`CREATE TABLE plugin_metadata (
 plugin_key TEXT NOT NULL, setting_key TEXT NOT NULL, value TEXT NOT NULL,
 PRIMARY KEY(plugin_key,setting_key)
 ) STRICT`,
	`CREATE TABLE plugin_records (
 entity_id TEXT PRIMARY KEY NOT NULL REFERENCES entity_ownerships(entity_id) DEFERRABLE INITIALLY DEFERRED,
 plugin_key TEXT NOT NULL REFERENCES plugin_contracts(plugin_key),
 type_key TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL CHECK(updated_at>=created_at),
 deleted_at INTEGER CHECK(deleted_at IS NULL OR deleted_at BETWEEN created_at AND updated_at),
 payload TEXT NOT NULL CHECK(json_valid(payload) AND json_type(payload)='object'),
 UNIQUE(plugin_key,type_key,entity_id)
 ) STRICT`,
	`CREATE TRIGGER record_owner_immutable BEFORE UPDATE ON plugin_records
 WHEN NEW.entity_id<>OLD.entity_id OR NEW.plugin_key<>OLD.plugin_key OR NEW.type_key<>OLD.type_key OR NEW.created_at<>OLD.created_at
 BEGIN SELECT RAISE(ABORT,'Record identity is immutable'); END`,
	`CREATE TABLE plugin_unique_keys (
 plugin_key TEXT NOT NULL, type_key TEXT NOT NULL, entity_id TEXT NOT NULL,
 key_index INTEGER NOT NULL, key_value TEXT NOT NULL,
 PRIMARY KEY(plugin_key,type_key,key_index,key_value),
 UNIQUE(entity_id,key_index),
 FOREIGN KEY(plugin_key,type_key,entity_id) REFERENCES plugin_records(plugin_key,type_key,entity_id)
 ) STRICT`,
	`CREATE TABLE plugin_record_references (
 plugin_key TEXT NOT NULL, type_key TEXT NOT NULL, entity_id TEXT NOT NULL, field_key TEXT NOT NULL,
 target_type TEXT NOT NULL, target_id TEXT NOT NULL,
 PRIMARY KEY(entity_id,field_key),
 FOREIGN KEY(plugin_key,type_key,entity_id) REFERENCES plugin_records(plugin_key,type_key,entity_id),
 FOREIGN KEY(plugin_key,target_type,target_id) REFERENCES plugin_records(plugin_key,type_key,entity_id) DEFERRABLE INITIALLY DEFERRED
 ) STRICT`,
}

var universalSchema = sync.OnceValues(func() (*platformDefinition, error) {
	return buildUniversalSchema(nil)
})

func buildUniversalSchema(extra map[string][]string) (*platformDefinition, error) {
	base, err := platformSchema()
	if err != nil {
		return nil, err
	}
	schema := *base
	schema.Stores = make(map[string]*platformStore)
	for _, name := range databaseNames {
		statements := append([]string{}, base.Stores[name].Statements...)
		statements = append(statements, bindingDDL)
		if name == "state" {
			statements = append(statements, recordDDL...)
		}
		statements = append(statements, extra[name]...)
		db, err := driver.Open(":memory:", fts5.Register)
		if err != nil {
			return nil, err
		}
		db.SetMaxOpenConns(1)
		for _, statement := range statements {
			if _, err = db.Exec(statement); err != nil {
				return nil, errors.Join(err, db.Close())
			}
		}
		canonical, err := schemaDescription(db)
		if err = errors.Join(err, db.Close()); err != nil {
			return nil, err
		}
		schema.Stores[name] = &platformStore{Statements: statements, canonical: canonical}
	}
	schema.State.Fingerprint = digest(schema.Stores["state"].canonical)
	schema.universal = true
	return &schema, nil
}

func universalDefinition(plans []*ModulePlan) (*platformDefinition, error) {
	schema, err := universalSchema()
	if err != nil {
		return nil, err
	}
	definition := *schema
	definition.modules = map[string]*ModulePlan{}
	for _, plan := range plans {
		if plan == nil || definition.modules[plan.key] != nil {
			return nil, ErrDeclaration
		}
		logical, err := logicalPlan(plan.key, plan.canonical)
		if err != nil {
			return nil, err
		}
		definition.modules[plan.key] = logical
	}
	return &definition, nil
}

func logicalPlan(key string, declaration []byte) (*ModulePlan, error) {
	plan, err := CompileModuleStorage(key, declaration)
	if err != nil || !bytes.Equal(plan.canonical, declaration) {
		return nil, ErrDeclaration
	}
	for _, row := range plan.rows {
		row.generic = true
	}
	plan.statements = nil
	return plan, nil
}

func (r *Root) loadRecordContracts(db *sql.DB) error {
	rows, err := schemaRows(db, "SELECT plugin_key,declaration FROM plugin_contracts")
	if err != nil || len(rows) > 128 {
		return errors.Join(ErrIncompatible, err)
	}
	if len(r.definition.modules) > 0 && len(rows) != len(r.definition.modules) {
		return ErrIncompatible
	}
	for _, value := range rows {
		item := value.(map[string]any)
		key := item["plugin_key"].(string)
		source := item["declaration"].(string)
		if present := r.definition.modules[key]; present != nil {
			if string(present.canonical) != source {
				return ErrIncompatible
			}
			continue
		}
		plan, err := logicalPlan(key, []byte(source))
		if err != nil {
			return err
		}
		r.registerRecordPlan(plan)
	}
	return nil
}

func (r *Root) registerRecordPlan(plan *ModulePlan) {
	r.definition.modules[plan.key] = plan
	for _, row := range plan.rows {
		r.sharedRows[row.WireType()] = row.adapter()
	}
}

func (r *Root) bindRecordPlan(ctx context.Context, declaration *contract.PluginDeclaration, commitVersion func(stateWriter) error) error {
	if declaration.StorageJSON() == nil || r.definition.modules[declaration.Key] != nil {
		return commitVersion(r.db["state"])
	}
	if len(r.definition.modules) >= 128 {
		return ErrDeclaration
	}
	plan, err := compilePluginStorage(declaration)
	if err != nil {
		return err
	}
	plan, err = logicalPlan(plan.key, plan.canonical)
	if err != nil {
		return err
	}
	session := Session{owner: plan.key}
	for kind := range plan.rows {
		var fileBacked bool
		if err := r.db["state"].QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM managed_files WHERE module_key='platform' AND instr(logical_path,?)=1)", session.flexibleTypePrefix(kind)).Scan(&fileBacked); err != nil {
			return err
		}
		if fileBacked {
			return commitVersion(r.db["state"])
		}
	}
	epoch, err := contract.NewID()
	if err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO plugin_contracts VALUES(?,?)", plan.key, string(plan.canonical)); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO domain_query_states VALUES(?,?,0)", plan.key, epoch); err != nil {
		return err
	}
	if err = commitVersion(tx); err != nil {
		return err
	}
	if err = tx.Commit(); err != nil {
		return err
	}
	r.registerRecordPlan(plan)
	return nil
}

func (p *RowPlan) adapter() sharedRowAdapter {
	return sharedRowAdapter{wireType: p.WireType(), table: "plugin_records", primaryKey: sqlField(p.spec.idKey), columns: p.columns, plan: p}.withLookup()
}

func (a sharedRowAdapter) source() string {
	if a.plan != nil {
		return a.plan.source()
	}
	return quoteSQL(a.table)
}

func (p *RowPlan) source() string {
	if !p.generic {
		return quoteSQL(p.table)
	}
	projection := []string{"entity_id AS " + quoteSQL(sqlField(p.spec.idKey)), "revision", "created_at", "updated_at", "deleted_at"}
	for _, column := range p.columns[5:] {
		expression := "json_extract(payload,'$.\"" + column.name + "\"')"
		if column.blob {
			expression = "CAST(" + expression + " AS BLOB)"
		}
		projection = append(projection, expression+" AS "+quoteSQL(column.name))
	}
	return "(SELECT " + strings.Join(projection, ",") + " FROM plugin_records WHERE plugin_key='" + p.module + "' AND type_key='" + p.spec.key + "')"
}

func (p *RowPlan) encodedFields(row map[string]any) (string, error) {
	if _, err := p.EncodeRow(row); err != nil {
		return "", err
	}
	fields := make(map[string]any, len(p.spec.fields))
	for _, column := range p.columns[5:] {
		value := row[column.name]
		if binary, ok := value.([]byte); ok {
			value = string(binary)
		}
		fields[column.name] = value
	}
	encoded, err := contract.CanonicalJSON(fields)
	return string(encoded), err
}

func (p *RowPlan) referenceTarget(field string) string {
	if p.spec.reference != nil && field == "targetId" {
		return p.spec.reference.target
	}
	return p.spec.fields[field].target
}

func (p *RowPlan) constraints(row map[string]any) (map[int]string, map[string]string, error) {
	keys := map[int]string{}
	targets := map[string]string{}
	for field := range p.spec.fields {
		if target, ok := row[sqlField(field)].(string); ok && p.referenceTarget(field) != "" {
			targets[field] = target
		}
	}
	sets := append([][]string{}, p.spec.unique...)
	if row["deleted_at"] == nil {
		sets = append(sets, p.spec.activeUnique...)
	}
	for index, fields := range sets {
		var values []any
		for _, field := range fields {
			value := row[sqlField(field)]
			if value == nil {
				break
			}
			if raw, ok := value.([]byte); ok {
				value = string(raw)
			}
			values = append(values, value)
		}
		if len(values) != len(fields) {
			continue
		}
		encoded, err := contract.CanonicalJSON(values)
		if err != nil {
			return nil, nil, err
		}
		keys[index] = string(encoded)
	}
	return keys, targets, nil
}

func (p *RowPlan) save(ctx context.Context, tx stateWriter, row map[string]any, prior any) error {
	payload, err := p.encodedFields(row)
	if err != nil {
		return err
	}
	id := row[sqlField(p.spec.idKey)]
	if prior == nil {
		_, err = tx.ExecContext(ctx, `INSERT INTO plugin_records(entity_id,plugin_key,type_key,revision,created_at,updated_at,deleted_at,payload) VALUES(?,?,?,?,?,?,?,?)`, id, p.module, p.spec.key, row["revision"], row["created_at"], row["updated_at"], row["deleted_at"], payload)
		if err != nil {
			return dataConstraint(err)
		}
	} else {
		result, err := tx.ExecContext(ctx, `UPDATE plugin_records SET revision=?,updated_at=?,deleted_at=?,payload=? WHERE entity_id=? AND plugin_key=? AND type_key=? AND revision=? AND created_at=?`, row["revision"], row["updated_at"], row["deleted_at"], payload, id, p.module, p.spec.key, prior, row["created_at"])
		if err != nil {
			return dataConstraint(err)
		}
		if count, err := result.RowsAffected(); err != nil || count != 1 {
			return errors.Join(ErrConflict, err)
		}
		if _, err = tx.ExecContext(ctx, "DELETE FROM plugin_unique_keys WHERE entity_id=?", id); err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "DELETE FROM plugin_record_references WHERE entity_id=?", id); err != nil {
			return err
		}
	}
	keys, targets, err := p.constraints(row)
	if err != nil {
		return err
	}
	for key, value := range keys {
		if _, err := tx.ExecContext(ctx, "INSERT INTO plugin_unique_keys VALUES(?,?,?,?,?)", p.module, p.spec.key, id, key, value); err != nil {
			return dataConstraint(err)
		}
	}
	for field, target := range targets {
		if _, err := tx.ExecContext(ctx, "INSERT INTO plugin_record_references VALUES(?,?,?,?,?,?)", p.module, p.spec.key, id, field, p.referenceTarget(field), target); err != nil {
			return err
		}
	}
	return nil
}

func (r *Root) verifyRecordConstraints(db sqlQueryer) error {
	stored, err := schemaRows(db, "SELECT entity_id,payload,plugin_key,type_key FROM plugin_records")
	if err != nil {
		return err
	}
	unique, err := schemaRows(db, "SELECT entity_id,key_index,key_value FROM plugin_unique_keys")
	if err != nil {
		return err
	}
	links, err := schemaRows(db, "SELECT entity_id,field_key,target_type,target_id FROM plugin_record_references")
	if err != nil {
		return err
	}
	type uniqueKey struct {
		id    string
		index int
	}
	type linkKey struct{ id, field string }
	values := make(map[uniqueKey]string, len(unique))
	targets := make(map[linkKey][2]string, len(links))
	payloads := make(map[string]string, len(stored))
	for _, item := range stored {
		row := item.(map[string]any)
		plan := r.definition.modules[row["plugin_key"].(string)]
		if plan == nil || plan.rows[row["type_key"].(string)] == nil {
			return ErrIncompatible
		}
		payloads[row["entity_id"].(string)] = row["payload"].(string)
	}
	for _, item := range unique {
		row := item.(map[string]any)
		values[uniqueKey{row["entity_id"].(string), int(row["key_index"].(int64))}] = row["key_value"].(string)
	}
	for _, item := range links {
		row := item.(map[string]any)
		targets[linkKey{row["entity_id"].(string), row["field_key"].(string)}] = [2]string{row["target_type"].(string), row["target_id"].(string)}
	}
	for _, plan := range r.definition.modules {
		for _, p := range plan.rows {
			records, err := schemaRows(db, "SELECT * FROM "+p.source())
			if err != nil {
				return err
			}
			for _, item := range records {
				row := item.(map[string]any)
				id := row[sqlField(p.spec.idKey)].(string)
				payload, err := p.encodedFields(row)
				if err != nil || payloads[id] != payload {
					return errors.Join(ErrIncompatible, err)
				}
				delete(payloads, id)
				keys, edges, err := p.constraints(row)
				if err != nil {
					return err
				}
				for index, value := range keys {
					k := uniqueKey{id, index}
					if values[k] != value {
						return ErrIncompatible
					}
					delete(values, k)
				}
				for field, target := range edges {
					k := linkKey{id, field}
					if targets[k] != [2]string{p.referenceTarget(field), target} {
						return ErrIncompatible
					}
					delete(targets, k)
				}
			}
		}
	}
	if len(values)+len(targets)+len(payloads) != 0 {
		return ErrIncompatible
	}
	return nil
}
