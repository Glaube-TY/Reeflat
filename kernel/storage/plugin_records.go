package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"maps"
	"reflect"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func universalDefinition(plans []*ModulePlan) (*platformDefinition, error) {
	if len(plans) > 128 {
		return nil, ErrDeclaration
	}
	schema, err := platformSchema()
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
	return plan, nil
}

func mergeRecordPlan(stored, view *ModulePlan) (*ModulePlan, error) {
	if stored == nil {
		return view, nil
	}
	if view == nil && len(stored.canonical) == 0 {
		return stored, nil
	}
	if view == nil {
		return nil, contract.ErrUnsupportedDeclaration
	}
	if stored.schemaHash == view.schemaHash {
		return stored, nil
	}
	merged := map[string]storageType{}
	for key, row := range stored.rows {
		if row.open {
			if view.rows[key] != nil {
				return nil, contract.ErrUnsupportedDeclaration
			}
			continue
		}
		merged[key] = row.spec
	}
	for key, row := range view.rows {
		next := row.spec
		previous, found := merged[key]
		if !found {
			merged[key] = next
			continue
		}
		if previous.idKey != next.idKey || !reflect.DeepEqual(previous.reference, next.reference) || !reflect.DeepEqual(previous.unique, next.unique) || !reflect.DeepEqual(previous.activeUnique, next.activeUnique) {
			return nil, contract.ErrUnsupportedDeclaration
		}
		next.fields = maps.Clone(next.fields)
		for field, prior := range previous.fields {
			current, exists := next.fields[field]
			if !exists {
				if !prior.nullable {
					return nil, contract.ErrUnsupportedDeclaration
				}
				next.fields[field] = prior
				continue
			}
			if prior.kind != current.kind || prior.target != current.target || current.min > prior.min || current.max < prior.max || prior.nullable && !current.nullable {
				return nil, contract.ErrUnsupportedDeclaration
			}
		}
		for field, current := range next.fields {
			if _, exists := previous.fields[field]; !exists && !current.nullable {
				return nil, contract.ErrUnsupportedDeclaration
			}
		}
		merged[key] = next
	}
	values := make([]any, 0, len(merged))
	for _, item := range merged {
		values = append(values, item.value())
	}
	joined, err := collectionPlan(stored.key, values)
	if err != nil {
		return nil, err
	}
	for _, row := range stored.rows {
		if row.open {
			joined = includeOpenRow(joined, row)
		}
	}
	return joined, nil
}

func collectionPlan(key string, values []any) (*ModulePlan, error) {
	source, err := contract.CanonicalJSON(map[string]any{"format": 1, "types": values})
	if err != nil {
		return nil, err
	}
	return CompileModuleStorage(key, source)
}

func storeCollections(ctx context.Context, tx *sql.Tx, plan *ModulePlan) error {
	if err := declareRecordFields(ctx, tx, plan); err != nil {
		return err
	}
	for _, kind := range plan.order {
		var definition any = plan.rows[kind].spec.value()
		if plan.rows[kind].open {
			definition = map[string]any{"key": kind, "open": true}
		}
		value, err := contract.CanonicalJSON(definition)
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO record_collections VALUES(?,?,?,?,?) ON CONFLICT(plugin_key,type_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration<>excluded.declaration", plan.key, kind, recordSourceID(plan.key), recordCollectionID(plan.key, kind), string(value)); err != nil {
			return err
		}
	}
	return nil
}

