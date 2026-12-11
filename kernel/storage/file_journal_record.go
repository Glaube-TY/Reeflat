package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type fileCommitReceipt struct {
	Control  fileControl `json:"control"`
	Previous *string     `json:"previous"`
	Created  int64       `json:"created"`
}

func (r *Root) journalFileRecord(ctx context.Context, db stateReader, module, request string) (*fileRecord, error) {
	var source string
	err := db.QueryRowContext(ctx, "SELECT result_json FROM local_command_receipts WHERE device_id=? AND owner_domain_key=? AND request_id=?", r.localDeviceID, module, request).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, err
	}
	receipt, err := decodeCommandReceipt([]byte(source))
	if err != nil {
		return nil, err
	}
	if receipt.FileVersion == nil {
		return nil, ErrNotFound
	}
	value := receipt.FileVersion
	if value.Control.ModuleKey != module || value.Control.RequestID != request {
		return nil, ErrIncompatible
	}
	return &fileRecord{control: value.Control, previous: value.Previous, created: value.Created, archived: true}, nil
}

func (r *Root) priorCommittedFileObject(ctx context.Context, module, version string) (string, error) {
	var object string
	err := r.db["state"].QueryRowContext(ctx, "SELECT object_id FROM managed_file_versions WHERE version_id=? UNION ALL SELECT json_extract(result_json,'$.fileVersion.control.ObjectID') FROM local_command_receipts WHERE device_id=? AND owner_domain_key=? AND json_extract(result_json,'$.fileVersion.control.VersionID')=? LIMIT 1", version, r.localDeviceID, module, version).Scan(&object)
	if errors.Is(err, sql.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", err
	}
	if !contract.IsID(object) {
		return "", ErrIncompatible
	}
	return object, nil
}
