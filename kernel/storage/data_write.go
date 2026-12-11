package storage

import (
	"bytes"
	"context"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func lookupDataIntent(ctx context.Context, db sqlQueryer, request string) (*dataIntent, error) {
	rows, err := queryRows(ctx, db, "SELECT * FROM plugin_data_write_intents WHERE request_id=? LIMIT 1", request)
	if err != nil || len(rows) == 0 {
		return nil, err
	}
	return decodeDataIntent(rows[0].(map[string]any))
}
func (s *Session) observeDataIntent(intent *dataIntent) (any, error) {
	switch intent.outcome {
	case "unknown":
		return nil, ErrUnknown
	case "rejected":
		switch *intent.errorCode {
		case "conflict":
			return nil, ErrConflict
		case "not_found":
			return nil, ErrNotFound
		case "forbidden":
			return nil, ErrForbidden
		default:
			return nil, errors.New(*intent.errorCode)
		}
	}
	results := make([]map[string]any, len(intent.commands))
	for i, command := range intent.commands {
		plan := s.dataPlan.rows[command.TypeKey]
		if plan == nil {
			return nil, ErrIncompatible
		}
		results[i] = map[string]any{plan.spec.idKey: command.EntityID, "revision": intent.revisions[i]}
	}
	if intent.batch {
		return results, nil
	}
	return results[0], nil
}

func (s *Session) protectDataIntent(ctx context.Context, intent *dataIntent) (*dataIntent, bool, error) {
	tx, err := s.root.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, false, err
	}
	defer tx.Rollback()
	if err := validateDataIntentBudget(tx); err != nil {
		return nil, false, err
	}
	existing, err := lookupDataIntent(ctx, tx, intent.request)
	if err != nil {
		return nil, false, err
	}
	if existing != nil {
		if existing.installation != intent.installation || existing.module != intent.module || !bytes.Equal(existing.body, intent.body) {
			return nil, false, ErrConflict
		}
		return existing, false, nil
	}
	var count, owned, size int64
	if err := tx.QueryRowContext(ctx, "SELECT count(*),coalesce(sum(installation_id=? AND module_key=?),0),coalesce(sum(body_size+coalesce(length(result_revisions),0)),0) FROM plugin_data_write_intents", s.installation, s.owner).Scan(&count, &owned, &size); err != nil {
		return nil, false, err
	}
	if count >= 4096 || owned >= 128 || size+int64(len(intent.body)) > maxDataIntentBytes {
		return nil, false, ErrBodyTooLarge
	}
	if _, err := tx.ExecContext(ctx, "INSERT INTO plugin_data_write_intents(request_id,installation_id,module_key,body_size,body,created_at,outcome) VALUES(?,?,?,?,?,?,'unknown')", intent.request, s.installation, s.owner, len(intent.body), intent.body, intent.created); err != nil {
		return nil, false, err
	}
	if err := s.dataWriteGuard(ctx, tx); err != nil {
		return nil, false, err
	}
	if err := tx.Commit(); err != nil {
		return nil, false, errors.Join(ErrUnknown, err)
	}
	if s.root.fail != nil && s.root.fail("after-data-intent-commit") != nil {
		return nil, false, ErrUnknown
	}
	return intent, true, nil
}
func dataRejectionCode(err error) string {
	if errors.Is(err, ErrUnknown) {
		return ""
	}
	for _, candidate := range []struct {
		err  error
		code string
	}{{ErrConflict, "conflict"}, {ErrNotFound, "not_found"}, {ErrForbidden, "forbidden"}} {
		if errors.Is(err, candidate.err) {
			return candidate.code
		}
	}
	if slices.Contains(dataRejections, err.Error()) {
		return err.Error()
	}
	return ""
}