func (r *Root) loadRecordContracts(db *sql.DB) error {
	rows, err := schemaRows(db, "SELECT plugin_key,type_key,declaration FROM record_collections ORDER BY plugin_key,type_key LIMIT 2049")
	if err != nil || len(rows) > 2048 {
		return errors.Join(ErrIncompatible, err)
	}
	groups := map[string][]any{}
	var open []*RowPlan
	for _, value := range rows {
		row := value.(map[string]any)
		key := row["plugin_key"].(string)
		var declaration map[string]any
		if contract.Decode([]byte(row["declaration"].(string)), &declaration) != nil || declaration["key"] != row["type_key"] {
			return ErrIncompatible
		}
		if declaration["open"] == true {
			p := openRow(key, row["type_key"].(string))
			if p == nil {
				return ErrIncompatible
			}
			open = append(open, p)
			continue
		}
		groups[key] = append(groups[key], declaration)
	}
	if len(groups) > 128 {
		return ErrIncompatible
	}
	plans := map[string]*ModulePlan{}
	for key, values := range groups {
		plan, err := collectionPlan(key, values)
		if err != nil {
			return err
		}
		if view := r.definition.modules[key]; view != nil {
			if _, err = mergeRecordPlan(plan, view); err != nil {
				return errors.Join(ErrIncompatible, err)
			}
		}
		plans[key] = plan
	}
	for _, p := range open {
		plans[p.module] = includeOpenRow(plans[p.module], p)
	}
	r.definition.modules = plans
	return r.useSchema(r.definition)
}

func (r *Root) registerRecordPlan(plan *ModulePlan) {
	r.definition.modules[plan.key] = plan
	for _, row := range plan.rows {
		r.sharedRows[row.WireType()] = row.adapter()
	}
}

func (r *Root) bindRecordPlan(ctx context.Context, declaration *contract.PluginDeclaration, commitVersion func(stateWriter) error) error {
	stored := r.definition.modules[declaration.Key]
	if declaration.StorageJSON() == nil {
		return commitVersion(r.db["state"])
	}
	if stored == nil && len(r.definition.modules) >= 128 {
		return ErrDeclaration
	}
	plan, err := compilePluginStorage(declaration)
	if err != nil {
		return err
	}
	plan, err = mergeRecordPlan(stored, plan)
	if err != nil {
		return err
	}
	if stored != nil && stored.schemaHash == plan.schemaHash {
		return commitVersion(r.db["state"])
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
	if err = storeCollections(ctx, tx, plan); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO domain_query_states VALUES(?,?,0) ON CONFLICT(domain_key) DO UPDATE SET context_epoch=excluded.context_epoch,revision=0", plan.key, epoch); err != nil {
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
	if p.open {
		return "(SELECT r.entity_id,r.revision,r.created_at,r.updated_at,r.deleted_at,CAST(" + openValuesSQL + " AS BLOB) AS values_json FROM sparse_records r JOIN record_collections c ON c.collection=r.collection AND json_extract(c.declaration,'$.open')=1 WHERE r.collection=\x27" + p.collectionID() + "\x27)"
	}
	projection := []string{"entity_id AS " + quoteSQL(sqlField(p.spec.idKey)), "revision", "created_at", "updated_at", "deleted_at"}
	for _, column := range p.columns[5:] {
		path := "$.\"" + p.fieldID(column.field) + "\".Value."
		expression := "json_extract(payload,'" + path + "Scalar')"
		kind := "json_extract(payload,'" + path + "Kind')"
		switch column.kind {
		case "int":
			expression = "CAST(" + expression + " AS INTEGER)"
		case "bool":
			expression = "(" + expression + "='true')"
		case "dateTime":
			expression = "unixepoch(json_extract(payload,'" + path + "Time.UTC'))"
		}
		expression = "CASE WHEN " + kind + "<>'null' THEN " + expression + " END"
		if column.blob {
			expression = "CAST(" + expression + " AS BLOB)"
		}
		projection = append(projection, expression+" AS "+quoteSQL(column.name))
	}
	return "(SELECT " + strings.Join(projection, ",") + " FROM plugin_records WHERE plugin_key='" + p.module + "' AND type_key='" + p.spec.key + "')"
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
	err := p.saveRecord(ctx, tx, row, prior)
	if err != nil {
		return err
	}
	if p.spec.key == attachmentCollection {
		direct, ok := tx.(*sql.Tx)
		if !ok {
			return ErrIncompatible
		}
		if err = p.storeAttachment(ctx, direct, row, prior); err != nil {
			return err
		}
	}
	id := row[sqlField(p.spec.idKey)]
	if prior != nil {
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
				payload, err := p.recordPayload(row, payloads[id])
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
