package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type coldRecordKey struct{}
type coldRecords struct {
	tx     *sql.Tx
	heads  map[string]*fileRecord
	owners map[string]string
}

func recordsIn(ctx context.Context, tx *sql.Tx) *coldRecords {
	records, _ := ctx.Value(coldRecordKey{}).(*coldRecords)
	if records == nil || records.tx != tx {
		return nil
	}
	return records
}

func loadColdRecords(ctx context.Context, tx *sql.Tx, units []syncv1.CommittedUnit) error {
	records := recordsIn(ctx, tx)
	byModule := map[string][]any{}
	for _, unit := range units {
		for _, change := range unit.Changes {
			if change.Wire() == "platform:managed-file" {
				owner := transactionOwner(*unit.Original)
				byModule[owner] = append(byModule[owner], change.ID)
			}
		}
	}
	for module, ids := range byModule {
		query := managedFileLookupSQL + "v.revision=f.revision AND f.file_id IN (?" + strings.Repeat(",?", len(ids)-1) + ")"
		rows, err := tx.QueryContext(ctx, query, append([]any{module}, ids...)...)
		if err != nil {
			return err
		}
		count := 0
		for rows.Next() {
			record, err := scanManagedFileRecord(rows, nil)
			if err != nil {
				rows.Close()
				return err
			}
			control := record.control
			if records.heads[control.FileID] != nil {
				rows.Close()
				return ErrIncompatible
			}
			records.heads[control.FileID] = record
			records.owners[control.ObjectID] = control.ModuleKey
			count++
		}
		if err := errors.Join(rows.Close(), rows.Err()); err != nil {
			return err
		}
		if count != len(ids) {
			return ErrIncompatible
		}
	}
	return nil
}

type coldFutureRows struct{}

func coldFuture(ctx context.Context, id string) bool {
	future, _ := ctx.Value(coldFutureRows{}).(map[string]bool)
	return future[id] || id == "" && len(future) > 0
}

type coldInserts struct {
	order  []string
	values map[string][]any
}

func (batch *coldInserts) ExecContext(_ context.Context, statement string, values ...any) (sql.Result, error) {
	if !strings.HasPrefix(statement, "INSERT INTO ") || len(values) == 0 {
		return nil, ErrIncompatible
	}
	statement, _, _ = strings.Cut(statement, " ON CONFLICT")
	if batch.values == nil {
		batch.values = make(map[string][]any)
	}
	if _, ok := batch.values[statement]; !ok {
		batch.order = append(batch.order, statement)
	}
	batch.values[statement] = append(batch.values[statement], values...)
	return nil, nil
}

func (batch *coldInserts) flush(ctx context.Context, tx *sql.Tx) error {
	for _, statement := range batch.order {
		prefix, row, ok := strings.Cut(statement, " VALUES")
		width := strings.Count(row, "?")
		if !ok || width == 0 || width > 900 || len(batch.values[statement])%width != 0 {
			return ErrIncompatible
		}
		args := batch.values[statement]
		for len(args) > 0 {
			n := min(900/width, len(args)/width)
			sqlText := prefix + " VALUES" + row + strings.Repeat(","+row, n-1)
			if _, err := tx.ExecContext(ctx, sqlText, args[:n*width]...); err != nil {
				return dataConstraint(err)
			}
			args = args[n*width:]
		}
	}
	*batch = coldInserts{}
	return nil
}

var coldNoteTree = projectionDependencyKey("notes", "tree", nil)

func (r *Root) coldCreation(unit *syncv1.Unit) bool {
	if unit.WorkspaceClear != nil || unit.FileResolution != nil || mobileHomeFileID(*unit) != "" || unit.Rule == syncv1.WorkspaceOrderRule || len(unit.Changes) == 0 || len(unit.Changes) > syncv1.MaxChanges {
		return false
	}
	tree := false
	for _, dep := range unit.Transaction.Dependencies {
		if !dep.Write || len(dep.Readers) != 0 {
			return false
		}
		if dep.Key == coldNoteTree && unit.Rule == "notes" {
			tree = true
			continue
		}
		if dep.Head != "" || strings.HasPrefix(dep.Key, "op/") {
			return false
		}
	}
	ownership := map[string]string{}
	resources := map[string]string{}
	owner := transactionOwner(*unit)
	var file, versionFile, object, versionObject string
	for _, c := range unit.Changes {
		if !c.EntityKey.Valid() || c.Op != "upsert" || c.BaseRevision != nil || len(c.Fields) == 0 {
			return false
		}
		if c.Wire() == "platform:entity-ownership" {
			var domain, kind string
			if ownership[c.ID] != "" || json.Unmarshal(c.Fields["ownerDomainKey"].Value, &domain) != nil || json.Unmarshal(c.Fields["entityTypeKey"].Value, &kind) != nil || string(c.Fields["purgedAt"].Value) != "null" {
				return false
			}
			ownership[c.ID] = domain + ":" + kind
			continue
		}
		if resources[c.ID] != "" {
			return false
		}
		resources[c.ID] = c.Wire()
		switch c.Wire() {
		case "platform:file-object":
			if object != "" || len(c.Blobs) != 1 {
				return false
			}
			object = c.ID
		case "platform:managed-file":
			var module string
			if file != "" || json.Unmarshal(c.Fields["moduleKey"].Value, &module) != nil || module != owner || owner == "platform" {
				return false
			}
			file = c.ID
		case "platform:managed-file-version":
			if versionFile != "" || json.Unmarshal(c.Fields["fileId"].Value, &versionFile) != nil || json.Unmarshal(c.Fields["objectId"].Value, &versionObject) != nil || !contract.IsID(versionFile) || !contract.IsID(versionObject) {
				return false
			}
		default:
			if c.Domain != owner || c.Type == attachmentCollection || r.sharedRows[c.Wire()].plan == nil {
				return false
			}
		}
	}
	return (!tree || file != "") && len(resources) == len(ownership) && maps.Equal(ownership, resources) && file == versionFile && object == versionObject && (file == "") == (object == "")
}

