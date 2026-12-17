package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"maps"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type journalCommand struct {
	request, module, fingerprint string
	created                      int64
	syncRule                     string
}

func (intent *dataIntent) journalCommand() journalCommand {
	return journalCommand{request: intent.request, module: intent.module, fingerprint: recordRequestFingerprint(intent.installation, intent.module, intent.body), created: intent.created}
}

type commandReceipt struct {
	Outcome     string                `json:"outcome"`
	Revisions   []int64               `json:"revisions"`
	Workspace   map[string]string     `json:"workspace"`
	Preferences *WorkspacePreferences `json:"preferences"`
	Error       *string               `json:"error"`
	FileVersion *fileCommitReceipt    `json:"fileVersion,omitempty"`
}

func decodeCommandReceipt(source []byte) (*commandReceipt, error) {
	var receipt commandReceipt
	if len(source) > 8192 || contract.Decode(source, &receipt) != nil {
		return nil, ErrIncompatible
	}
	if receipt.Outcome == "confirmed" {
		forms := 0
		if receipt.Revisions != nil {
			forms++
			if len(receipt.Revisions) < 1 || len(receipt.Revisions) > 32 {
				return nil, ErrIncompatible
			}
			for _, revision := range receipt.Revisions {
				if revision < 1 || revision > maxSafeInteger {
					return nil, ErrIncompatible
				}
			}
		}
		if receipt.Workspace != nil {
			forms++
			w := receipt.Workspace
			if len(w) != 3 || !bareHashPattern.MatchString(w["state"]) || w["workspaceId"] != "" && !contract.IsID(w["workspaceId"]) || w["panelId"] != "" && (!contract.IsID(w["panelId"]) || w["workspaceId"] == "") {
				return nil, ErrIncompatible
			}
			for _, key := range []string{"state", "workspaceId", "panelId"} {
				if _, found := w[key]; !found {
					return nil, ErrIncompatible
				}
			}
		}
		if receipt.Preferences != nil {
			forms++
			p := receipt.Preferences
			if p.ID == nil || p.Revision < 1 || !validWorkspacePreferences(*p) {
				return nil, ErrIncompatible
			}
		}
		if receipt.FileVersion != nil {
			if receipt.FileVersion.Control.validate() != nil || receipt.FileVersion.Created < 0 || receipt.FileVersion.Created > maxSQLTime || receipt.FileVersion.Previous != nil && !contract.IsID(*receipt.FileVersion.Previous) {
				return nil, ErrIncompatible
			}
			forms++
		}
		if forms != 1 || receipt.Error != nil {
			return nil, ErrIncompatible
		}
	} else if receipt.Outcome != "rejected" || receipt.Revisions != nil || receipt.Workspace != nil || receipt.Preferences != nil || receipt.Error == nil || !slices.Contains(append(slices.Clone(dataRejections), "body_too_large"), *receipt.Error) {
		return nil, ErrIncompatible
	}
	canonical, err := canonicalReceiptJSON(receipt)
	if err != nil || !bytes.Equal(source, canonical) {
		return nil, ErrIncompatible
	}
	return &receipt, nil
}
func (s *Session) lookupRecordReceipt(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, intent *dataIntent) (*commandReceipt, error) {
	receipt, err := s.root.lookupCommandReceipt(ctx, db, intent.journalCommand())
	if err != nil {
		return nil, err
	}
	if receipt != nil && receipt.Outcome == "confirmed" && !validDataResults(intent.commands, receipt.Revisions) {
		return nil, ErrIncompatible
	}
	return receipt, nil
}
func (r *Root) lookupCommandReceipt(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, command journalCommand) (*commandReceipt, error) {
	var module, fingerprint, result string
	err := db.QueryRowContext(ctx, "SELECT owner_domain_key,request_fingerprint,result_json FROM local_command_receipts WHERE device_id=? AND request_id=?", r.localDeviceID, command.request).Scan(&module, &fingerprint, &result)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if module != command.module || fingerprint != command.fingerprint {
		return nil, ErrConflict
	}
	return decodeCommandReceipt([]byte(result))
}

func (r *Root) validateLocalReceipts(db stateReader) error {
	rows, err := db.QueryContext(context.Background(), "SELECT device_id,request_id,owner_domain_key,request_fingerprint,result_json,created_at FROM local_command_receipts")
	if err != nil {
		return err
	}
	defer rows.Close()
	for rows.Next() {
		var device, request, owner, fingerprint, result string
		var stamp int64
		if err := rows.Scan(&device, &request, &owner, &fingerprint, &result, &stamp); err != nil {
			return err
		}
		if device != r.localDeviceID || !contract.IsID(request) || !contract.PluginKey(owner) || !bareHashPattern.MatchString(fingerprint) || stamp < 0 || stamp > maxSQLTime {
			return ErrIncompatible
		}
		if _, err := decodeCommandReceipt([]byte(result)); err != nil {
			return err
		}
	}
	return rows.Err()
}

