package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type platformIntent struct {
	request, device, operation string
	body                       []byte
	created                    int64
}

func (i *platformIntent) command() journalCommand {
	return journalCommand{request: i.request, module: "platform", fingerprint: recordRequestFingerprint("platform/"+i.device, i.operation, i.body), created: i.created}
}
func (i *platformIntent) validate() error {
	if !contract.IsID(i.request) || !pluginDevicePattern.MatchString(i.device) || i.created < 0 || i.created > maxSQLTime || len(i.body) < 1 || len(i.body) > 32768 {
		return ErrIncompatible
	}
	var original any
	switch i.operation {
	case "workspace":
		var request WorkspaceChange
		if contract.Decode(i.body, &request) != nil || request.RequestID != i.request || validateWorkspaceChange(request) != nil {
			return ErrIncompatible
		}
		original = request
	case "preferences":
		var request WorkspacePreferences
		if contract.Decode(i.body, &request) != nil || request.ID == nil || !validWorkspacePreferences(request) || request.Revision >= maxSafeInteger {
			return ErrIncompatible
		}
		original = request
	default:
		return ErrIncompatible
	}
	canonical, err := canonicalStoredJSON(original, 32768)
	if err != nil || !bytes.Equal(i.body, canonical) {
		return ErrIncompatible
	}
	return nil
}
func platformIntentFromRow(row map[string]any) (*platformIntent, error) {
	i := &platformIntent{}
	var ok bool
	i.request, ok = row["request_id"].(string)
	if !ok {
		return nil, ErrIncompatible
	}
	i.device, ok = row["device_key"].(string)
	if !ok {
		return nil, ErrIncompatible
	}
	i.operation, ok = row["operation_key"].(string)
	if !ok {
		return nil, ErrIncompatible
	}
	source, ok := row["input_json"].(string)
	if !ok {
		return nil, ErrIncompatible
	}
	i.body = []byte(source)
	i.created, ok = sqlInteger(row["created_at"])
	if !ok {
		return nil, ErrIncompatible
	}
	if err := i.validate(); err != nil {
		return nil, err
	}
	if row["request_fingerprint"] != i.command().fingerprint {
		return nil, ErrIncompatible
	}
	return i, nil
}
func validatePlatformIntentBudget(db sqlQueryer) error {
	rows, err := schemaRows(db, "SELECT device_key,length(CAST(input_json AS BLOB)) AS bytes FROM platform_command_intents")
	if err != nil || len(rows) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	owners, total := map[string]int{}, int64(0)
	for _, raw := range rows {
		row := raw.(map[string]any)
		device, ok := row["device_key"].(string)
		size, valid := sqlInteger(row["bytes"])
		if !ok || !pluginDevicePattern.MatchString(device) || !valid || size < 1 || size > 32768 {
			return ErrIncompatible
		}
		owners[device]++
		total += size
		if owners[device] > 128 || total > 40*1024*1024 {
			return ErrIncompatible
		}
	}
	return nil
}
func validatePlatformIntents(db sqlQueryer) error {
	if err := validatePlatformIntentBudget(db); err != nil {
		return err
	}
	rows, err := schemaRows(db, "SELECT * FROM platform_command_intents")
	if err != nil {
		return err
	}
	for _, raw := range rows {
		if _, err := platformIntentFromRow(raw.(map[string]any)); err != nil {
			return err
		}
	}
	return nil
}
func (r *Root) platformCommandGuard(ctx context.Context, runtime interface{ QueryRow(string, ...any) *sql.Row }) error {
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	return requireOpenStore(runtime)
}
func readPlatformIntent(ctx context.Context, db sqlQueryer, request string) (*platformIntent, error) {
	rows, err := queryRows(ctx, db, "SELECT * FROM platform_command_intents WHERE request_id=?", request)
	if err != nil || len(rows) == 0 {
		return nil, err
	}
	if len(rows) != 1 {
		return nil, ErrIncompatible
	}
	return platformIntentFromRow(rows[0].(map[string]any))
}
func (r *Root) platformReceipt(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, i *platformIntent) (*commandReceipt, error) {
	command := i.command()
	receipt, err := r.lookupCommandReceipt(ctx, db, command)
	if err != nil || receipt == nil {
		return receipt, err
	}
	if receipt.Outcome == "confirmed" && (i.operation == "workspace" && receipt.Workspace == nil || i.operation == "preferences" && receipt.Preferences == nil) {
		return nil, ErrIncompatible
	}
	return receipt, nil
}