func (s *Session) resolveDataIntent(ctx context.Context, intent *dataIntent, revisions []int64, rejection string) error {
	if err := s.dataWriteGuard(ctx, s.root.db["runtime"]); err != nil {
		return err
	}
	outcome := "confirmed"
	var revision, resultBody, errorCode any
	if rejection != "" {
		if !slices.Contains(dataRejections, rejection) {
			return ErrIncompatible
		}
		outcome, errorCode = "rejected", rejection
	} else {
		if !validDataResults(intent.commands, revisions) {
			return ErrIncompatible
		}
		if intent.batch {
			body, err := dataResultBody(revisions)
			if err != nil {
				return err
			}
			resultBody = body
		} else {
			revision = revisions[0]
		}
	}
	tx, err := s.root.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := validateDataIntentBudget(tx); err != nil {
		return err
	}
	old, err := lookupDataIntent(ctx, tx, intent.request)
	if err != nil || old == nil || old.outcome != "unknown" || old.installation != s.installation || old.module != s.owner || old.created != intent.created || !bytes.Equal(old.body, intent.body) {
		return errors.Join(ErrIncompatible, err)
	}
	var size int64
	if err := tx.QueryRowContext(ctx, "SELECT coalesce(sum(body_size+coalesce(length(result_revisions),0)),0) FROM plugin_data_write_intents").Scan(&size); err != nil {
		return err
	}
	if body, ok := resultBody.([]byte); ok && size+int64(len(body)) > maxDataIntentBytes {
		return ErrBodyTooLarge
	}
	result, err := tx.ExecContext(ctx, "UPDATE plugin_data_write_intents SET outcome=?,result_revision=?,result_revisions=?,error_code=? WHERE request_id=? AND installation_id=? AND module_key=? AND outcome='unknown' AND body=? AND created_at=?", outcome, revision, resultBody, errorCode, intent.request, s.installation, s.owner, intent.body, intent.created)
	if err != nil {
		return err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return ErrConflict
	}
	if err := s.dataWriteGuard(ctx, tx); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if s.root.fail != nil && s.root.fail("after-data-result-commit") != nil {
		return ErrUnknown
	}
	return nil
}

