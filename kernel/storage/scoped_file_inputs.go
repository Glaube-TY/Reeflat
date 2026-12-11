package storage

import (
	"context"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"path/filepath"
)

func validateScopedFileInputs(db sqlQueryer) error {
	budget, err := schemaRows(db, "SELECT count(*) AS count,coalesce(sum(total_bytes),0) AS total,coalesce(max(length(body)),0) AS largest FROM plugin_scoped_file_requests")
	if err != nil || len(budget) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	values := budget[0].(map[string]any)
	count, a := sqlInteger(values["count"])
	total, b := sqlInteger(values["total"])
	largest, c := sqlInteger(values["largest"])
	if !a || !b || !c || count > 4096 || total > 40*1024*1024 || largest > MaxFileBytes {
		return ErrIncompatible
	}
	rows, err := schemaRows(db, "SELECT * FROM plugin_scoped_file_requests")
	if err != nil {
		return err
	}
	owners := map[string]int{}
	for _, item := range rows {
		row := item.(map[string]any)
		id, _ := row["request_id"].(string)
		installation, _ := row["installation_id"].(string)
		owner, _ := row["module_key"].(string)
		path, _ := row["path"].(string)
		scope, _ := row["scope"].(string)
		phase, _ := row["phase"].(string)
		body, ok := row["body"].([]byte)
		total, a := sqlInteger(row["total_bytes"])
		revision, b := sqlInteger(row["revision"])
		deleting, c := sqlInteger(row["deleting"])
		created, d := sqlInteger(row["created_at"])
		if !contract.IsID(id) || !contract.IsID(installation) || !contract.PluginKey(owner) || !ok || !a || !b || !c || !d || total < 0 || total > MaxFileBytes || int64(len(body)) > total || revision < 0 || revision >= maxSafeInteger || created < 0 || created > maxSQLTime || deleting < 0 || deleting > 1 || deleting == 1 && total != 0 {
			return ErrIncompatible
		}
		if scope == "device" {
			if !validDataPath(path) {
				return ErrIncompatible
			}
		} else if scope != "external" || !filepath.IsAbs(path) || len(path) > 8192 {
			return ErrIncompatible
		}
		if phase != "uploading" && phase != "prepared" && phase != "committed" || phase != "uploading" && int64(len(body)) != total {
			return ErrIncompatible
		}
		if row["expected_hash"] != nil {
			hash, ok := row["expected_hash"].(string)
			if !ok || !bareHashPattern.MatchString(hash) {
				return ErrIncompatible
			}
		}
		owners[installation]++
		if owners[installation] > 128 {
			return ErrIncompatible
		}
	}
	return nil
}

func (s *Session) PendingScopedFiles(ctx context.Context) ([]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, r.db["runtime"], "SELECT request_id FROM plugin_scoped_file_requests WHERE installation_id=? AND module_key=? ORDER BY created_at,request_id LIMIT 128", s.installation, s.owner)
	if err != nil {
		return nil, err
	}
	result := []any{}
	for _, row := range rows {
		value, err := s.scopedRequest(ctx, row.(map[string]any)["request_id"].(string))
		if err != nil {
			return nil, err
		}
		result = append(result, scopedProgress(value))
	}
	return result, nil
}

// Cancel only discards an explicitly abandoned upload, before any destination could have changed.
func (s *Session) CancelScopedFile(ctx context.Context, id string) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.allowed(true) != nil {
		return ErrForbidden
	}
	value, err := s.scopedRequest(ctx, id)
	if err != nil {
		return err
	}
	if value.Phase != "uploading" {
		return ErrUnknown
	}
	_, err = r.db["runtime"].ExecContext(ctx, "DELETE FROM plugin_scoped_file_requests WHERE request_id=? AND installation_id=? AND phase='uploading'", id, s.installation)
	return err
}