// The Root writer is held; an existing unresolved intent is inspected, never executed again.
func (r *Root) beginPlatformCommand(ctx context.Context, i *platformIntent) (*commandReceipt, bool, error) {
	if err := i.validate(); err != nil {
		return nil, false, err
	}
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return nil, false, err
	}
	receipt, err := r.platformReceipt(ctx, r.db["state"], i)
	if err != nil || receipt != nil {
		return receipt, false, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, false, err
	}
	defer tx.Rollback()
	if err = validatePlatformIntentBudget(tx); err != nil {
		return nil, false, err
	}
	prior, err := readPlatformIntent(ctx, tx, i.request)
	if err != nil {
		return nil, false, err
	}
	if prior != nil {
		if prior.device != i.device || prior.operation != i.operation || !bytes.Equal(prior.body, i.body) {
			return nil, false, ErrConflict
		}
		return nil, false, ErrUnknown
	}
	var count, owned, bytes int64
	if err = tx.QueryRowContext(ctx, "SELECT count(*),COALESCE(SUM(length(CAST(input_json AS BLOB))),0),COALESCE(SUM(CASE WHEN device_key=? THEN 1 ELSE 0 END),0) FROM platform_command_intents", i.device).Scan(&count, &bytes, &owned); err != nil {
		return nil, false, err
	}
	if count >= 4096 || owned >= 128 || bytes+int64(len(i.body)) > 40*1024*1024 {
		return nil, false, ErrBodyTooLarge
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO platform_command_intents VALUES(?,?,?,?,?,?)", i.request, i.device, i.operation, string(i.body), i.command().fingerprint, i.created); err != nil {
		return nil, false, err
	}
	if err = r.platformCommandGuard(ctx, tx); err != nil {
		return nil, false, err
	}
	if err = tx.Commit(); err != nil {
		return nil, false, errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("after-platform-intent-commit") != nil {
		return nil, false, ErrUnknown
	}
	return nil, true, nil
}
func platformRejection(err error) string {
	if errors.Is(err, ErrUnknown) {
		return ""
	}
	for _, known := range []error{ErrConflict, ErrNotFound, ErrForbidden, ErrBodyTooLarge} {
		if errors.Is(err, known) {
			return known.Error()
		}
	}
	if err != nil && slices.Contains(dataRejections, err.Error()) {
		return err.Error()
	}
	return ""
}
func (r *Root) retainPlatformRejection(ctx context.Context, i *platformIntent, resultErr *error) {
	code := platformRejection(*resultErr)
	if code == "" {
		return
	}
	err := func() error {
		if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
			return err
		}
		tx, err := r.db["state"].BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		defer tx.Rollback()
		if err := r.guardState(ctx, tx); err != nil {
			return err
		}
		existing, err := r.platformReceipt(ctx, tx, i)
		if err != nil {
			return err
		}
		if existing != nil {
			if existing.Outcome != "rejected" || existing.Error == nil || *existing.Error != code {
				return ErrIncompatible
			}
			return nil
		}
		if err := r.insertCommandReceipt(ctx, tx, i.command(), commandReceipt{Outcome: "rejected", Error: &code}, nil); err != nil {
			return err
		}
		if err := r.guardState(ctx, tx); err != nil {
			return err
		}
		if err := r.commitSharedState(tx); err != nil {
			return err
		}
		return nil
	}()
	if err != nil {
		*resultErr = errors.Join(ErrUnknown, *resultErr, err)
	}
}
func (r *Root) captureJournalInputs(ctx context.Context, db sqlQueryer, inputs []journalRow) ([]journalRow, error) {
	for index := range inputs {
		before, err := r.captureJournalRow(ctx, db, inputs[index].wire, inputs[index].id)
		if err != nil {
			return nil, err
		}
		inputs[index].before = before
	}
	return inputs, nil
}

