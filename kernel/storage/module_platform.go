package storage

import (
	"errors"
	"slices"
	"strings"
)

func (d *platformDefinition) moduleKeys() []string {
	keys := make([]string, 0, len(d.modules))
	for key := range d.modules {
		keys = append(keys, key)
	}
	slices.Sort(keys)
	return keys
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
