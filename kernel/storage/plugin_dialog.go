package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxDialogBytes = 40 * 1024 * 1024
const maxDialogTextUnits = 1024 * 1024

type DialogIdentity struct {
	WorkspaceID, PanelID, ViewKey string
	mobile                        bool
	cardID                        string
}

func MobileViewIdentity(viewKey, cardID string) DialogIdentity {
	return DialogIdentity{ViewKey: viewKey, mobile: true, cardID: cardID}
}

func (id DialogIdentity) Mobile() bool   { return id.mobile }
func (id DialogIdentity) CardID() string { return id.cardID }

func (id DialogIdentity) Mount() string {
	if !id.mobile {
		return "desktop"
	}
	if id.cardID != "" {
		return "mobileBento"
	}
	return "mobilePrimary"
}

func (id DialogIdentity) Valid() bool {
	if !contract.PluginKey(id.ViewKey) {
		return false
	}
	if id.mobile {
		return id.WorkspaceID == "" && id.PanelID == "" && (id.cardID == "" || contract.IsID(id.cardID))
	}
	return contract.IsID(id.WorkspaceID) && contract.IsID(id.PanelID)
}

func validDialogLocation(workspace, panel string) bool {
	return contract.IsID(workspace) && contract.IsID(panel) ||
		workspace == "mobilePrimary" && panel == "" ||
		workspace == "mobileBento" && contract.IsID(panel)
}

type DialogOpenRequest struct {
	RequestID                            string
	Prompt                               *contract.DialogPrompt
	ResultOperation, CompletionOperation string
	Context                              json.RawMessage
	ReadOnly                             bool
}
type DialogTextReference struct {
	InputID     string `json:"inputId"`
	Revision    int64  `json:"revision"`
	ContentHash string `json:"contentHash"`
}
type dialogDraft struct {
	id, installation, module, workspace, panel, view, digest, phase string
	revision, created, updated                                      int64
	body                                                            []byte
}
type dialogPayload struct {
	prompt             *contract.DialogPrompt
	promptJSON         json.RawMessage
	result, completion string
	context            json.RawMessage
	readOnly           bool
	confirmed          *bool
	values             json.RawMessage
}
type dialogText struct {
	id, session, installation, module, digest string
	revision, created, updated                int64
	text                                      *contract.ProtectedText
	encoded                                   string
}

