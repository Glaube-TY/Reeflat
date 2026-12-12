package storage

import (
	"bytes"
	"crypto/sha256"
	"fmt"
	"slices"
	"sort"
	"strings"
)

// ModulePlan is compiled from bounded declarations, never author-supplied SQL or callbacks.
type ModulePlan struct {
	key, schemaHash string
	canonical       []byte
	order           []string
	rows            map[string]*RowPlan
	statements      []string
}

type rowColumn struct {
	name, field, kind string
	nullable, blob    bool
}

type RowPlan struct {
	generic       bool
	module, table string
	spec          storageType
	columns       []rowColumn
}

func CompileModuleStorage(moduleKey string, source []byte) (*ModulePlan, error) {
	if !machineKey(moduleKey) || slices.Contains([]string{"platform", "replication", "knowledge"}, moduleKey) {
		return nil, ErrDeclaration
	}
	types, canonical, err := decodeStorageSchema(source)
	if err != nil {
		return nil, err
	}
	hash := fmt.Sprintf("%x", sha256.Sum256(canonical))
	plan := &ModulePlan{key: moduleKey, schemaHash: hash, canonical: canonical, rows: make(map[string]*RowPlan)}
	byKey := make(map[string]storageType, len(types))
	for _, item := range types {
		if len(moduleKey)+1+len(item.key) > 128 {
			return nil, ErrDeclaration
		}
		byKey[item.key] = item
	}
	for _, item := range types {
		table := moduleTable(moduleKey, item.key)
		row := &RowPlan{module: moduleKey, table: table, spec: item, columns: []rowColumn{
			{sqlField(item.idKey), item.idKey, "string", false, false},
			{"revision", "revision", "int", false, false},
			{"created_at", "createdAt", "dateTime", false, false},
			{"updated_at", "updatedAt", "dateTime", false, false},
			{"deleted_at", "deletedAt", "dateTime", true, false},
		}}
		id := quoteSQL(sqlField(item.idKey))
		parts := []string{
			id + " TEXT PRIMARY KEY NOT NULL CHECK(length(" + id + ")=36) REFERENCES entity_ownerships(entity_id) DEFERRABLE INITIALLY DEFERRED",
			"revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991)",
			"created_at INTEGER NOT NULL CHECK(typeof(created_at)='integer' AND created_at BETWEEN -8640000000000 AND 8640000000000)",
			"updated_at INTEGER NOT NULL CHECK(typeof(updated_at)='integer' AND updated_at BETWEEN created_at AND 8640000000000)",
			"deleted_at INTEGER CHECK(deleted_at IS NULL OR (typeof(deleted_at)='integer' AND deleted_at BETWEEN created_at AND updated_at))",
		}
		names := make(map[string]bool)
		for _, c := range row.columns {
			names[c.name] = true
		}
		for _, field := range sortedFields(item.fields) {
			spec := item.fields[field]
			column := rowColumn{name: sqlField(field), field: field, nullable: spec.nullable}
			switch spec.kind {
			case "text", "reference":
				column.kind, column.blob = "string", spec.kind == "text" && item.reference == nil
			case "integer":
				column.kind = "int"
			case "timestamp":
				column.kind = "dateTime"
			case "boolean":
				column.kind = "bool"
			}
			if names[column.name] {
				return nil, ErrDeclaration
			}
			names[column.name] = true
			row.columns = append(row.columns, column)
			name, sqlType, check := quoteSQL(column.name), "INTEGER", ""
			switch spec.kind {
			case "text":
				sqlType, storage := "TEXT", "text"
				if column.blob {
					sqlType, storage = "BLOB", "blob"
				}
				check = fmt.Sprintf("typeof(%s)='%s' AND length(%s)<=%d AND instr(CAST(%s AS TEXT),char(0))=0 AND length(CAST(%s AS TEXT)) BETWEEN %d AND %d",
					name, storage, name, spec.max*4, name, name, spec.min, spec.max)
				parts = append(parts, fieldDDL(name, sqlType, check, spec.nullable, ""))
				continue
			case "integer":
				check = fmt.Sprintf("typeof(%s)='integer' AND %s BETWEEN %d AND %d", name, name, spec.min, spec.max)
			case "boolean":
				check = "typeof(" + name + ")='integer' AND " + name + " IN (0,1)"
			case "timestamp":
				check = "typeof(" + name + ")='integer' AND " + name + " BETWEEN -8640000000000 AND 8640000000000"
			case "reference":
				sqlType = "TEXT"
				check = "typeof(" + name + ")='text' AND length(" + name + ")=36"
			}
			reference := ""
			if spec.target != "" {
				reference = " REFERENCES " + quoteSQL(moduleTable(moduleKey, spec.target)) +
					"(" + quoteSQL(sqlField(byKey[spec.target].idKey)) + ") DEFERRABLE INITIALLY DEFERRED"
			}
			parts = append(parts, fieldDDL(name, sqlType, check, spec.nullable, reference))
		}
		for _, key := range item.unique {
			parts = append(parts, "UNIQUE ("+sqlFields(key)+")")
		}
		plan.statements = append(plan.statements, "CREATE TABLE "+quoteSQL(table)+"("+strings.Join(parts, ",")+")")
		for _, key := range item.activeUnique {
			hash, err := canonicalHash(map[string]any{"table": table, "fields": stringValues(key)})
			if err != nil {
				return nil, err
			}
			plan.statements = append(plan.statements, "CREATE UNIQUE INDEX "+quoteSQL("active_"+hash)+
				" ON "+quoteSQL(table)+" ("+sqlFields(key)+") WHERE deleted_at IS NULL")
		}
		plan.order, plan.rows[item.key] = append(plan.order, item.key), row
	}
	return plan, nil
}

