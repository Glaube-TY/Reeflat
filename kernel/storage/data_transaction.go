package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	sqlite3 "github.com/ncruces/go-sqlite3"
)

func (s *Session) DataWriteAllowed() bool {
	return s.dataWrite && s.Current() == nil
}

func (s *Session) dataWriteGuard(ctx context.Context, runtime interface{ QueryRow(string, ...any) *sql.Row }) error {
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	return s.dataIntentGuard(ctx, runtime)
}
func (s *Session) dataIntentGuard(ctx context.Context, runtime interface{ QueryRow(string, ...any) *sql.Row }) error {
	if !s.DataWriteAllowed() {
		return ErrForbidden
	}
	if err := s.root.guardState(ctx, s.root.db["state"]); err != nil {
		return err
	}
	if err := s.RecordContextCurrent(ctx); err != nil {
		return err
	}
	return requireOpenStore(runtime)
}
func (s *Session) writeRecordPlan(key string) (*RowPlan, error) {
	if !s.DataWriteAllowed() || s.dataPlan == nil {
		return nil, ErrForbidden
	}
	plan := s.dataPlan.rows[key]
	if plan == nil {
		return nil, errors.New("invalid_argument")
	}
	return plan, nil
}

func (s *Session) ownedDataRow(ctx context.Context, db sqlQueryer, plan *RowPlan, id string) (map[string]any, error) {
	rows, err := queryRows(ctx, db, "SELECT * FROM "+plan.source()+" WHERE "+quoteSQL(sqlField(plan.spec.idKey))+"=? LIMIT 1", id)
	if err != nil || len(rows) == 0 {
		return nil, err
	}
	own, err := queryRows(ctx, db, "SELECT * FROM entity_ownerships WHERE entity_id=? LIMIT 1", id)
	if err != nil || len(own) != 1 {
		return nil, errors.Join(ErrIncompatible, err)
	}
	o := own[0].(map[string]any)
	if o["data_class"] != "module" || o["owner_domain_key"] != s.owner || o["entity_type_key"] != plan.spec.key || o["container_entity_id"] != nil || o["purged_at"] != nil {
		return nil, ErrIncompatible
	}
	row := rows[0].(map[string]any)
	if _, err := plan.EncodeRow(row); err != nil {
		return nil, errors.Join(ErrIncompatible, err)
	}
	return row, nil
}
func (s *Session) requireDataReferences(ctx context.Context, tx *sql.Tx, plan *RowPlan, row map[string]any, creating bool) error {
	if plan.spec.reference != nil {
		if err := s.requirePublishedReference(ctx, tx, plan, row, creating); err != nil {
			return err
		}
	}
	for field, spec := range plan.spec.fields {
		if spec.target == "" {
			continue
		}
		value := row[sqlField(field)]
		if value == nil {
			continue
		}
		id, ok := value.(string)
		if !ok {
			return errors.New("invalid_argument")
		}
		if spec.target == plan.spec.key && id == row[sqlField(plan.spec.idKey)] {
			continue
		}
		target := s.dataPlan.rows[spec.target]
		if target == nil {
			return ErrIncompatible
		}
		found, err := s.ownedDataRow(ctx, tx, target, id)
		if err != nil {
			return err
		}
		if found == nil {
			return ErrConflict
		}
	}
	return nil
}
func decodeDataValues(plan *RowPlan, values map[string]any, complete bool) (map[string]any, error) {
	if complete && len(values) != len(plan.spec.fields) {
		return nil, errors.New("invalid_argument")
	}
	fields := make(map[string]any, len(values))
	for key, value := range values {
		if _, ok := plan.spec.fields[key]; !ok {
			return nil, errors.New("invalid_argument")
		}
		index := slices.IndexFunc(plan.columns, func(c rowColumn) bool { return c.field == key })
		if index < 0 {
			return nil, ErrIncompatible
		}
		column := plan.columns[index]
		decoded, err := column.decode(value)
		if err != nil {
			return nil, errors.New("invalid_argument")
		}
		fields[column.name] = decoded
	}
	return fields, nil
}
func equalDataValue(a, b any) bool {
	if binary, ok := a.([]byte); ok {
		other, ok := b.([]byte)
		return ok && bytes.Equal(binary, other)
	}
	return a == b
}
func dataConstraint(err error) error {
	var cause *sqlite3.Error
	if errors.As(err, &cause) && (cause.ExtendedCode() == sqlite3.CONSTRAINT_PRIMARYKEY || cause.ExtendedCode() == sqlite3.CONSTRAINT_UNIQUE) {
		return ErrConflict
	}
	return err
}

