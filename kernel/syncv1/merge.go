package syncv1

import (
	"bytes"
	"errors"
	"maps"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxFutureMillis = 5000

func Merge(current *Entity, change Change, writer string, now time.Time, known func(string) bool) (Entity, string, error) {
	next := Entity{EntityKey: change.EntityKey, Fields: map[string]Field{}, Opaque: map[string]Field{}}
	if current != nil {
		next = *current
		next.Fields = maps.Clone(current.Fields)
		next.Opaque = maps.Clone(current.Opaque)
		next.Blobs = slices.Clone(current.Blobs)
		next.Conflicts = slices.Clone(current.Conflicts)
		if next.Fields == nil {
			next.Fields = make(map[string]Field)
		}
		if next.Opaque == nil {
			next.Opaque = make(map[string]Field)
		}
	}
	changed, merged := false, false
	concurrent := current != nil && (change.BaseRevision == nil || *change.BaseRevision != current.Revision)
	if current == nil && change.BaseRevision != nil {
		return next, "rejected", errors.New("stale_revision")
	}
	for _, changeField := range change.Fields {
		if int64(changeField.Clock.Millis) > now.UnixMilli()+maxFutureMillis {
			return next, "rejected", errors.New("clock_skew")
		}
	}
	if change.Clock != nil && int64(change.Clock.Millis) > now.UnixMilli()+maxFutureMillis {
		return next, "rejected", errors.New("clock_skew")
	}
	if change.Op == "restore" && (current == nil || !current.Deleted || concurrent) {
		return next, "rejected", errors.New("stale_revision")
	}
	branch := ""
	switch {
	case change.Op == "delete":
		if current == nil {
			return next, "rejected", errors.New("not_found")
		}
		proposed := Stamp{TimeStamp: *change.Clock, Writer: writer}
		if !next.Deleted || next.Tombstone == nil || proposed.After(*next.Tombstone) {
			next.Deleted, next.Tombstone, changed = true, &proposed, true
		}
		if concurrent && !current.Deleted {
			branch = "delete_edit"
		}
	case next.Deleted && change.Op != "restore":
		branch = "delete_edit"
	default:
		if change.Op == "restore" {
			next.Deleted, next.Tombstone, changed = false, nil, true
		}
		for name, update := range change.Fields {
			fields := next.Fields
			if !known(name) {
				if len(update.Value) > 16<<10 {
					return next, "rejected", errors.New("opaque_limit")
				}
				fields = next.Opaque
			}
			field := Field{Value: bytes.Clone(update.Value), Clock: Stamp{TimeStamp: update.Clock, Writer: writer}}
			past, found := fields[name]
			sameBase := !found && update.Base == nil || found && update.Base != nil && past.Clock == *update.Base
			if found && !sameBase {
				merged = true
			}
			if !found || field.Clock.After(past.Clock) {
				if name == "body" && change.Wire() == "platform:managed-file" && !concurrent && len(next.Conflicts) == 0 && len(change.Blobs) == 1 {
					next.Blobs = nil
				}
				fields[name] = field
				changed = true
			}
		}
	}
	var opaqueSize int
	for _, value := range next.Opaque {
		opaqueSize += len(value.Value)
	}
	if len(next.Opaque) > 64 || opaqueSize > 64<<10 {
		return next, "rejected", errors.New("opaque_limit")
	}
	if branch != "" {
		id, err := contract.NewID()
		if err != nil {
			return next, "", err
		}
		if len(next.Conflicts) >= 32 {
			return next, "rejected", errors.New("conflict_limit")
		}
		next.Conflicts = append(next.Conflicts, Conflict{ID: id, Kind: branch, BaseRevision: change.BaseRevision, Mine: maps.Clone(current.Fields), Theirs: maps.Clone(change.Fields), Blobs: slices.Concat(current.Blobs, change.Blobs)})
		changed = true
	}
	if changed {
		for _, blob := range change.Blobs {
			if !slices.Contains(next.Blobs, blob) {
				next.Blobs = append(next.Blobs, blob)
			}
		}
		next.Revision++
	}
	switch {
	case branch != "":
		return next, "conflict", nil
	case !changed:
		return next, "unchanged", nil
	case merged:
		return next, "merged", nil
	default:
		return next, "accepted", nil
	}
}