func (p *ModulePlan) Key() string             { return p.key }
func (p *ModulePlan) SchemaHash() string      { return p.schemaHash }
func (p *ModulePlan) SchemaJSON() []byte      { return bytes.Clone(p.canonical) }
func (p *ModulePlan) TypeKeys() []string      { return slices.Clone(p.order) }
func (p *ModulePlan) Statements() []string    { return slices.Clone(p.statements) }
func (p *ModulePlan) Row(key string) *RowPlan { return p.rows[key] }
func (r *RowPlan) Table() string              { return r.table }
func (r *RowPlan) WireType() string           { return r.module + ":" + r.spec.key }

func (r *RowPlan) description() map[string]any {
	columns := make([]any, len(r.columns))
	for i, column := range r.columns {
		columns[i] = map[string]any{"name": column.name, "field": column.field, "type": column.kind,
			"nullable": column.nullable, "utf8Blob": column.blob}
	}
	return map[string]any{
		"wireType": r.WireType(), "table": r.table, "primaryKey": []any{sqlField(r.spec.idKey)},
		"domain": r.module, "entityType": r.spec.key, "columns": columns,
	}
}

func moduleTable(module, entityType string) string {
	hash, _ := canonicalHash(map[string]any{"module": module, "type": entityType})
	return "module_" + hash
}

func sqlField(key string) string {
	var result strings.Builder
	for _, r := range key {
		if r >= 'A' && r <= 'Z' {
			result.WriteByte('_')
			r += 'a' - 'A'
		}
		result.WriteRune(r)
	}
	return result.String()
}

func quoteSQL(identifier string) string { return "\"" + identifier + "\"" }
func sqlFields(keys []string) string {
	result := make([]string, len(keys))
	for i, key := range keys {
		result[i] = quoteSQL(sqlField(key))
	}
	return strings.Join(result, ",")
}
func sortedFields(fields map[string]scalarField) []string {
	result := make([]string, 0, len(fields))
	for key := range fields {
		result = append(result, key)
	}
	sort.Strings(result)
	return result
}
func stringValues(values []string) []any {
	result := make([]any, len(values))
	for i, value := range values {
		result[i] = value
	}
	return result
}
func fieldDDL(name, sqlType, check string, nullable bool, reference string) string {
	required := "NOT NULL "
	if nullable {
		required, check = "", name+" IS NULL OR ("+check+")"
	}
	return name + " " + sqlType + " " + required + "CHECK(" + check + ")" + reference
}