func (s *Session) mutateRecord(ctx context.Context, tx *sql.Tx, command RecordMutation, now int64) (map[string]any, bool, error) {
	plan, err := s.writeRecordPlan(command.TypeKey)
	if err != nil {
		return nil, false, err
	}
	idColumn := sqlField(plan.spec.idKey)
	var row map[string]any
	if command.Operation == "create" {
		var found string
		err := tx.QueryRowContext(ctx, "SELECT entity_id FROM entity_ownerships WHERE lower(entity_id)=lower(?) LIMIT 1", command.EntityID).Scan(&found)
		if err == nil {
			return nil, false, ErrConflict
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return nil, false, err
		}
		fields, err := decodeDataValues(plan, command.Values, true)
		if err != nil {
			return nil, false, err
		}
		row = map[string]any{idColumn: command.EntityID, "revision": int64(1), "created_at": now, "updated_at": now, "deleted_at": nil}
		for key, value := range fields {
			row[key] = value
		}
		if _, err := plan.EncodeRow(row); err != nil {
			return nil, false, errors.New("invalid_argument")
		}
		if err := s.requireDataReferences(ctx, tx, plan, row, true); err != nil {
			return nil, false, err
		}
		if err := s.root.requireCompatibleReferenceOwnership(ctx, tx, command.EntityID, s.owner, command.TypeKey); err != nil {
			return nil, false, err
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO entity_ownerships VALUES(?,'module',?,?,NULL,NULL)", command.EntityID, s.owner, command.TypeKey); err != nil {
			return nil, false, dataConstraint(err)
		}
		if plan.generic {
			if err := plan.save(ctx, tx, row, nil); err != nil {
				return nil, false, err
			}
		} else {
			names, marks, arguments := []string{}, []string{}, []any{}
			for _, column := range plan.columns {
				names = append(names, quoteSQL(column.name))
				marks = append(marks, "?")
				arguments = append(arguments, row[column.name])
			}
			if _, err := tx.ExecContext(ctx, "INSERT INTO "+quoteSQL(plan.table)+" ("+strings.Join(names, ",")+") VALUES ("+strings.Join(marks, ",")+")", arguments...); err != nil {
				return nil, false, dataConstraint(err)
			}
		}
		return map[string]any{plan.spec.idKey: command.EntityID, "revision": int64(1)}, true, nil
	}
	row, err = s.ownedDataRow(ctx, tx, plan, command.EntityID)
	if err != nil {
		return nil, false, err
	}
	if row == nil {
		if err := s.root.requireNoSharedConflict(ctx, tx, s.owner+":"+plan.spec.key, command.EntityID); err != nil {
			return nil, false, err
		}
		return nil, false, ErrNotFound
	}
	revision, _ := sqlInteger(row["revision"])
	if revision != command.ExpectedRevision {
		return nil, false, ErrConflict
	}
	if err := s.requireDataReferences(ctx, tx, plan, row, false); err != nil {
		return nil, false, err
	}
	ack := map[string]any{plan.spec.idKey: command.EntityID, "revision": revision}
	if command.Operation == "check" {
		return ack, false, nil
	}
	if command.Operation == "update" && row["deleted_at"] != nil || command.Operation == "restore" && len(command.Values) != 0 && row["deleted_at"] == nil {
		return nil, false, ErrConflict
	}
	fields, err := decodeDataValues(plan, command.Values, false)
	if err != nil {
		return nil, false, err
	}
	updated, _ := sqlInteger(row["updated_at"])
	now = max(now, updated)
	if command.Operation == "delete" {
		fields["deleted_at"] = row["deleted_at"]
		if row["deleted_at"] == nil {
			fields["deleted_at"] = now
		}
	} else if command.Operation == "restore" {
		fields["deleted_at"] = nil
	}
	changed := false
	for key, value := range fields {
		if !equalDataValue(row[key], value) {
			if plan.spec.reference != nil && key != "deleted_at" {
				return nil, false, ErrConflict
			}
			changed = true
		}
		row[key] = value
	}
	if !changed {
		return ack, false, nil
	}
	if revision == maxSafeInteger {
		return nil, false, ErrConflict
	}
	row["revision"], row["updated_at"] = revision+1, now
	if _, err := plan.EncodeRow(row); err != nil {
		return nil, false, errors.New("invalid_argument")
	}
	if err := s.requireDataReferences(ctx, tx, plan, row, false); err != nil {
		return nil, false, err
	}
	if plan.generic {
		if err := plan.save(ctx, tx, row, revision); err != nil {
			return nil, false, err
		}
	} else {
		sets, arguments := []string{}, []any{}
		for _, column := range plan.columns {
			if column.name == idColumn || column.name == "created_at" {
				continue
			}
			sets = append(sets, quoteSQL(column.name)+"=?")
			arguments = append(arguments, row[column.name])
		}
		arguments = append(arguments, command.EntityID, revision)
		result, err := tx.ExecContext(ctx, "UPDATE "+quoteSQL(plan.table)+" SET "+strings.Join(sets, ",")+" WHERE "+quoteSQL(idColumn)+"=? AND revision=?", arguments...)
		if err != nil {
			return nil, false, dataConstraint(err)
		}
		if count, err := result.RowsAffected(); err != nil || count != 1 {
			return nil, false, errors.Join(ErrConflict, err)
		}
	}
	ack["revision"] = revision + 1
	return ack, true, nil
}