func dialogObject(raw []byte, maximum int) (map[string]json.RawMessage, error) {
	if len(raw) > maximum {
		return nil, ErrBodyTooLarge
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return nil, ErrIncompatible
	}
	result := map[string]json.RawMessage{}
	for decoder.More() {
		token, err := decoder.Token()
		key, ok := token.(string)
		if err != nil || !ok || len(result) >= 32 {
			return nil, ErrIncompatible
		}
		if _, found := result[key]; found {
			return nil, ErrIncompatible
		}
		var value json.RawMessage
		if err := decoder.Decode(&value); err != nil {
			return nil, ErrIncompatible
		}
		result[key] = value
	}
	if token, err := decoder.Token(); err != nil || token != json.Delim('}') {
		return nil, ErrIncompatible
	}
	if _, err := decoder.Token(); err != io.EOF {
		return nil, ErrIncompatible
	}
	return result, nil
}
func dialogFields(raw map[string]json.RawMessage, required, optional []string) bool {
	for _, key := range required {
		if raw[key] == nil {
			return false
		}
	}
	for key := range raw {
		found := false
		for _, name := range append(append([]string{}, required...), optional...) {
			found = found || name == key
		}
		if !found {
			return false
		}
	}
	return true
}
func decodeDialogPayload(raw []byte) (*dialogPayload, error) {
	fields, err := dialogObject(raw, 65536)
	if err != nil {
		return nil, err
	}
	if !dialogFields(fields, []string{"format", "prompt", "resultOperation", "context", "readOnly", "confirmed"}, []string{"completionOperation", "rawValues"}) || string(fields["format"]) != "1" {
		return nil, ErrIncompatible
	}
	prompt, err := contract.DecodeDialogPrompt(fields["prompt"])
	if err != nil {
		return nil, ErrIncompatible
	}
	payload := &dialogPayload{prompt: prompt, promptJSON: fields["prompt"], context: fields["context"], values: fields["rawValues"]}
	if json.Unmarshal(fields["resultOperation"], &payload.result) != nil || !contract.PluginKey(payload.result) {
		return nil, ErrIncompatible
	}
	if value, found := fields["completionOperation"]; found {
		if json.Unmarshal(value, &payload.completion) != nil || !contract.PluginKey(payload.completion) || payload.completion == payload.result {
			return nil, ErrIncompatible
		}
	}
	if string(fields["readOnly"]) != "true" && string(fields["readOnly"]) != "false" {
		return nil, ErrIncompatible
	}
	payload.readOnly = string(fields["readOnly"]) == "true"
	if string(fields["confirmed"]) != "null" {
		value := false
		if string(fields["confirmed"]) == "true" {
			value = true
		} else if string(fields["confirmed"]) != "false" {
			return nil, ErrIncompatible
		}
		payload.confirmed = &value
	}
	form := prompt.Kind == "form" || prompt.Kind == "editor"
	if form != (payload.values != nil) {
		return nil, ErrIncompatible
	}
	if form {
		values, err := dialogObject(payload.values, 65536)
		if err != nil {
			return nil, err
		}
		if prompt.Kind == "form" {
			if _, err := prompt.Inputs(values, false); err != nil {
				return nil, ErrIncompatible
			}
		} else {
			required := []string{"text"}
			if prompt.DocumentTitle != nil {
				required = append(required, "title")
			}
			if !dialogFields(values, required, nil) {
				return nil, ErrIncompatible
			}
			if prompt.DocumentTitle != nil {
				if _, err := contract.DecodeProtectedText(values["title"], 512); err != nil {
					return nil, ErrIncompatible
				}
			}
			var reference DialogTextReference
			if contract.Decode(values["text"], &reference) != nil || !validDialogReference(reference) {
				return nil, ErrIncompatible
			}
		}
	}
	return payload, nil
}
func (payload *dialogPayload) bytes() ([]byte, error) {
	resultKey, _ := contract.CanonicalJSON(payload.result)
	body := append([]byte(`{"format":1,"prompt":`), payload.promptJSON...)
	body = append(body, []byte(`,"resultOperation":`)...)
	body = append(body, resultKey...)
	if payload.completion != "" {
		value, _ := contract.CanonicalJSON(payload.completion)
		body = append(body, []byte(`,"completionOperation":`)...)
		body = append(body, value...)
	}
	body = append(body, []byte(`,"context":`)...)
	body = append(body, payload.context...)
	body = append(body, []byte(`,"readOnly":`)...)
	if payload.readOnly {
		body = append(body, "true"...)
	} else {
		body = append(body, "false"...)
	}
	body = append(body, []byte(`,"confirmed":`)...)
	if payload.confirmed == nil {
		body = append(body, "null"...)
	} else if *payload.confirmed {
		body = append(body, "true"...)
	} else {
		body = append(body, "false"...)
	}
	if payload.values != nil {
		body = append(body, []byte(`,"rawValues":`)...)
		body = append(body, payload.values...)
	}
	body = append(body, '}')
	if len(body) > 65536 {
		return nil, ErrBodyTooLarge
	}
	return body, nil
}
func validDialogReference(ref DialogTextReference) bool {
	return contract.IsID(ref.InputID) && ref.Revision >= 1 && ref.Revision < maxSafeInteger && bareHashPattern.MatchString(ref.ContentHash)
}
func (text *dialogText) reference() DialogTextReference {
	return DialogTextReference{text.id, text.revision, digest(text.text.JSON())}
}
func (text *dialogText) payload() (string, error) {
	prefix, err := contract.MarshalJSON(struct {
		Format         int    `json:"format"`
		Kind           string `json:"kind"`
		InstallationID string `json:"installationId"`
		ModuleKey      string `json:"moduleKey"`
		Digest         string `json:"packageDigest"`
		Revision       int64  `json:"revision"`
	}{1, "plugin-dialog-text", text.installation, text.module, text.digest, text.revision})
	if err != nil {
		return "", err
	}
	body := append(prefix[:len(prefix)-1], []byte(`,"text":`)...)
	body = append(body, text.text.JSON()...)
	body = append(body, '}')
	if len(body) > 8*1024*1024 {
		return "", ErrBodyTooLarge
	}
	return string(body), nil
}
func dialogFromRow(row map[string]any) (*dialogDraft, error) {
	d := &dialogDraft{}
	var ok bool
	readString := func(key string, dst *string) bool { value, ok := row[key].(string); *dst = value; return ok }
	for key, dst := range map[string]*string{"draft_id": &d.id, "installation_id": &d.installation, "module_key": &d.module, "workspace_id": &d.workspace, "panel_id": &d.panel, "view_key": &d.view, "package_digest": &d.digest, "phase": &d.phase} {
		if !readString(key, dst) {
			return nil, ErrIncompatible
		}
	}
	for key, dst := range map[string]*int64{"revision": &d.revision, "created_at": &d.created, "updated_at": &d.updated} {
		value, ok := sqlInteger(row[key])
		if !ok {
			return nil, ErrIncompatible
		}
		*dst = value
	}
	d.body, ok = row["body"].([]byte)
	if !ok || len(d.body) > 65536 {
		return nil, ErrIncompatible
	}
	count, ok := sqlInteger(row["byte_count"])
	if !ok || count != int64(len(d.body)) || row["content_hash"] != digest(d.body) || !contract.IsID(d.id) || !contract.IsID(d.installation) || !validDialogLocation(d.workspace, d.panel) || !contract.PluginKey(d.module) || !contract.PluginKey(d.view) || !bareHashPattern.MatchString(d.digest) || d.revision < 1 || d.revision > maxSafeInteger || d.created < 0 || d.updated < d.created || d.updated > 8640000000000000 {
		return nil, ErrIncompatible
	}
	switch d.phase {
	case "waiting", "submitting", "delivered", "unknown":
	default:
		return nil, ErrIncompatible
	}
	payload, err := decodeDialogPayload(d.body)
	if err != nil {
		return nil, err
	}
	if d.phase == "waiting" && payload.confirmed != nil || (d.phase == "submitting" || d.phase == "delivered") && payload.confirmed == nil {
		return nil, ErrIncompatible
	}
	if payload.prompt.Kind == "editor" {
		values, _ := dialogObject(payload.values, 65536)
		var ref DialogTextReference
		if contract.Decode(values["text"], &ref) != nil || ref.InputID != d.id {
			return nil, ErrIncompatible
		}
	}
	if payload.prompt.Kind == "form" && payload.confirmed != nil && *payload.confirmed && (d.phase == "submitting" || d.phase == "delivered") {
		values, _ := dialogObject(payload.values, 65536)
		if _, err := payload.prompt.Inputs(values, true); err != nil {
			return nil, ErrIncompatible
		}
	}
	return d, nil
}
func dialogTextFromRow(row map[string]any) (*dialogText, error) {
	text := &dialogText{}
	var ok bool
	text.id, ok = row["draft_id"].(string)
	if !ok || !contract.IsID(text.id) {
		return nil, ErrIncompatible
	}
	text.session, ok = row["session_id"].(string)
	if !ok || !contract.IsID(text.session) || row["document_id"] != "plugin-dialog-input/"+text.id {
		return nil, ErrIncompatible
	}
	text.encoded, ok = row["payload_json"].(string)
	if !ok || len(text.encoded) > 8*1024*1024 {
		return nil, ErrIncompatible
	}
	count, ok := sqlInteger(row["payload_bytes"])
	if !ok || count != int64(len(text.encoded)) {
		return nil, ErrIncompatible
	}
	text.created, ok = sqlInteger(row["created_at"])
	if !ok {
		return nil, ErrIncompatible
	}
	text.updated, ok = sqlInteger(row["updated_at"])
	if !ok || text.updated < text.created {
		return nil, ErrIncompatible
	}
	raw, err := dialogObject([]byte(text.encoded), 8*1024*1024)
	if err != nil || !dialogFields(raw, []string{"format", "kind", "installationId", "moduleKey", "packageDigest", "revision", "text"}, nil) || string(raw["format"]) != "1" || string(raw["kind"]) != `"plugin-dialog-text"` {
		return nil, ErrIncompatible
	}
	if json.Unmarshal(raw["installationId"], &text.installation) != nil || json.Unmarshal(raw["moduleKey"], &text.module) != nil || json.Unmarshal(raw["packageDigest"], &text.digest) != nil || json.Unmarshal(raw["revision"], &text.revision) != nil || !contract.IsID(text.installation) || !contract.PluginKey(text.module) || !bareHashPattern.MatchString(text.digest) || text.revision < 1 || text.revision >= maxSafeInteger {
		return nil, ErrIncompatible
	}
	text.text, err = contract.DecodeProtectedText(raw["text"], maxDialogTextUnits)
	if err != nil {
		return nil, ErrIncompatible
	}
	return text, nil
}
func (text *dialogText) belongs(draft *dialogDraft) bool {
	if draft == nil || text.id != draft.id || text.installation != draft.installation || text.module != draft.module || text.digest != draft.digest {
		return false
	}
	payload, err := decodeDialogPayload(draft.body)
	if err != nil || payload.prompt.Kind != "editor" {
		return false
	}
	values, err := dialogObject(payload.values, 65536)
	if err != nil {
		return false
	}
	var reference DialogTextReference
	return contract.Decode(values["text"], &reference) == nil && reference == text.reference()
}
func readDialog(ctx context.Context, db sqlQueryer, id string) (*dialogDraft, *dialogText, error) {
	rows, err := queryRows(ctx, db, "SELECT draft_id,installation_id,module_key,workspace_id,panel_id,view_key,package_digest,revision,phase,CASE WHEN typeof(body)='blob' AND length(body)<=65536 THEN body END AS body,content_hash,byte_count,created_at,updated_at FROM plugin_dialog_drafts WHERE draft_id=?", id)
	if err != nil {
		return nil, nil, err
	}
	if len(rows) == 0 {
		return nil, nil, ErrNotFound
	}
	if len(rows) != 1 {
		return nil, nil, ErrIncompatible
	}
	draft, err := dialogFromRow(rows[0].(map[string]any))
	if err != nil {
		return nil, nil, err
	}
	rows, err = queryRows(ctx, db, "SELECT draft_id,document_id,session_id,CASE WHEN typeof(payload_json)='text' AND length(CAST(payload_json AS BLOB))<=8388608 THEN payload_json END AS payload_json,payload_bytes,created_at,updated_at FROM editor_recovery_drafts WHERE draft_id=?", id)
	if err != nil {
		return nil, nil, err
	}
	payload, _ := decodeDialogPayload(draft.body)
	if payload.prompt.Kind != "editor" {
		if len(rows) != 0 {
			return nil, nil, ErrIncompatible
		}
		return draft, nil, nil
	}
	if len(rows) != 1 {
		return nil, nil, ErrIncompatible
	}
	text, err := dialogTextFromRow(rows[0].(map[string]any))
	if err != nil || !text.belongs(draft) {
		return nil, nil, ErrIncompatible
	}
	return draft, text, nil
}
func checkDialogBudget(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, installation, module string) error {
	var count, size, owned int64
	err := db.QueryRowContext(ctx, "SELECT count(*),COALESCE(sum(byte_count),0)+(SELECT COALESCE(sum(payload_bytes),0) FROM editor_recovery_drafts WHERE document_id GLOB 'plugin-dialog-input/*'),COALESCE(sum(CASE WHEN installation_id=? AND module_key=? THEN 1 ELSE 0 END),0) FROM plugin_dialog_drafts", installation, module).Scan(&count, &size, &owned)
	if err != nil {
		return err
	}
	if count < 0 || count > 4096 || size < 0 || size > maxDialogBytes || owned < 0 || owned > 128 {
		return errors.New("plugin_storage_quota_exceeded")
	}
	return nil
}
func sameDialogOwner(a, b *dialogDraft) bool {
	return a != nil && b != nil && a.id == b.id && a.installation == b.installation && a.module == b.module && a.workspace == b.workspace && a.panel == b.panel && a.view == b.view && a.digest == b.digest && a.created == b.created
}
func sameDialog(a, b *dialogDraft) bool {
	return a != nil && b != nil && a.id == b.id && a.installation == b.installation && a.module == b.module && a.workspace == b.workspace && a.panel == b.panel && a.view == b.view && a.digest == b.digest && a.created == b.created && a.revision == b.revision && a.phase == b.phase && a.updated == b.updated && bytes.Equal(a.body, b.body)
}
func writeDialog(ctx context.Context, tx *sql.Tx, previous, next *dialogDraft, text *dialogText) error {
	var result sql.Result
	var err error
	if text != nil {
		encoded, err := text.payload()
		if err != nil {
			return err
		}
		if previous == nil {
			_, err = tx.ExecContext(ctx, "INSERT INTO editor_recovery_drafts(draft_id,document_id,session_id,payload_json,payload_bytes,created_at,updated_at) VALUES(?,?,?,?,?,?,?)", text.id, "plugin-dialog-input/"+text.id, text.session, encoded, len(encoded), text.created, text.updated)
		} else {
			var actual string
			if err := tx.QueryRowContext(ctx, "SELECT payload_json FROM editor_recovery_drafts WHERE draft_id=? AND document_id=? AND session_id=?", text.id, "plugin-dialog-input/"+text.id, text.session).Scan(&actual); err != nil {
				return err
			}
			_, err = tx.ExecContext(ctx, "UPDATE editor_recovery_drafts SET payload_json=?,payload_bytes=?,updated_at=? WHERE draft_id=? AND document_id=? AND session_id=? AND payload_json=?", encoded, len(encoded), text.updated, text.id, "plugin-dialog-input/"+text.id, text.session, actual)
		}
		if err != nil {
			return err
		}
	}
	if previous == nil {
		result, err = tx.ExecContext(ctx, "INSERT INTO plugin_dialog_drafts(draft_id,installation_id,module_key,workspace_id,panel_id,view_key,package_digest,revision,phase,body,content_hash,byte_count,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)", next.id, next.installation, next.module, next.workspace, next.panel, next.view, next.digest, next.revision, next.phase, next.body, digest(next.body), len(next.body), next.created, next.updated)
	} else {
		result, err = tx.ExecContext(ctx, "UPDATE plugin_dialog_drafts SET revision=?,phase=?,body=?,content_hash=?,byte_count=?,updated_at=? WHERE draft_id=? AND revision=? AND phase=? AND content_hash=? AND updated_at=?", next.revision, next.phase, next.body, digest(next.body), len(next.body), next.updated, previous.id, previous.revision, previous.phase, digest(previous.body), previous.updated)
	}
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.Join(ErrConflict, err)
	}
	if err := checkDialogBudget(ctx, tx, next.installation, next.module); err != nil {
		return err
	}
	actual, _, err := readDialog(ctx, tx, next.id)
	if err != nil || !sameDialog(actual, next) {
		return errors.Join(ErrIncompatible, err)
	}
	return nil
}

