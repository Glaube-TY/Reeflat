package storage

import (
	"context"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (r *Root) requireNoSharedConflict(ctx context.Context, db sqlQueryer, wire, id string) error {
	domain, kind, valid := strings.Cut(wire, ":")
	if !valid {
		return ErrIncompatible
	}
	rows, err := queryRows(ctx, db, "SELECT 1 FROM sync_entity_clock WHERE domain=? AND type=? AND entity_id=? AND length(conflicts)>4 LIMIT 1", domain, kind, id)
	if err != nil {
		return err
	}
	if len(rows) > 0 {
		return ErrConflict
	}
	return nil
}
func (r *Root) syncConflictEntities(ctx context.Context, db stateReader, domain, kind string) ([]syncv1.Entity, error) {
	rows, err := queryRows(ctx, db, "SELECT domain,type,entity_id FROM sync_entity_clock WHERE length(conflicts)>4 AND (?='' OR domain=?) AND (?='' OR type=?) ORDER BY domain,type,entity_id LIMIT 513", domain, domain, kind, kind)
	if err != nil {
		return nil, err
	}
	if len(rows) > 512 {
		return nil, ErrBodyTooLarge
	}
	result := make([]syncv1.Entity, 0, len(rows))
	for _, item := range rows {
		row := item.(map[string]any)
		key := syncv1.EntityKey{Domain: row["domain"].(string), Type: row["type"].(string), ID: row["entity_id"].(string)}
		entity, err := readSyncEntity(ctx, db, key)
		if err != nil {
			return nil, err
		}
		if entity == nil {
			return nil, ErrIncompatible
		}
		result = append(result, *entity)
	}
	return result, nil
}