func (s *Session) commitRecordPlan(ctx context.Context, intent *dataIntent) (_ []map[string]any, _ bool, resultErr error) {
	r := s.root
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return nil, false, err
	}
	defer func() {
		if err := tx.Rollback(); err != nil && !errors.Is(err, sql.ErrTxDone) {
			resultErr = errors.Join(ErrUnknown, resultErr, err)
		}
	}()
	if err := r.guardState(ctx, tx); err != nil {
		return nil, false, err
	}
	admission, err := r.admitManagedGraph(ctx, tx)
	if err != nil {
		return nil, false, err
	}
	now := time.Now().UTC().Unix()
	if now < 0 || now > maxSQLTime {
		return nil, false, ErrIncompatible
	}
	stored, err := s.lookupRecordReceipt(ctx, tx, intent)
	if err != nil {
		return nil, false, err
	}
	if stored != nil {
		results, err := s.resultsFromRecordReceipt(intent, stored)
		return results, false, err
	}
	inputs := []journalRow{}
	results := make([]map[string]any, 0, len(intent.commands))
	changed := false
	for _, command := range intent.commands {
		rows, err := s.journalRecordInputs(ctx, tx, command)
		if err != nil {
			return nil, false, err
		}
		inputs = append(inputs, rows...)
		ack, mutationChanged, err := s.mutateRecord(ctx, tx, command, now)
		if err != nil {
			return nil, false, err
		}
		results = append(results, ack)
		changed = changed || mutationChanged
	}
	for _, input := range inputs {
		if err := r.requireNoSharedConflict(ctx, tx, input.wire, input.id); err != nil {
			return nil, false, err
		}
	}
	if changed {
		result, err := tx.ExecContext(ctx, "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key=? AND revision<?", s.owner, maxSafeInteger)
		if err != nil {
			return nil, false, err
		}
		if count, err := result.RowsAffected(); err != nil || count != 1 {
			return nil, false, ErrIncompatible
		}
	}
	if err := r.guardState(ctx, tx); err != nil {
		return nil, false, err
	}
	receipt, err := receiptForRecordResults(results)
	if err != nil {
		return nil, false, err
	}
	var commit *string
	if changed {
		commit, err = r.appendLocalJournal(ctx, tx, intent.journalCommand(), receipt, inputs)
		if err != nil {
			return nil, false, err
		}
		if commit == nil {
			return nil, false, ErrIncompatible
		}
	}
	if err = r.insertCommandReceipt(ctx, tx, intent.journalCommand(), receipt, commit); err != nil {
		return nil, false, err
	}
	if r.fail != nil && r.fail("before-data-state-commit") != nil {
		return nil, false, ErrUnknown
	}
	if ctx.Err() != nil || !s.DataWriteAllowed() || s.RecordContextCurrent(ctx) != nil {
		return nil, false, ErrUnknown
	}
	if err := r.commitSharedState(tx); err != nil {
		return nil, false, err
	}
	r.advanceLocalWriteProof(ctx, admission)
	if changed {
		r.publishState()
	}
	if r.fail != nil && r.fail("after-data-state-commit") != nil {
		return nil, false, ErrUnknown
	}
	return results, changed, nil
}