// DialogRetention is trusted UI composition. JSON references never grant this capability.
type DialogRetention struct {
	root    *Root
	mu      sync.Mutex
	draft   *dialogDraft
	text    *dialogText
	prefix  []byte
	preview json.RawMessage
}
type DialogSnapshot struct {
	RequestID                            string
	Revision                             int64
	Phase                                string
	Prompt                               json.RawMessage
	Values                               json.RawMessage
	Text                                 json.RawMessage
	TextReference                        *DialogTextReference
	Context                              json.RawMessage
	ReadOnly                             bool
	Confirmed                            *bool
	ResultOperation, CompletionOperation string
}

func (retention *DialogRetention) Snapshot(ctx context.Context) (DialogSnapshot, error) {
	retention.mu.Lock()
	defer retention.mu.Unlock()
	r := retention.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		return DialogSnapshot{}, ErrForbidden
	}
	draft, text, err := readDialog(ctx, r.db["runtime"], retention.draft.id)
	if err != nil {
		return DialogSnapshot{}, err
	}
	if !sameDialogOwner(draft, retention.draft) || retention.text != nil && (text == nil || text.session != retention.text.session) {
		return DialogSnapshot{}, ErrForbidden
	}
	retention.draft, retention.text = draft, text
	return snapshotDialog(draft, text), nil
}
func (s *Session) BeginDialog(ctx context.Context, identity DialogIdentity, request DialogOpenRequest) (*DialogRetention, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.selection == nil || !s.dialogAllowed || s.Current() != nil {
		return nil, ErrForbidden
	}
	if !contract.IsID(request.RequestID) || !identity.Valid() || !contract.PluginKey(request.ResultOperation) || request.CompletionOperation != "" && (!contract.PluginKey(request.CompletionOperation) || request.CompletionOperation == request.ResultOperation) || request.Prompt == nil {
		return nil, errors.New("invalid_argument")
	}
	promptJSON, err := request.Prompt.Bytes()
	if err != nil {
		return nil, err
	}
	prompt, err := contract.DecodeDialogPrompt(promptJSON)
	if err != nil {
		return nil, err
	}
	var contextValue struct {
		Value any `json:"value"`
	}
	if contract.Decode(append(append([]byte(`{"value":`), request.Context...), '}'), &contextValue) != nil {
		return nil, errors.New("invalid_argument")
	}
	normalized, err := contract.NormalizeJSON(request.Context)
	if err != nil {
		return nil, err
	}
	payload := &dialogPayload{prompt: prompt, promptJSON: promptJSON, result: request.ResultOperation, completion: request.CompletionOperation, context: normalized, readOnly: request.ReadOnly || contract.IsReadOnly(ctx)}
	initial, err := prompt.InitialInputs()
	if err != nil {
		return nil, err
	}
	var text *dialogText
	var prefix []byte
	var preview json.RawMessage
	if prompt.Source != nil {
		source := prompt.Source
		_, body, err := s.readFileVersion(ctx, FileReadRequest{FileID: source.FileID, Revision: &source.Revision}, MaxFileBytes)
		if err != nil {
			return nil, err
		}
		if source.Offset > int64(len(body)) {
			return nil, errors.New("invalid_argument")
		}
		encoded, err := contract.CanonicalJSON(string(body[source.Offset:]))
		if err != nil {
			return nil, errors.New("invalid_argument")
		}
		if prompt.Kind == "markdown" {
			preview = bytes.Clone(encoded)
		}
		if prompt.Kind == "editor" {
			content, err := contract.DecodeProtectedText(encoded, maxDialogTextUnits)
			if err != nil {
				return nil, err
			}
			session, err := contract.NewID()
			if err != nil {
				return nil, err
			}
			now := time.Now().Unix()
			text = &dialogText{id: request.RequestID, session: session, installation: s.installation, module: s.owner, digest: s.selection.digest, revision: 1, created: now, updated: now, text: content}
			reference, err := contract.MarshalJSON(text.reference())
			if err != nil {
				return nil, err
			}
			// Keep text in protected recovery, outside the small prompt body.
			initial = map[string]json.RawMessage{"text": reference}
			if prompt.DocumentTitle != nil {
				initial["title"], _ = contract.CanonicalJSON(*prompt.DocumentTitle)
			}
			prefix = bytes.Clone(body[:source.Offset])
		}
	}
	if prompt.Kind == "form" || prompt.Kind == "editor" {
		payload.values = []byte{'{'}
		keys := []string{}
		if prompt.Kind == "editor" {
			if prompt.DocumentTitle != nil {
				keys = append(keys, "title")
			}
			keys = append(keys, "text")
		} else {
			for _, field := range prompt.Fields {
				keys = append(keys, field.Key)
			}
		}
		for index, key := range keys {
			if index > 0 {
				payload.values = append(payload.values, ',')
			}
			encoded, _ := contract.CanonicalJSON(key)
			payload.values = append(payload.values, encoded...)
			payload.values = append(payload.values, ':')
			payload.values = append(payload.values, initial[key]...)
		}
		payload.values = append(payload.values, '}')
	}
	body, err := payload.bytes()
	if err != nil {
		return nil, err
	}
	now := time.Now().UnixMilli()
	draft := &dialogDraft{id: request.RequestID, installation: s.installation, module: s.owner, workspace: identity.WorkspaceID, panel: identity.PanelID, view: identity.ViewKey, digest: s.selection.digest, phase: "waiting", revision: 1, created: now, updated: now, body: body}
	if identity.Mobile() {
		draft.workspace, draft.panel = identity.Mount(), identity.CardID()
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if err := writeDialog(ctx, tx, nil, draft, text); err != nil {
		return nil, err
	}
	if s.Current() != nil {
		return nil, ErrForbidden
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	retention := &DialogRetention{root: r, draft: draft, text: text, prefix: prefix, preview: preview}
	if r.fail != nil && r.fail("dialog-created") != nil || s.Current() != nil {
		return nil, ErrUnknown
	}
	return retention, nil
}
func (retention *DialogRetention) change(ctx context.Context, phase string, confirmed *bool, values json.RawMessage, textJSON json.RawMessage) error {
	retention.mu.Lock()
	defer retention.mu.Unlock()
	r := retention.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		return ErrForbidden
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	actual, text, err := readDialog(ctx, tx, retention.draft.id)
	if err != nil {
		return err
	}
	if !sameDialog(actual, retention.draft) || retention.text != nil && (text == nil || text.session != retention.text.session) {
		return ErrConflict
	}
	allowed := actual.phase == "waiting" && (phase == "waiting" || phase == "submitting" || phase == "unknown") || actual.phase == "submitting" && (phase == "delivered" || phase == "unknown")
	if !allowed {
		return ErrConflict
	}
	payload, _ := decodeDialogPayload(actual.body)
	if confirmed != nil {
		if payload.confirmed != nil && *payload.confirmed != *confirmed {
			return ErrConflict
		}
		payload.confirmed = confirmed
	}
	if phase == "waiting" {
		if text != nil {
			input, err := contract.DecodeProtectedText(textJSON, maxDialogTextUnits)
			if err != nil {
				return err
			}
			raw, err := dialogObject(values, 65536)
			if err != nil {
				return errors.New("invalid_argument")
			}
			optional := []string{}
			if payload.prompt.DocumentTitle != nil {
				optional = append(optional, "title")
			}
			if !dialogFields(raw, nil, optional) {
				return errors.New("invalid_argument")
			}
			if payload.prompt.DocumentTitle != nil {
				if raw["title"] == nil {
					previous, err := dialogObject(payload.values, 65536)
					if err != nil {
						return ErrIncompatible
					}
					raw["title"] = previous["title"]
				}
				if _, err := contract.DecodeProtectedText(raw["title"], 512); err != nil {
					return err
				}
			}
			if !bytes.Equal(input.JSON(), text.text.JSON()) {
				text.revision++
				text.text = input
			}
			if text.revision >= maxSafeInteger {
				return ErrConflict
			}
			reference, _ := contract.MarshalJSON(text.reference())
			payload.values = append([]byte(`{"text":`), reference...)
			if title := raw["title"]; title != nil {
				payload.values = append(payload.values, []byte(`,"title":`)...)
				payload.values = append(payload.values, title...)
			}
			payload.values = append(payload.values, '}')
			text.updated = time.Now().Unix()
			if text.updated < text.created {
				return ErrConflict
			}
		} else if payload.prompt.Kind == "form" {
			raw, err := dialogObject(values, 65536)
			if err != nil {
				return errors.New("invalid_argument")
			}
			if _, err := payload.prompt.Inputs(raw, false); err != nil {
				return err
			}
			payload.values = bytes.Clone(values)
		} else {
			return ErrConflict
		}
	}
	if phase == "submitting" && payload.confirmed != nil && *payload.confirmed && payload.prompt.Kind == "form" {
		raw, _ := dialogObject(payload.values, 65536)
		if _, err := payload.prompt.Inputs(raw, true); err != nil {
			return err
		}
	}
	body, err := payload.bytes()
	if err != nil {
		return err
	}
	if phase == "waiting" && bytes.Equal(body, actual.body) {
		retention.draft, retention.text = actual, text
		return nil
	}
	next := *actual
	next.phase = phase
	next.revision++
	next.updated = time.Now().UnixMilli()
	next.body = body
	if next.revision > maxSafeInteger || next.updated < next.created {
		return ErrConflict
	}
	var changedText *dialogText
	if phase == "waiting" {
		changedText = text
	}
	if err := writeDialog(ctx, tx, actual, &next, changedText); err != nil {
		return err
	}
	if r.fail != nil && r.fail("dialog-written") != nil {
		return ErrUnknown
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	if r.fail != nil && r.fail("dialog-committed") != nil {
		return ErrUnknown
	}
	retention.draft, retention.text = &next, text
	return nil
}

// Preview is the already pinned, read-only Markdown source for this interaction.
func (retention *DialogRetention) Preview() json.RawMessage { return bytes.Clone(retention.preview) }
func (retention *DialogRetention) SaveText(ctx context.Context, text json.RawMessage, title *json.RawMessage) error {
	values := []byte("{}")
	if title != nil {
		values = append([]byte(`{"title":`), (*title)...)
		values = append(values, '}')
	}
	return retention.change(ctx, "waiting", nil, values, text)
}
func (retention *DialogRetention) SaveValues(ctx context.Context, values json.RawMessage) error {
	return retention.change(ctx, "waiting", nil, values, nil)
}
func (retention *DialogRetention) Submit(ctx context.Context, confirmed bool) error {
	return retention.change(ctx, "submitting", &confirmed, nil, nil)
}
func (retention *DialogRetention) Unknown(ctx context.Context, confirmed *bool) error {
	return retention.change(ctx, "unknown", confirmed, nil, nil)
}
func (retention *DialogRetention) Delivered(ctx context.Context, release bool) error {
	if err := retention.change(ctx, "delivered", nil, nil, nil); err != nil {
		return err
	}
	if !release {
		return nil
	}
	retention.mu.Lock()
	defer retention.mu.Unlock()
	r := retention.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		return ErrForbidden
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	actual, text, err := readDialog(ctx, tx, retention.draft.id)
	if err != nil {
		return err
	}
	if !sameDialog(actual, retention.draft) || actual.phase != "delivered" {
		return ErrConflict
	}
	payload, _ := decodeDialogPayload(actual.body)
	if payload.confirmed == nil || !*payload.confirmed || payload.completion == "" {
		return ErrConflict
	}
	if text != nil {
		result, err := tx.ExecContext(ctx, "DELETE FROM editor_recovery_drafts WHERE draft_id=? AND document_id=? AND session_id=? AND payload_json=? AND payload_bytes=? AND created_at=? AND updated_at=?", text.id, "plugin-dialog-input/"+text.id, text.session, text.encoded, len(text.encoded), text.created, text.updated)
		if err != nil {
			return err
		}
		count, err := result.RowsAffected()
		if err != nil || count != 1 {
			return ErrConflict
		}
	}
	result, err := tx.ExecContext(ctx, "DELETE FROM plugin_dialog_drafts WHERE draft_id=? AND revision=? AND phase='delivered' AND content_hash=? AND updated_at=?", actual.id, actual.revision, digest(actual.body), actual.updated)
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return ErrConflict
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

type ConfirmedDialogInput struct {
	retention *DialogRetention
	reference DialogTextReference
	open      atomic.Bool
}

func (retention *DialogRetention) ConfirmedInput(ctx context.Context) (*ConfirmedDialogInput, error) {
	snapshot, err := retention.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	retention.mu.Lock()
	defer retention.mu.Unlock()
	payload, _ := decodeDialogPayload(retention.draft.body)
	if snapshot.Phase != "submitting" || payload.confirmed == nil || !*payload.confirmed || retention.text == nil {
		return nil, ErrForbidden
	}
	input := &ConfirmedDialogInput{retention: retention, reference: retention.text.reference()}
	input.open.Store(true)
	return input, nil
}
func (input *ConfirmedDialogInput) Close() { input.open.Store(false) }