type PlatformCommandSummary struct {
	RequestID string `json:"requestId"`
	Operation string `json:"operation"`
	CreatedAt int64  `json:"createdAt"`
	Outcome   string `json:"outcome"`
}

func (r *Root) PendingPlatformCommands(ctx context.Context, device string) ([]PlatformCommandSummary, error) {
	if !pluginDevicePattern.MatchString(device) {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return nil, err
	}
	if err := validatePlatformIntentBudget(r.db["runtime"]); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT * FROM platform_command_intents WHERE device_key=? ORDER BY created_at,request_id LIMIT 129", device)
	if err != nil || len(rows) > 128 {
		return nil, errors.Join(ErrIncompatible, err)
	}
	result := make([]PlatformCommandSummary, 0, len(rows))
	for _, raw := range rows {
		i, err := platformIntentFromRow(raw.(map[string]any))
		if err != nil {
			return nil, err
		}
		receipt, err := r.platformReceipt(ctx, r.db["state"], i)
		if err != nil {
			return nil, err
		}
		outcome := "unknown"
		if receipt != nil {
			outcome = receipt.Outcome
		}
		result = append(result, PlatformCommandSummary{i.request, i.operation, i.created, outcome})
	}
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return nil, err
	}
	return result, nil
}
func (r *Root) PlatformCommandOutcome(ctx context.Context, device, request string) (map[string]any, error) {
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(request) {
		return nil, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return nil, err
	}
	if err := validatePlatformIntentBudget(r.db["runtime"]); err != nil {
		return nil, err
	}
	i, err := readPlatformIntent(ctx, r.db["runtime"], request)
	if err != nil {
		return nil, err
	}
	if i == nil || i.device != device {
		return nil, nil
	}
	receipt, err := r.platformReceipt(ctx, r.db["state"], i)
	if err != nil {
		return nil, err
	}
	var input map[string]any
	if err := contract.Decode(i.body, &input); err != nil {
		return nil, err
	}
	out := map[string]any{"requestId": i.request, "operation": i.operation, "input": input, "createdAt": i.created, "outcome": "unknown", "result": nil, "error": nil}
	if receipt != nil {
		out["outcome"], out["error"] = receipt.Outcome, receipt.Error
		if receipt.Workspace != nil {
			out["result"] = receipt.Workspace
		} else if receipt.Preferences != nil {
			out["result"] = receipt.Preferences
		}
	}
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return nil, err
	}
	return out, nil
}
func (r *Root) ForgetPlatformCommand(ctx context.Context, device, request string) error {
	if contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	if !pluginDevicePattern.MatchString(device) || !contract.IsID(request) {
		return errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.platformCommandGuard(ctx, r.db["runtime"]); err != nil {
		return err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	i, err := readPlatformIntent(ctx, tx, request)
	if err != nil {
		return err
	}
	if i == nil || i.device != device {
		return ErrNotFound
	}
	receipt, err := r.platformReceipt(ctx, r.db["state"], i)
	if err != nil {
		return err
	}
	if receipt == nil {
		return ErrConflict
	}
	result, err := tx.ExecContext(ctx, "DELETE FROM platform_command_intents WHERE request_id=? AND device_key=? AND request_fingerprint=? AND input_json=?", i.request, device, i.command().fingerprint, string(i.body))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.Join(ErrConflict, err)
	}
	if err := r.platformCommandGuard(ctx, tx); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}
func newPlatformIntent(request, device, operation string, input any) (*platformIntent, error) {
	body, err := canonicalStoredJSON(input, 32768)
	if err != nil {
		return nil, err
	}
	i := &platformIntent{request: request, device: device, operation: operation, body: body, created: time.Now().Unix()}
	if err := i.validate(); err != nil {
		return nil, err
	}
	return i, nil
}

func platformCommandError(code string) error {
	for _, known := range []error{ErrConflict, ErrNotFound, ErrForbidden, ErrBodyTooLarge} {
		if code == known.Error() {
			return known
		}
	}
	return errors.New(code)
}