type coldPreparation struct {
	space         string
	graph, clocks coldInserts
	units         []syncv1.CommittedUnit
	advanced      map[string]int
}

func (r *Root) prepareCreations(ctx context.Context, epoch string, page SyncPage) (*coldPreparation, error) {
	for _, input := range page {
		entry := input.entry
		original := *entry.Units[0].Original
		if err := r.verifyTransaction(ctx, page[0].entry.Units[0].Original.Transaction.SpaceID, epoch, entry.WriterID, entry.RequestID, original); err != nil {
			return nil, err
		}
	}
	return r.prepareVerifiedCreations(ctx, epoch, page)
}

func (r *Root) prepareVerifiedCreations(ctx context.Context, epoch string, page SyncPage) (*coldPreparation, error) {
	defer syncv1.Measure(ctx, "cold.prepare")()
	space := page[0].entry.Units[0].Original.Transaction.SpaceID
	var graph, clocks coldInserts
	units := make([]syncv1.CommittedUnit, len(page))
	advanced := map[string]int{}
	for i, input := range page {
		entry := input.entry
		original := *entry.Units[0].Original
		t := original.Transaction
		if err := saveGraphValue(ctx, &graph, "v2request:"+epoch+":"+entry.WriterID+":"+entry.RequestID, t.ID); err != nil {
			return nil, err
		}
		if err := saveGraphValue(ctx, &graph, "v2tx:"+t.ID, transactionRecord{Unit: original, State: "applied"}); err != nil {
			return nil, err
		}
		for _, dep := range t.Dependencies {
			if dep.Key == coldNoteTree {
				continue
			}
			if err := saveGraphValue(ctx, &graph, headName(epoch, dep.Key), dependencyHead{Writer: t.ID}); err != nil {
				return nil, err
			}
		}
		accepted := syncv1.CommittedUnit{Kind: original.Kind, Rule: original.Rule, Original: &original}
		domains := map[string]bool{}
		for _, change := range original.Changes {
			adapter := r.sharedRows[change.Wire()]
			known := func(name string) bool {
				return adapter.plan != nil && name == recordSchemaField || change.Wire() == "platform:managed-file" && name == "body" || slices.ContainsFunc(adapter.columns, func(c rowColumn) bool { return c.field == name })
			}
			entity, outcome, err := syncv1.Merge(nil, change, entry.WriterID, time.Now(), known)
			if err != nil || outcome == "conflict" || outcome == "unchanged" || adapter.table == "" {
				return nil, ErrIncompatible
			}
			if err := writeSyncEntity(ctx, &clocks, entity); err != nil {
				return nil, err
			}
			accepted.Changes = append(accepted.Changes, syncv1.CommittedChange{Entity: entity, Op: change.Op})
			domains[change.Domain] = true
		}
		for domain := range domains {
			advanced[domain]++
		}
		units[i] = accepted
	}

	return &coldPreparation{space, graph, clocks, units, advanced}, nil
}

func advanceColdNoteTree(ctx context.Context, tx *sql.Tx, epoch string, units []syncv1.CommittedUnit) error {
	key := headName(epoch, coldNoteTree)
	var head dependencyHead
	changed := false
	for _, unit := range units {
		transaction := unit.Original.Transaction
		for _, dep := range transaction.Dependencies {
			if dep.Key != coldNoteTree {
				continue
			}
			if !changed {
				if _, err := graphValue(ctx, tx, key, &head); err != nil {
					return err
				}
			}
			if head.Writer != dep.Head || len(head.Readers) != 0 {
				return ErrConflict
			}
			head = dependencyHead{Writer: transaction.ID}
			changed = true
		}
	}
	if !changed {
		return nil
	}
	return saveGraphValue(ctx, tx, key, head)
}

