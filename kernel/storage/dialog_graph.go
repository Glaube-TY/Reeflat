package storage

import (
	"context"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func validateDialogInputs(db sqlQueryer) error {
	rows, err := schemaRows(db, `SELECT count(*) AS count,COALESCE(sum(byte_count),0)+(SELECT COALESCE(sum(payload_bytes),0) FROM editor_recovery_drafts) AS bytes,(SELECT COALESCE(max(owned),0) FROM (SELECT count(*) AS owned FROM plugin_dialog_drafts GROUP BY installation_id,module_key)) AS owned FROM plugin_dialog_drafts`)
	if err != nil || len(rows) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	budget := rows[0].(map[string]any)
	count, a := sqlInteger(budget["count"])
	size, b := sqlInteger(budget["bytes"])
	owned, c := sqlInteger(budget["owned"])
	if !a || !b || !c || count < 0 || count > 4096 || size < 0 || size > maxDialogBytes || owned < 0 || owned > 128 {
		return ErrIncompatible
	}
	rows, err = schemaRows(db, "SELECT draft_id,installation_id,module_key,workspace_id,panel_id,view_key,package_digest,revision,phase,CASE WHEN typeof(body)='blob' AND length(body)<=65536 AND length(body)=byte_count THEN body END AS body,content_hash,byte_count,created_at,updated_at FROM plugin_dialog_drafts LIMIT 4097")
	if err != nil || len(rows) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	parents := map[string]*dialogDraft{}
	for _, value := range rows {
		draft, err := dialogFromRow(value.(map[string]any))
		if err != nil {
			return err
		}
		parents[draft.id] = draft
	}
	rows, err = schemaRows(db, "SELECT draft_id,document_id,session_id,CASE WHEN typeof(payload_json)='text' AND length(CAST(payload_json AS BLOB))<=8388608 AND length(CAST(payload_json AS BLOB))=payload_bytes THEN payload_json END AS payload_json,payload_bytes,created_at,updated_at FROM editor_recovery_drafts LIMIT 4097")
	if err != nil || len(rows) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	seen := map[string]bool{}
	for _, value := range rows {
		text, err := dialogTextFromRow(value.(map[string]any))
		if err != nil || !text.belongs(parents[text.id]) || seen[text.id] {
			return ErrIncompatible
		}
		seen[text.id] = true
	}
	for id, draft := range parents {
		payload, _ := decodeDialogPayload(draft.body)
		if payload.prompt.Kind == "editor" && !seen[id] {
			return ErrIncompatible
		}
	}
	return nil
}

// DialogInputs is trusted owner recovery, including after uninstall; it never executes retained code.
func (r *Root) DialogInputs(ctx context.Context, record *PluginInstallation) ([]DialogSnapshot, error) {
	if record == nil {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	records, err := r.pluginInstallations(ctx, record.device)
	if err != nil {
		return nil, err
	}
	selected := false
	for _, current := range records {
		selected = selected || sameInstallation(current, record)
	}
	if !selected {
		return nil, ErrForbidden
	}
	if err := checkDialogBudget(ctx, r.db["runtime"], record.id, record.key); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT draft_id FROM plugin_dialog_drafts WHERE installation_id=? AND module_key=? ORDER BY updated_at DESC,draft_id LIMIT 129", record.id, record.key)
	if err != nil {
		return nil, err
	}
	if len(rows) > 128 {
		return nil, ErrIncompatible
	}
	result := []DialogSnapshot{}
	for _, value := range rows {
		id, ok := value.(map[string]any)["draft_id"].(string)
		if !ok || !contract.IsID(id) {
			return nil, ErrIncompatible
		}
		draft, text, err := readDialog(ctx, r.db["runtime"], id)
		if err != nil {
			return nil, err
		}
		if draft.installation != record.id || draft.module != record.key {
			return nil, ErrForbidden
		}
		result = append(result, snapshotDialog(draft, text))
	}
	return result, nil
}
func snapshotDialog(draft *dialogDraft, text *dialogText) DialogSnapshot {
	payload, _ := decodeDialogPayload(draft.body)
	result := DialogSnapshot{Context: append([]byte{}, payload.context...), ReadOnly: payload.readOnly, Confirmed: payload.confirmed, ResultOperation: payload.result, CompletionOperation: payload.completion, RequestID: draft.id, Revision: draft.revision, Phase: draft.phase, Prompt: append([]byte{}, payload.promptJSON...), Values: append([]byte{}, payload.values...)}
	if text != nil {
		reference := text.reference()
		result.Text = text.text.JSON()
		result.TextReference = &reference
	}
	return result
}