func (s *Session) verifiedDataIntent(ctx context.Context, intent *dataIntent) (*dataIntent, error) {
	receipt, err := s.root.lookupCommandReceipt(ctx, s.root.db["state"], intent.journalCommand())
	if err != nil {
		return nil, err
	}
	if receipt == nil {
		if intent.outcome != "unknown" {
			return nil, ErrIncompatible
		}
		return intent, nil
	}
	if receipt.Outcome == "confirmed" && !validDataResults(intent.commands, receipt.Revisions) {
		return nil, ErrIncompatible
	}
	if intent.outcome != "unknown" && (intent.outcome != receipt.Outcome || !slices.Equal(intent.revisions, receipt.Revisions) || !sameText(intent.errorCode, receipt.Error)) {
		return nil, ErrIncompatible
	}
	confirmed := *intent
	confirmed.outcome = receipt.Outcome
	confirmed.revisions = receipt.Revisions
	confirmed.errorCode = receipt.Error
	return &confirmed, nil
}
func (r *Root) insertCommandReceipt(ctx context.Context, tx *sql.Tx, command journalCommand, receipt commandReceipt, _ *string) error {
	if err := r.RequireRuntime(); err != nil {
		return err
	}
	encoded, err := canonicalReceiptJSON(receipt)
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO local_command_receipts(device_id,request_id,owner_domain_key,request_fingerprint,result_json,created_at) VALUES(?,?,?,?,?,?)", r.localDeviceID, command.request, command.module, command.fingerprint, string(encoded), command.created)
	return err
}

func (s *Session) recordDataRejection(ctx context.Context, intent *dataIntent, code string) error {
	if !slices.Contains(dataRejections, code) {
		return ErrIncompatible
	}
	r := s.root
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	existing, err := s.lookupRecordReceipt(ctx, tx, intent)
	if err != nil {
		return err
	}
	if existing != nil {
		if existing.Outcome != "rejected" || existing.Error == nil || *existing.Error != code {
			return ErrIncompatible
		}
		return nil
	}
	if err = r.insertCommandReceipt(ctx, tx, intent.journalCommand(), commandReceipt{Outcome: "rejected", Error: &code}, nil); err != nil {
		return err
	}
	if !s.DataWriteAllowed() || s.RecordContextCurrent(ctx) != nil {
		return ErrForbidden
	}
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	if err = r.commitSharedState(tx); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

type journalRow struct {
	patch    *syncv1.RecordPatch
	wire, id string
	before   *contract.Mutation
	check    bool
}

func (s *Session) journalRecordInputs(ctx context.Context, tx *sql.Tx, command RecordMutation) ([]journalRow, error) {
	rows := []journalRow{{wire: s.owner + ":" + command.TypeKey, id: command.EntityID, check: command.Operation == "check"}}
	if command.Operation == "patch" {
		rows[0].patch = &syncv1.RecordPatch{ReadHeads: command.ReadHeads, Fields: slices.Sorted(maps.Keys(command.Values))}
	}
	if command.Operation == "create" {
		rows = append(rows, journalRow{wire: "platform:entity-ownership", id: command.EntityID})
	}
	return s.root.captureJournalInputs(ctx, tx, rows)
}

func (s *Session) resultsFromRecordReceipt(intent *dataIntent, receipt *commandReceipt) ([]map[string]any, error) {
	if receipt.Outcome == "rejected" {
		return nil, errors.New(*receipt.Error)
	}
	if !validDataResults(intent.commands, receipt.Revisions) {
		return nil, ErrIncompatible
	}
	results := make([]map[string]any, len(intent.commands))
	for i, command := range intent.commands {
		plan, err := s.writeRecordPlan(command.TypeKey)
		if err != nil {
			return nil, err
		}
		results[i] = map[string]any{plan.spec.idKey: command.EntityID, "revision": receipt.Revisions[i]}
	}
	return results, nil
}
func receiptForRecordResults(results []map[string]any) (commandReceipt, error) {
	receipt := commandReceipt{Outcome: "confirmed", Revisions: make([]int64, len(results))}
	for i, result := range results {
		revision, ok := sqlInteger(result["revision"])
		if !ok {
			return commandReceipt{}, ErrIncompatible
		}
		receipt.Revisions[i] = revision
	}
	return receipt, nil
}

func recordRequestFingerprint(installation, module string, body []byte) string {
	raw, _ := json.Marshal([]string{installation, module, string(body)})
	return digest(raw)
}

func canonicalReceiptJSON(value any) ([]byte, error) {
	return canonicalStoredJSON(value, 8192)
}

func canonicalStoredJSON(value any, maximum int) ([]byte, error) {
	raw, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	var decoded map[string]any
	if err = contract.Decode(raw, &decoded); err != nil {
		return nil, err
	}
	result, err := contract.CanonicalJSON(decoded)
	if err != nil || len(result) > maximum {
		return nil, ErrBodyTooLarge
	}
	return result, nil
}