func (r *Root) deriveCreations(ctx context.Context, tx *sql.Tx, epoch string, prepared *coldPreparation, objects []coldObject) ([]syncv1.CommittedUnit, error) {
	space, err := r.transactionSpace(ctx, tx, epoch)
	if err != nil || space != prepared.space {
		return nil, errors.Join(ErrForbidden, err)
	}
	graph, clocks := &prepared.graph, &prepared.clocks
	units, advanced := prepared.units, prepared.advanced
	if err := advanceColdNoteTree(ctx, tx, epoch, units); err != nil {
		return nil, err
	}
	written := make(projectionRows)
	var rows coldInserts
	if err := graph.flush(ctx, tx); err != nil {
		return nil, err
	}
	if err := clocks.flush(ctx, tx); err != nil {
		return nil, err
	}
	if len(objects) > 0 {
		if err := syncv1.Timed(ctx, "cold.direct", func() error { return r.writeColdObjects(ctx, objects) }); err != nil {
			return nil, err
		}
		if err := r.fileWriteCheckpoint(ctx, "cold-immutable"); err != nil {
			return nil, err
		}
	}
	for rank := 0; rank <= 4; rank++ {
		for _, unit := range units {
			peer := syncv1.Peer{DeviceID: unit.Original.Transaction.WriterID, Epoch: epoch}
			for _, change := range unit.Changes {
				if syncRowRank(change.Wire()) != rank {
					continue
				}
				if err := r.installSyncRow(ctx, tx, &rows, r.sharedRows[change.Wire()], change.Entity, false, peer, written, nil); err != nil {
					return nil, err
				}
			}
		}
		if rank == 4 && len(rows.order) > 0 {
			if _, err := tx.ExecContext(ctx, "UPDATE sparse_clock SET revision=revision+1"); err != nil {
				return nil, err
			}
		}
		if err := rows.flush(ctx, tx); err != nil {
			return nil, err
		}
	}
	if len(objects) > 0 {
		if err := loadColdRecords(ctx, tx, units); err != nil {
			return nil, err
		}
	}
	future := make(map[string]bool, len(written))
	for _, unit := range units {
		for _, change := range unit.Changes {
			future[change.ID] = true
		}
	}
	ctx = context.WithValue(ctx, coldFutureRows{}, future)
	for _, unit := range units {
		for _, change := range unit.Changes {
			delete(future, change.ID)
		}
		if err := r.validateSyncUnit(ctx, tx, *unit.Original, unit.Changes, written); err != nil {
			return nil, err
		}
		if err := r.validateProjection(ctx, tx, *unit.Original, written); err != nil {
			return nil, err
		}
	}
	if err := r.observeSyncStamps(ctx, tx, epoch, units); err != nil {
		return nil, err
	}
	for domain, n := range advanced {
		if err := requireOne(tx.ExecContext(ctx, "UPDATE domain_query_states SET revision=revision+? WHERE domain_key=? AND revision<=?", n, domain, maxSafeInteger-int64(n))); err != nil {
			return nil, err
		}
	}
	return units, nil
}

func (r *Root) applyColdCreations(ctx context.Context, epoch string, page SyncPage, objects []coldObject, prepared *coldPreparation) (bool, error) {
	if err := r.beginSharedWrite(ctx); err != nil {
		return false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	ctx, end := r.measureSyncWrite(ctx, epoch, len(page), len(objects) > 0)
	defer end()
	defer syncv1.Measure(ctx, "root.held")()
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return false, err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return false, err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return false, err
	}
	ctx = context.WithValue(ctx, coldRecordKey{}, &coldRecords{tx: tx, heads: map[string]*fileRecord{}, owners: map[string]string{}})
	units, err := r.deriveCreations(ctx, tx, epoch, prepared, objects)
	if errors.Is(err, ErrConflict) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if len(objects) > 0 {
		if err = r.publishColdCreations(ctx, tx, units, objects); err != nil {
			return false, err
		}
	}
	if err = requireOne(tx.ExecContext(ctx, "UPDATE sync_cursor SET last_applied_seq=?,last_confirmed_at=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry IS NULL AND held_entries IS NULL", page[len(page)-1].entry.Seq, time.Now().UnixMilli(), r.spaceID, epoch, page[0].entry.Seq-1)); err != nil {
		return false, err
	}
	if err = r.guardState(ctx, tx); err != nil {
		return false, err
	}
	if err = syncv1.Timed(ctx, "state.commit", func() error { return r.commitSharedState(tx) }); err != nil {
		return false, err
	}
	syncv1.Count(ctx, "cold.batched", len(page))
	syncv1.Count(ctx, "pull.groups", 1)
	syncv1.Count(ctx, "pull.entries", len(page))
	if len(page) > 1 {
		syncv1.Count(ctx, "pull.grouped", len(page))
	}
	return true, r.fileWriteCheckpoint(ctx, "cold-batch")
}
