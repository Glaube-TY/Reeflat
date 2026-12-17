package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"maps"
	"slices"
	"strconv"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func validPatchChange(change syncv1.Change) bool {
	if change.Patch == nil {
		return true
	}
	if change.Domain == "platform" || change.Op != "upsert" || change.BaseRevision == nil || len(change.Blobs) != 0 || len(change.Patch.ReadHeads) > 256 || len(change.Patch.Fields) == 0 || len(change.Patch.Fields) > 32 || !slices.IsSorted(change.Patch.Fields) {
		return false
	}
	for key, head := range change.Patch.ReadHeads {
		if !flexibleRecordKey(key) || flexibleRecordMetadata(key) || head != "" && !contract.IsID(head) {
			return false
		}
	}
	for i, key := range change.Patch.Fields {
		if _, ok := change.Patch.ReadHeads[key]; !ok || i > 0 && change.Patch.Fields[i-1] == key {
			return false
		}
	}
	return true
}

func (p *RowPlan) mergePatch(ctx context.Context, tx *sql.Tx, current *syncv1.Entity, change syncv1.Change, writer string) (syncv1.Entity, string, error) {
	var empty syncv1.Entity
	if p == nil || p.spec.key == attachmentCollection || current == nil || current.Deleted || !validPatchChange(change) || *change.BaseRevision > current.Revision {
		return empty, "", ErrConflict
	}
	if err := p.checkHeads(ctx, tx, RecordMutation{EntityID: change.ID, ReadHeads: change.Patch.ReadHeads}); err != nil {
		return empty, "", err
	}
	next := *current
	next.Fields = maps.Clone(current.Fields)
	revision, ok := change.Fields["revision"]
	if !ok || int64(revision.Clock.Millis) > time.Now().UnixMilli()+5000 {
		return empty, "", ErrTypedRow
	}
	stamp := syncv1.Stamp{TimeStamp: revision.Clock, Writer: writer}
	var number int64
	if json.Unmarshal(current.Fields["revision"].Value, &number) != nil || number < 1 || number >= maxSafeInteger {
		return empty, "", ErrTypedRow
	}
	assign := func(key string, value []byte) {
		clock := stamp
		if prior, found := next.Fields[key]; found && prior.Clock.After(clock) {
			clock = prior.Clock
		}
		next.Fields[key] = syncv1.Field{Clock: clock, Value: value}
	}
	assign("revision", []byte(strconv.FormatInt(number+1, 10)))
	if updated, ok := change.Fields["updatedAt"]; ok && string(updated.Value) > string(current.Fields["updatedAt"].Value) {
		assign("updatedAt", updated.Value)
	}
	written := false
	for name, field := range change.Fields {
		if field.Clock != revision.Clock {
			return empty, "", ErrTypedRow
		}
		if name == "revision" || name == "updatedAt" || name == recordSchemaField {
			continue
		}
		written = true
		if p.open {
			if name != "valuesJson" {
				return empty, "", ErrTypedRow
			}
			decode := func(value []byte) (map[string]any, error) {
				var raw string
				var values map[string]any
				if json.Unmarshal(value, &raw) != nil || contract.Decode([]byte(raw), &values) != nil || flexibleRecordValues(values) != nil {
					return nil, ErrTypedRow
				}
				return values, nil
			}
			before, err := decode(current.Fields[name].Value)
			if err != nil {
				return empty, "", err
			}
			after, err := decode(field.Value)
			if err != nil {
				return empty, "", err
			}
			for _, key := range change.Patch.Fields {
				value, found := after[key]
				if !found {
					return empty, "", ErrTypedRow
				}
				before[key] = value
			}
			if flexibleRecordValues(before) != nil {
				return empty, "", ErrTypedRow
			}
			encoded, err := contract.CanonicalJSON(before)
			if err != nil {
				return empty, "", err
			}
			value, err := contract.CanonicalJSON(string(encoded))
			if err != nil {
				return empty, "", err
			}
			assign(name, value)
		} else {
			if _, found := p.spec.fields[name]; !found || !slices.Contains(change.Patch.Fields, name) {
				return empty, "", ErrTypedRow
			}
			assign(name, field.Value)
		}
	}
	if !written {
		return empty, "", ErrTypedRow
	}
	next.Revision++
	return next, "accepted", nil
}
