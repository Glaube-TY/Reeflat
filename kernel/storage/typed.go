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
}

type rowColumn struct {
	name, field, kind string
	nullable, blob    bool
}

type RowPlan struct {
	open    bool
	module  string
	spec    storageType
	columns []rowColumn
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
	for _, item := range types {
		if len(moduleKey)+1+len(item.key) > 128 {
			return nil, ErrDeclaration
		}
		row := &RowPlan{module: moduleKey, spec: item, columns: []rowColumn{
			{sqlField(item.idKey), item.idKey, "string", false, false},
			{"revision", "revision", "int", false, false},
			{"created_at", "createdAt", "dateTime", false, false},
			{"updated_at", "updatedAt", "dateTime", false, false},
			{"deleted_at", "deletedAt", "dateTime", true, false},
		}}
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
		}
		plan.order, plan.rows[item.key] = append(plan.order, item.key), row
	}
	return plan, nil
}

func (p *ModulePlan) Key() string             { return p.key }
func (p *ModulePlan) SchemaHash() string      { return p.schemaHash }
func (p *ModulePlan) SchemaJSON() []byte      { return bytes.Clone(p.canonical) }
func (p *ModulePlan) TypeKeys() []string      { return slices.Clone(p.order) }
func (p *ModulePlan) Row(key string) *RowPlan { return p.rows[key] }
func (r *RowPlan) WireType() string           { return r.module + ":" + r.spec.key }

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
func sortedFields(fields map[string]scalarField) []string {
	result := make([]string, 0, len(fields))
	for key := range fields {
		result = append(result, key)
	}
	sort.Strings(result)
	return result
}