func (s *Session) writeRecords(ctx context.Context, request string, commands []RecordMutation, batch bool) (any, bool, error) {
	if contract.IsReadOnly(ctx) || !s.DataWriteAllowed() {
		return nil, false, ErrForbidden
	}
	if !contract.IsID(request) {
		return nil, false, errors.New("invalid_argument")
	}
	body, err := encodeDataCommands(commands, batch)
	if err != nil {
		return nil, false, err
	}
	frozen, isBatch, err := decodeDataCommands(body)
	if err != nil {
		return nil, false, err
	}
	for _, command := range frozen {
		plan, err := s.writeRecordPlan(command.TypeKey)
		if err != nil {
			return nil, false, err
		}
		for field := range command.Values {
			if _, ok := plan.spec.fields[field]; !ok {
				return nil, false, errors.New("invalid_argument")
			}
		}
	}
	types := make([]string, len(frozen))
	for i, command := range frozen {
		types[i] = command.TypeKey
	}
	ctx, err = s.PrepareRecordContext(ctx, types...)
	if err != nil {
		return nil, false, err
	}
	r := s.root
	if err := r.beginSharedWrite(ctx); err != nil {
		return nil, false, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.dataWriteGuard(ctx, r.db["runtime"]); err != nil {
		return nil, false, err
	}
	if err := s.requireRecordIntentStore(ctx, request, true); err != nil {
		return nil, false, err
	}
	now := time.Now().UTC().Unix()
	if now < 0 || now > maxSQLTime {
		return nil, false, ErrIncompatible
	}
	intent := &dataIntent{request: request, installation: s.installation, module: s.owner, body: body, created: now, commands: frozen, batch: isBatch, outcome: "unknown"}
	stored, err := s.lookupRecordReceipt(ctx, r.db["state"], intent)
	if err != nil {
		return nil, false, err
	}
	if stored != nil {
		intent.outcome, intent.revisions, intent.errorCode = stored.Outcome, stored.Revisions, stored.Error
		value, err := s.observeDataIntent(intent)
		return value, false, err
	}
	retained, fresh, err := s.protectDataIntent(ctx, intent)
	if err != nil {
		return nil, false, err
	}
	if !fresh {
		if err := s.dataWriteGuard(ctx, r.db["runtime"]); err != nil {
			return nil, false, ErrUnknown
		}
		retained, err = s.verifiedDataIntent(ctx, retained)
		if err != nil {
			return nil, false, err
		}
		value, err := s.observeDataIntent(retained)
		return value, false, err
	}
	results, changed, writeErr := s.commitRecordPlan(ctx, intent)
	if writeErr != nil {
		code := dataRejectionCode(writeErr)
		if code == "" {
			return nil, false, errors.Join(ErrUnknown, writeErr)
		}
		if err := s.recordDataRejection(ctx, intent, code); err != nil {
			return nil, false, errors.Join(ErrUnknown, err)
		}
		if err := s.resolveDataIntent(ctx, intent, nil, code); err != nil {
			return nil, false, errors.Join(ErrUnknown, err)
		}
		return nil, false, writeErr
	}
	revisions := make([]int64, len(results))
	for i, result := range results {
		revision, ok := sqlInteger(result["revision"])
		if !ok {
			return nil, false, ErrUnknown
		}
		revisions[i] = revision
	}
	if err := s.resolveDataIntent(ctx, intent, revisions, ""); err != nil {
		return nil, false, errors.Join(ErrUnknown, err)
	}
	if err := s.dataWriteGuard(ctx, s.root.db["runtime"]); err != nil {
		return nil, false, ErrUnknown
	}
	if batch {
		return results, changed, nil
	}
	return results[0], changed, nil
}

// Called with the Root write lock. Uncommitted requests in either journal reserve the ID.
func (s *Session) requireRecordIntentStore(ctx context.Context, request string, typed bool) error {
	if s.dataPlan == nil {
		return nil
	}
	query := "SELECT EXISTS(SELECT 1 FROM plugin_data_write_intents WHERE request_id=? AND installation_id=? AND module_key=?)"
	args := []any{request, s.installation, s.owner}
	if typed {
		query = "SELECT EXISTS(SELECT 1 FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key='platform' AND substr(logical_path,1,length(?))=?)"
		prefix := s.flexibleRecordPrefix()
		args = []any{request, s.installation, prefix, prefix}
	}
	var found bool
	if err := s.root.db["runtime"].QueryRowContext(ctx, query, args...).Scan(&found); err != nil {
		return err
	}
	if found {
		return ErrConflict
	}
	return nil
}

func (s *Session) WriteRecord(ctx context.Context, operation string, request RecordWriteRequest) (any, bool, error) {
	if !s.hasTypedRecord(request.TypeKey) {
		return s.writeFlexibleRecord(ctx, operation, request)
	}
	if request.Replace {
		return nil, false, errors.New("invalid_argument")
	}
	values := request.Values
	if (operation == "delete" || operation == "restore") && values == nil {
		values = map[string]any{}
	}
	return s.writeRecords(ctx, request.RequestID, []RecordMutation{{Operation: operation, TypeKey: request.TypeKey, EntityID: request.EntityID, ExpectedRevision: request.ExpectedRevision, Values: values}}, false)
}
func (s *Session) CommitRecords(ctx context.Context, request RecordCommitRequest) (any, bool, error) {
	if len(request.Mutations) == 0 {
		return nil, false, errors.New("invalid_argument")
	}
	typed := s.hasTypedRecord(request.Mutations[0].TypeKey)
	for _, mutation := range request.Mutations {
		if s.hasTypedRecord(mutation.TypeKey) != typed || typed && mutation.Replace {
			return nil, false, errors.New("invalid_argument")
		}
	}
	if !typed {
		return s.commitFlexibleRecords(ctx, request)
	}
	return s.writeRecords(ctx, request.RequestID, request.Mutations, true)
}

func (s *Session) PendingRecordWrites(ctx context.Context) ([]string, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	flexible, err := s.flexibleRecordFiles().pendingFileWritesLocked(ctx)
	if err != nil || s.dataPlan == nil {
		return flexible, err
	}
	if err := s.dataIntentGuard(ctx, r.db["runtime"]); err != nil {
		return nil, err
	}
	if err := validateDataIntentBudget(r.db["runtime"]); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT request_id FROM plugin_data_write_intents WHERE installation_id=? AND module_key=? ORDER BY created_at,request_id", s.installation, s.owner)
	if err != nil {
		return nil, err
	}
	ids := make([]string, len(rows))
	for i, raw := range rows {
		id, ok := raw.(map[string]any)["request_id"].(string)
		if !ok || !contract.IsID(id) {
			return nil, ErrIncompatible
		}
		ids[i] = id
	}
	if err := s.dataIntentGuard(ctx, s.root.db["runtime"]); err != nil {
		return nil, err
	}
	return append(ids, flexible...), nil
}
func (s *Session) RecordWriteOutcome(ctx context.Context, request string) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.dataPlan == nil {
		return s.flexibleRecordOutcomeLocked(ctx, request)
	}
	if err := s.dataIntentGuard(ctx, s.root.db["runtime"]); err != nil {
		return nil, err
	}
	if !contract.IsID(request) {
		return nil, errors.New("invalid_argument")
	}
	if err := validateDataIntentBudget(r.db["runtime"]); err != nil {
		return nil, err
	}
	intent, err := lookupDataIntent(ctx, r.db["runtime"], request)
	if err != nil {
		return nil, err
	}
	if intent == nil || intent.installation != s.installation || intent.module != s.owner {
		return s.flexibleRecordOutcomeLocked(ctx, request)
	}
	intent, err = s.verifiedDataIntent(ctx, intent)
	if err != nil {
		return nil, err
	}
	var result any
	if intent.outcome == "confirmed" {
		if intent.batch {
			result = intent.revisions
		} else {
			result, err = s.observeDataIntent(intent)
			if err != nil {
				return nil, err
			}
		}
	}
	report := map[string]any{"requestId": request, "createdAt": formatSQLTime(intent.created), "outcome": intent.outcome, "result": result, "error": intent.errorCode}
	if intent.batch {
		values := make([]any, len(intent.commands))
		for i, command := range intent.commands {
			values[i] = command.value()
		}
		report["operation"], report["mutations"] = "commit", values
	} else {
		for key, value := range intent.commands[0].value() {
			report[key] = value
		}
	}
	encoded, err := contract.MarshalJSON(report)
	if err != nil || len(encoded) > maxRecordReplyBytes {
		return nil, ErrBodyTooLarge
	}
	if err := s.dataIntentGuard(ctx, s.root.db["runtime"]); err != nil {
		return nil, err
	}
	return report, nil
}
func (s *Session) ForgetRecordWrite(ctx context.Context, request string) error {
	if s.dataPlan != nil {
		if err := s.forgetTypedRecordWrite(ctx, request); !errors.Is(err, ErrNotFound) {
			return err
		}
	}
	return s.forgetFlexibleRecordWrite(ctx, request)
}

