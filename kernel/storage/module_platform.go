package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"slices"
	"sort"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
)

// modulePlatform composes approved declarations in a pristine database, never the Root being admitted.
func modulePlatform(plans []*ModulePlan) (_ *platformDefinition, resultErr error) {
	base, err := platformSchema()
	if err != nil || len(plans) == 0 {
		return base, err
	}
	if len(plans) > 128 {
		return nil, ErrDeclaration
	}
	encodedBase, err := json.Marshal(base)
	if err != nil {
		return nil, err
	}
	var definition platformDefinition
	if err := contract.Decode(encodedBase, &definition); err != nil {
		return nil, err
	}
	definition.modules = make(map[string]*ModulePlan, len(plans))
	descriptions := make(map[string]any, len(plans))
	for _, plan := range plans {
		if plan == nil || definition.modules[plan.key] != nil {
			return nil, ErrDeclaration
		}
		// Recompile at this authority boundary; callers cannot supply a partially initialized plan.
		approved, err := CompileModuleStorage(plan.key, plan.canonical)
		if err != nil {
			return nil, err
		}
		definition.modules[approved.key] = approved
		var description map[string]any
		if err := contract.Decode(approved.canonical, &description); err != nil {
			return nil, err
		}
		descriptions[approved.key] = description
	}
	encoded, err := contract.CanonicalJSON(descriptions)
	if err != nil || len(encoded) > 128*1024 {
		return nil, ErrDeclaration
	}
	definition.State.ModuleDescriptionsJSON = string(encoded)
	definition.State.Contracts["moduleStorage"] = descriptions
	bindings := definition.State.Contracts["bindings"].([]any)
	domains := definition.State.Contracts["domains"].([]any)
	for _, key := range definition.moduleKeys() {
		plan := definition.modules[key]
		definition.Stores["state"].Statements = append(definition.Stores["state"].Statements, plan.statements...)
		types := make([]any, 0, len(plan.order))
		for _, typeKey := range plan.order {
			row := plan.rows[typeKey]
			immutable := []any{"created_at"}
			if row.spec.reference != nil {
				for _, field := range sortedFields(row.spec.fields) {
					immutable = append(immutable, sqlField(field))
				}
			}
			bindings = append(bindings, map[string]any{
				"table": row.table, "id": sqlField(row.spec.idKey), "domain": key, "type": typeKey,
				"domainColumn": nil, "immutable": immutable, "validator": "typed-storage-" + plan.schemaHash, "nested": []any{},
			})
			types = append(types, map[string]any{
				"type": typeKey, "class": "module", "identity": "canonicalUuidV7",
				"schema": "typed-storage-" + plan.schemaHash, "shared": true,
			})
			columns := []string{sqlField(row.spec.idKey), "created_at"}
			for _, column := range immutable {
				columns = append(columns, column.(string))
			}
			conditions := make([]string, len(columns))
			for i, column := range columns {
				conditions[i] = "NEW." + quoteSQL(column) + " IS NOT OLD." + quoteSQL(column)
			}
			definition.Stores["state"].Statements = append(definition.Stores["state"].Statements,
				"CREATE TRIGGER "+row.table+"_immutable BEFORE UPDATE ON "+quoteSQL(row.table)+
					" WHEN "+strings.Join(conditions, " OR ")+" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END")
			definition.State.Adapters = append(definition.State.Adapters, row.description())
		}
		domains = append(domains, map[string]any{
			"domain": key, "validator": "typed-storage-validator", "repository": "typed-storage-repository",
			"api": "typed-storage-api", "codec": "typed-storage-codec", "content": nil, "resolver": nil, "temporal": nil,
			"dependencies": []any{}, "events": []any{"data.changed"},
			"lifecycle": map[string]any{"delete": "tombstone", "restore": "preserveIdentity", "purge": "explicitProtectedPlan"},
			"operations": []any{
				map[string]any{"key": "read", "kind": "read", "types": stringValues(plan.order), "additionalPermissions": []any{}},
				map[string]any{"key": "write", "kind": "write", "types": stringValues(plan.order), "additionalPermissions": []any{}},
			},
			"types": types,
		})
	}
	for _, shapes := range [][]any{bindings, domains} {
		if err := sortContractShapes(shapes); err != nil {
			return nil, err
		}
	}
	definition.State.Contracts["bindings"], definition.State.Contracts["domains"] = bindings, domains
	db, err := driver.Open(":memory:")
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(1)
	defer func() { resultErr = errors.Join(resultErr, db.Close()) }()
	for _, statement := range definition.Stores["state"].Statements {
		if _, err := db.Exec(statement); err != nil {
			return nil, err
		}
	}
	canonical, err := schemaDescription(db)
	if err != nil {
		return nil, err
	}
	state := definition.Stores["state"]
	state.canonical = canonical
	if err := contract.Decode(canonical, &state.Description); err != nil {
		return nil, err
	}
	definition.State.TableOrder, err = sharedTableOrder(&definition)
	if err != nil {
		return nil, err
	}
	definition.State.Fingerprint, err = shapeFingerprint(canonical, definition.State.Contracts)
	if err != nil {
		return nil, err
	}
	for _, key := range []string{"core", "index", "runtime"} {
		definition.Stores[key].canonical = bytes.Clone(base.Stores[key].canonical)
	}
	return &definition, nil
}