func (s *Session) requirePublishedReference(ctx context.Context, tx *sql.Tx, plan *RowPlan, row map[string]any, creating bool) error {
	scope, err := s.recordScope(ctx, plan)
	if err != nil {
		return err
	}
	entry, err := scope.source(row)
	if err != nil {
		return err
	}
	snapshot, err := entry.publisher.publishedEntity(ctx, tx, entry.source, row["source_id"].(string))
	if err != nil {
		return err
	}
	if creating {
		if snapshot.Status != "available" {
			return ErrConflict
		}
		target := s.dataPlan.rows[plan.spec.reference.target]
		found, err := s.ownedDataRow(ctx, tx, target, row["target_id"].(string))
		if err != nil {
			return err
		}
		if found == nil || found["deleted_at"] != nil {
			return ErrConflict
		}
		count, err := s.root.referenceTupleCount(ctx, tx, row)
		if err != nil {
			return err
		}
		if count != 0 {
			return ErrConflict
		}
	}
	return scope.check(ctx)
}
func (r *Root) referenceTupleCount(ctx context.Context, db *sql.Tx, row map[string]any) (int64, error) {
	var total int64
	for _, module := range r.definition.modules {
		for _, plan := range module.rows {
			if plan.spec.reference == nil {
				continue
			}
			var count int64
			if err := db.QueryRowContext(ctx, "SELECT count(*) FROM "+plan.source()+" WHERE source_kind=? AND lower(source_id)=lower(?) AND relation_type_key=? AND target_kind=? AND lower(target_id)=lower(?)",
				row["source_kind"], row["source_id"], row["relation_type_key"], row["target_kind"], row["target_id"]).Scan(&count); err != nil {
				return 0, err
			}
			total += count
		}
	}
	return total, nil
}

func (r *Root) requireCompatibleReferenceOwnership(ctx context.Context, tx *sql.Tx, id, domain, entityType string) error {
	for _, module := range r.definition.modules {
		for _, plan := range module.rows {
			if plan.spec.reference == nil {
				continue
			}
			var mismatched bool
			if err := tx.QueryRowContext(ctx, "SELECT EXISTS (SELECT 1 FROM "+plan.source()+
				" WHERE (lower(source_id)=lower(?) AND (source_domain_key<>? OR source_entity_type_key<>?))"+
				" OR (lower(target_id)=lower(?) AND (target_domain_key<>? OR target_entity_type_key<>?)))",
				id, domain, entityType, id, domain, entityType).Scan(&mismatched); err != nil || mismatched {
				return errors.Join(ErrIncompatible, err)
			}
		}
	}
	return nil
}
