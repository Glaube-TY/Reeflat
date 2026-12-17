package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxDataInputBytes = 7168
const maxDataIntentBytes int64 = 8 * 1024 * 1024

var dataRejections = []string{"invalid_argument", "not_found", "conflict", "forbidden", "capability_unavailable"}

type RecordMutation struct {
	ReadHeads        map[string]string `json:"readHeads,omitempty"`
	Operation        string            `json:"operation"`
	TypeKey          string            `json:"typeKey"`
	EntityID         string            `json:"entityId"`
	ExpectedRevision int64             `json:"expectedRevision"`
	Values           map[string]any    `json:"values"`
	Replace          bool              `json:"replace,omitempty"`
}
type RecordWriteRequest struct {
	ReadHeads        map[string]string `json:"readHeads,omitempty"`
	RequestID        string            `json:"requestId"`
	TypeKey          string            `json:"typeKey"`
	EntityID         string            `json:"entityId"`
	ExpectedRevision int64             `json:"expectedRevision,omitempty"`
	Values           map[string]any    `json:"values,omitempty"`
	Replace          bool              `json:"replace,omitempty"`
}
type RecordCommitRequest struct {
	RequestID string           `json:"requestId"`
	Mutations []RecordMutation `json:"mutations"`
}

func (m RecordMutation) value() map[string]any {
	body := map[string]any{"operation": m.Operation, "typeKey": m.TypeKey, "entityId": m.EntityID, "expectedRevision": m.ExpectedRevision, "values": m.Values}
	if m.Replace {
		body["replace"] = true
	}
	if m.ReadHeads != nil {
		heads := map[string]any{}
		for key, head := range m.ReadHeads {
			heads[key] = head
		}
		body["readHeads"] = heads
	}
	return body
}
func (m RecordMutation) validate(batch bool) error {
	if m.Operation == "patch" {
		if batch || len(m.Values) == 0 || len(m.ReadHeads) == 0 || len(m.ReadHeads) > 256 {
			return errors.New("invalid_argument")
		}
		for name := range m.Values {
			if _, ok := m.ReadHeads[name]; !ok {
				return errors.New("invalid_argument")
			}
		}
		for name, head := range m.ReadHeads {
			if !flexibleRecordKey(name) || flexibleRecordMetadata(name) || head != "" && !contract.IsID(head) {
				return errors.New("invalid_argument")
			}
		}
	} else if m.ReadHeads != nil {
		return errors.New("invalid_argument")
	}
	if m.Replace && m.Operation != "update" || !flexibleTypeKey(m.TypeKey) || !contract.IsID(m.EntityID) || m.ExpectedRevision < 0 || m.ExpectedRevision > maxSafeInteger ||
		(m.Operation == "create" || m.Operation == "patch") != (m.ExpectedRevision == 0) ||
		!slices.Contains([]string{"create", "update", "patch", "delete", "restore", "check"}, m.Operation) || !batch && m.Operation == "check" ||
		m.Values == nil || len(m.Values) > 32 || (m.Operation == "delete" || m.Operation == "check" || !batch && m.Operation == "restore") && len(m.Values) != 0 {
		return errors.New("invalid_argument")
	}
	return flexibleRecordValues(m.Values)
}

type dataIntent struct {
	request, installation, module, outcome string
	body                                   []byte
	created                                int64
	commands                               []RecordMutation
	batch                                  bool
	revisions                              []int64
	errorCode                              *string
}

func decodeDataCommands(body []byte) ([]RecordMutation, bool, error) {
	var raw map[string]json.RawMessage
	if len(body) > maxDataInputBytes || contract.Decode(body, &raw) != nil {
		return nil, false, errors.New("invalid_argument")
	}
	var operation string
	if json.Unmarshal(raw["operation"], &operation) != nil {
		return nil, false, errors.New("invalid_argument")
	}
	batch := operation == "commit"
	var commands []RecordMutation
	if batch {
		var envelope struct {
			Operation string           `json:"operation"`
			Mutations []RecordMutation `json:"mutations"`
		}
		if len(raw) != 2 || contract.Decode(body, &envelope) != nil || len(envelope.Mutations) < 1 || len(envelope.Mutations) > 32 {
			return nil, false, errors.New("invalid_argument")
		}
		commands = envelope.Mutations
		var entries []map[string]json.RawMessage
		if json.Unmarshal(raw["mutations"], &entries) != nil {
			return nil, false, errors.New("invalid_argument")
		}
		for _, entry := range entries {
			if entry["operation"] == nil || entry["typeKey"] == nil || entry["entityId"] == nil || entry["expectedRevision"] == nil || entry["values"] == nil || len(entry) != 5 && !(len(entry) == 6 && entry["replace"] != nil) {
				return nil, false, errors.New("invalid_argument")
			}
		}
	} else {
		var command RecordMutation
		expected := 5
		if raw["replace"] != nil {
			expected++
		}
		if operation == "patch" {
			expected++
			if raw["expectedRevision"] == nil {
				return nil, false, errors.New("invalid_argument")
			}
		}
		if raw["expectedRevision"] == nil || raw["values"] == nil || len(raw) != expected || contract.Decode(body, &command) != nil {
			return nil, false, errors.New("invalid_argument")
		}
		commands = []RecordMutation{command}
	}
	seen := make(map[string]bool, len(commands))
	for _, command := range commands {
		if err := command.validate(batch); err != nil {
			return nil, false, err
		}
		id := strings.ToLower(command.EntityID)
		if seen[id] {
			return nil, false, errors.New("invalid_argument")
		}
		seen[id] = true
	}
	return commands, batch, nil
}