func sortContractShapes(shapes []any) error {
	type shape struct {
		value   any
		encoded []byte
	}
	values := make([]shape, len(shapes))
	for i, value := range shapes {
		encoded, err := contract.CanonicalJSON(value)
		if err != nil {
			return err
		}
		values[i] = shape{value, encoded}
	}
	sort.Slice(values, func(i, j int) bool { return bytes.Compare(values[i].encoded, values[j].encoded) < 0 })
	for i, value := range values {
		shapes[i] = value.value
	}
	return nil
}

func (d *platformDefinition) moduleKeys() []string {
	keys := make([]string, 0, len(d.modules))
	for key := range d.modules {
		keys = append(keys, key)
	}
	slices.Sort(keys)
	return keys
}

// sharedTableOrder preserves the original dependency layers and lexical order within each layer.
func sharedTableOrder(d *platformDefinition) ([]string, error) {
	tables := d.Stores["state"].Description["tables"].(map[string]any)
	bound := make(map[string]bool)
	for _, binding := range d.State.Contracts["bindings"].([]any) {
		bound[binding.(map[string]any)["table"].(string)] = true
	}
	pending := make(map[string][]string, len(d.State.Adapters))
	for _, adapter := range d.State.Adapters {
		table := adapter["table"].(string)
		declaration, ok := tables[table].(map[string]any)
		if !ok {
			return nil, ErrIncompatible
		}
		dependencies := []string{}
		if bound[table] {
			dependencies = append(dependencies, "entity_ownerships")
		}
		for _, raw := range declaration["foreignKeys"].([]any) {
			dependency := raw.(map[string]any)["table"].(string)
			if dependency != table {
				dependencies = append(dependencies, dependency)
			}
		}
		pending[table] = dependencies
	}
	order := make([]string, 0, len(pending))
	for len(pending) != 0 {
		ready := []string{}
		for table, dependencies := range pending {
			blocked := false
			for _, dependency := range dependencies {
				if _, remains := pending[dependency]; remains {
					blocked = true
					break
				}
			}
			if !blocked {
				ready = append(ready, table)
			}
		}
		if len(ready) == 0 {
			return nil, ErrDeclaration
		}
		slices.Sort(ready)
		order = append(order, ready...)
		for _, table := range ready {
			delete(pending, table)
		}
	}
	return order, nil
}

func (r *Root) validateModuleGraph(db sqlQueryer, ownerships map[string]map[string]any) (int, error) {
	count := 0
	known := make(map[string]map[string]any, len(ownerships))
	for id, owner := range ownerships {
		key := strings.ToLower(id)
		if known[key] != nil {
			return 0, ErrIncompatible
		}
		known[key] = owner
	}
	tuples := map[[5]string]bool{}
	for _, plan := range r.definition.modules {
		for _, typeKey := range plan.order {
			rowPlan := plan.rows[typeKey]
			rows, err := projectedRecords(db, rowPlan.source(), sqlField(rowPlan.spec.idKey))
			if err != nil {
				return 0, err
			}
			for id, row := range rows {
				own := ownerships[id]
				if own == nil || own["data_class"] != "module" || own["owner_domain_key"] != plan.key ||
					own["entity_type_key"] != typeKey || own["container_entity_id"] != nil || own["purged_at"] != nil {
					return 0, ErrIncompatible
				}
				if _, err := rowPlan.EncodeRow(row); err != nil {
					return 0, errors.Join(ErrIncompatible, err)
				}
				if rowPlan.spec.reference != nil {
					if err := r.validateReferenceIdentity(row, known); err != nil {
						return 0, err
					}
					tuple := [5]string{row["source_kind"].(string), strings.ToLower(row["source_id"].(string)), row["relation_type_key"].(string), row["target_kind"].(string), strings.ToLower(row["target_id"].(string))}
					if tuples[tuple] {
						return 0, ErrIncompatible
					}
					tuples[tuple] = true
				}
				count++
			}
		}
	}
	return count, nil
}

func (r *Root) referenceAddressRegistered(domain, entityType string) bool {
	if domain == "platform" {
		return entityType == "managed-file"
	}
	module := r.definition.modules[domain]
	return module != nil && module.rows[entityType] != nil
}
func (r *Root) validateReferenceIdentity(row map[string]any, known map[string]map[string]any) error {
	for _, side := range []string{"source", "target"} {
		domain, entityType, id := row[side+"_domain_key"].(string), row[side+"_entity_type_key"].(string), row[side+"_id"].(string)
		if !r.referenceAddressRegistered(domain, entityType) {
			return ErrIncompatible
		}
		if owner := known[strings.ToLower(id)]; owner != nil && (owner["owner_domain_key"] != domain || owner["entity_type_key"] != entityType) {
			return ErrIncompatible
		}
	}
	return nil
}