func (s *Session) forgetTypedRecordWrite(ctx context.Context, request string) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.dataWriteGuard(ctx, s.root.db["runtime"]); err != nil {
		return err
	}
	if !contract.IsID(request) {
		return errors.New("invalid_argument")
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := validateDataIntentBudget(tx); err != nil {
		return err
	}
	intent, err := lookupDataIntent(ctx, tx, request)
	if err != nil {
		return err
	}
	if intent == nil || intent.installation != s.installation || intent.module != s.owner {
		return ErrNotFound
	}
	verified, err := s.verifiedDataIntent(ctx, intent)
	if err != nil {
		return err
	}
	if verified.outcome == "unknown" {
		return ErrConflict
	}
	var revision, revisions any
	if intent.revisions != nil {
		if intent.batch {
			body, err := dataResultBody(intent.revisions)
			if err != nil {
				return err
			}
			revisions = body
		} else {
			revision = intent.revisions[0]
		}
	}
	result, err := tx.ExecContext(ctx, "DELETE FROM plugin_data_write_intents WHERE request_id=? AND installation_id=? AND module_key=? AND body=? AND created_at=? AND outcome=? AND result_revision IS ? AND result_revisions IS ? AND error_code IS ?", request, s.installation, s.owner, intent.body, intent.created, intent.outcome, revision, revisions, intent.errorCode)
	if err != nil {
		return err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return ErrConflict
	}
	if err := s.dataWriteGuard(ctx, tx); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}
