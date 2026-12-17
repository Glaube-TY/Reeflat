package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"maps"
)

const recordSchemaField = "reeflatCollectionSchema"

func signedRecordUnit(unit syncv1.Unit) bool {
	owner := transactionOwner(unit)
	if owner == "platform" || unit.Transaction == nil || unit.WorkspaceClear != nil || unit.FileResolution != nil {
		return false
	}
	records := map[string]bool{}
	for _, c := range unit.Changes {
		if len(c.Blobs) > 0 && c.Type != attachmentCollection {
			return false
		}
		if c.Domain == owner {
			if c.BaseRevision == nil && len(c.Fields[recordSchemaField].Value) == 0 {
				return false
			}
			records[c.ID] = true
			continue
		}
		if c.Wire() != "platform:entity-ownership" || c.BaseRevision != nil || c.Op != "upsert" {
			return false
		}
	}
	for _, c := range unit.Changes {
		if !records[c.ID] {
			return false
		}
	}
	return len(records) > 0
}
func (r *Root) canProject(unit syncv1.Unit) bool {
	return signedRecordUnit(unit) || r.projectionAvailable(transactionOwner(unit))
}
func (r *Root) recordSyncPayload(record contract.Mutation) map[string]any {
	payload := record.Payload()
	if plan := r.sharedRows[record.EntityType()].plan; plan != nil {
		schema := "open"
		if !plan.open {
			schema = string(r.definition.modules[plan.module].canonical)
		}
		payload[recordSchemaField] = schema
	}
	return payload
}

func (r *Root) stageRecordPlans() func(bool) {
	modules, adapters := r.definition.modules, r.sharedRows
	r.definition.modules = maps.Clone(modules)
	r.sharedRows = maps.Clone(adapters)
	return func(keep bool) {
		if !keep {
			r.definition.modules = modules
			r.sharedRows = adapters
		}
	}
}

func (r *Root) acceptRecordPlan(ctx context.Context, tx *sql.Tx, key syncv1.EntityKey, encoded []byte) error {
	if key.Domain == "platform" || len(encoded) == 0 {
		return nil
	}
	if !key.Valid() || !contract.PluginKey(key.Domain) {
		return ErrForbidden
	}
	var schema string
	if json.Unmarshal(encoded, &schema) != nil {
		return ErrDeclaration
	}
	stored := r.definition.modules[key.Domain]
	if stored == nil && len(r.definition.modules) >= 128 {
		return ErrDeclaration
	}
	var merged *ModulePlan
	if schema == "open" {
		if stored != nil && stored.rows[key.Type] != nil {
			if !stored.rows[key.Type].open {
				return ErrDeclaration
			}
			return nil
		}
		p := openRow(key.Domain, key.Type)
		if p == nil {
			return ErrDeclaration
		}
		merged = includeOpenRow(stored, p)
	} else {
		if stored != nil && string(stored.canonical) == schema && stored.rows[key.Type] != nil && !stored.rows[key.Type].open {
			return nil
		}
		plan, err := logicalPlan(key.Domain, []byte(schema))
		if err != nil || plan.rows[key.Type] == nil {
			return ErrDeclaration
		}
		merged, err = mergeRecordPlan(stored, plan)
		if err != nil {
			return err
		}
	}
	if len(merged.rows) > 128 {
		return ErrDeclaration
	}
	if err := storeCollections(ctx, tx, merged); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, "INSERT OR IGNORE INTO domain_query_states VALUES(?,?,0)", key.Domain, recordSourceID(key.Domain)); err != nil {
		return err
	}
	r.registerRecordPlan(merged)
	return nil
}