func encodeDataCommands(commands []RecordMutation, batch bool) ([]byte, error) {
	if len(commands) < 1 || len(commands) > 32 {
		return nil, errors.New("invalid_argument")
	}
	var value any
	if batch {
		values := make([]any, len(commands))
		for i, command := range commands {
			values[i] = command.value()
		}
		value = map[string]any{"operation": "commit", "mutations": values}
	} else {
		if len(commands) != 1 {
			return nil, errors.New("invalid_argument")
		}
		value = commands[0].value()
	}
	encoded, err := contract.CanonicalJSON(value)
	if err != nil || len(encoded) > maxDataInputBytes {
		return nil, errors.New("invalid_argument")
	}
	return encoded, nil
}

func dataResultBody(revisions []int64) ([]byte, error) {
	values := make([]any, len(revisions))
	for i, revision := range revisions {
		values[i] = revision
	}
	return contract.CanonicalJSON(values)
}
func validDataResults(commands []RecordMutation, revisions []int64) bool {
	if len(commands) != len(revisions) {
		return false
	}
	for i, command := range commands {
		revision := revisions[i]
		if revision < 1 || revision > maxSafeInteger {
			return false
		}
		switch command.Operation {
		case "create":
			if revision != 1 {
				return false
			}
		case "patch":
			continue
		case "check":
			if revision != command.ExpectedRevision {
				return false
			}
		default:
			if revision != command.ExpectedRevision && (command.ExpectedRevision == maxSafeInteger || revision != command.ExpectedRevision+1) {
				return false
			}
		}
	}
	return true
}

func decodeDataIntent(row map[string]any) (*dataIntent, error) {
	body, ok := row["body"].([]byte)
	size, sizeOK := sqlInteger(row["body_size"])
	created, createdOK := sqlInteger(row["created_at"])
	if !ok || !sizeOK || size != int64(len(body)) || len(body) > maxDataInputBytes || !createdOK || created < 0 || created > maxSQLTime {
		return nil, ErrIncompatible
	}
	intent := &dataIntent{body: bytes.Clone(body), created: created}
	intent.request, _ = row["request_id"].(string)
	intent.installation, _ = row["installation_id"].(string)
	intent.module, _ = row["module_key"].(string)
	intent.outcome, _ = row["outcome"].(string)
	if !contract.IsID(intent.request) || !contract.IsID(intent.installation) || !machineKey(intent.module) {
		return nil, ErrIncompatible
	}
	commands, batch, err := decodeDataCommands(body)
	if err != nil {
		return nil, ErrIncompatible
	}
	canonical, err := encodeDataCommands(commands, batch)
	if err != nil || !bytes.Equal(canonical, body) {
		return nil, ErrIncompatible
	}
	intent.commands, intent.batch = commands, batch
	errorCode, errorOK := optionalText(row["error_code"])
	if !errorOK {
		return nil, ErrIncompatible
	}
	intent.errorCode = errorCode
	if row["result_revision"] != nil {
		revision, ok := sqlInteger(row["result_revision"])
		if !ok || batch {
			return nil, ErrIncompatible
		}
		intent.revisions = []int64{revision}
	}
	if row["result_revisions"] != nil {
		encoded, ok := row["result_revisions"].([]byte)
		if !ok || !batch || len(encoded) > 1024 || json.Unmarshal(encoded, &intent.revisions) != nil {
			return nil, ErrIncompatible
		}
		canonical, err := dataResultBody(intent.revisions)
		if err != nil || !bytes.Equal(encoded, canonical) {
			return nil, ErrIncompatible
		}
	}
	switch intent.outcome {
	case "unknown":
		if intent.errorCode != nil || intent.revisions != nil {
			return nil, ErrIncompatible
		}
	case "confirmed":
		if intent.errorCode != nil || !validDataResults(commands, intent.revisions) {
			return nil, ErrIncompatible
		}
	case "rejected":
		if intent.revisions != nil || intent.errorCode == nil || !slices.Contains(dataRejections, *intent.errorCode) {
			return nil, ErrIncompatible
		}
	default:
		return nil, ErrIncompatible
	}
	return intent, nil
}

const dataIntentBudgetSQL = "SELECT count(*) AS count,coalesce(sum(max(body_size,length(body))+coalesce(length(result_revisions),0)),0) AS bytes,(SELECT coalesce(max(owned),0) FROM (SELECT count(*) AS owned FROM plugin_data_write_intents GROUP BY installation_id,module_key)) AS owned FROM plugin_data_write_intents"

func validateDataIntentBudget(db sqlQueryer) error {
	invalid, err := schemaRows(db, "SELECT 1 FROM plugin_data_write_intents WHERE typeof(body)<>'blob' OR typeof(body_size)<>'integer' OR body_size<>length(body) OR length(body)>7168 OR result_revisions IS NOT NULL AND (typeof(result_revisions)<>'blob' OR length(result_revisions)>1024) LIMIT 1")
	if err != nil || len(invalid) != 0 {
		return errors.Join(ErrIncompatible, err)
	}
	rows, err := schemaRows(db, dataIntentBudgetSQL)
	if err != nil || len(rows) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	row := rows[0].(map[string]any)
	count, a := sqlInteger(row["count"])
	size, b := sqlInteger(row["bytes"])
	owned, c := sqlInteger(row["owned"])
	if !a || !b || !c || count < 0 || count > 4096 || size < 0 || size > maxDataIntentBytes || owned < 0 || owned > 128 {
		return ErrIncompatible
	}
	return nil
}
func validateDataIntents(db sqlQueryer) error {
	if err := validateDataIntentBudget(db); err != nil {
		return err
	}
	rows, err := schemaRows(db, "SELECT * FROM plugin_data_write_intents")
	if err != nil {
		return err
	}
	for _, raw := range rows {
		if _, err := decodeDataIntent(raw.(map[string]any)); err != nil {
			return err
		}
	}
	return nil
}
