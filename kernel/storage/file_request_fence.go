package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"time"
)

const fileRequestFenceScope = "native:file-request-fences"

type fileRequestFence struct {
	Format            int    `json:"format"`
	FileID            string `json:"fileId"`
	ExpectedRevision  int64  `json:"expectedRevision"`
	ObservedRevision  int64  `json:"observedRevision"`
	ObservedVersionID string `json:"observedVersionId"`
}

func (s *Session) fileRequestFence(ctx context.Context, request string) (*fileRequestFence, error) {
	var body string
	err := s.root.db["core"].QueryRowContext(ctx, "SELECT CASE WHEN length(CAST(value_json AS BLOB))<=1024 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", fileRequestFenceScope, s.owner+":"+request).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var value fileRequestFence
	if contract.Decode([]byte(body), &value) != nil || value.Format != 1 || !contract.IsID(value.FileID) || !contract.IsID(value.ObservedVersionID) || value.ExpectedRevision < 0 || value.ObservedRevision <= value.ExpectedRevision || value.ObservedRevision > maxSafeInteger {
		return nil, ErrIncompatible
	}
	return &value, nil
}
func (s *Session) requireFileRequestOpen(ctx context.Context, request string) error {
	value, err := s.fileRequestFence(ctx, request)
	if err != nil {
		return err
	}
	if value != nil {
		return ErrConflict
	}
	return nil
}

// Only an unadmitted request can be fenced. Retained input remains Unknown and is never discarded.
func (s *Session) fenceFileRequest(ctx context.Context, request FileMutationRequest, current fileControl) (*fileRequestFence, error) {
	value, err := s.fileRequestFence(ctx, request.RequestID)
	if err != nil {
		return nil, err
	}
	if value != nil {
		if value.FileID != request.FileID || value.ExpectedRevision != request.ExpectedRevision {
			return nil, ErrConflict
		}
		return value, nil
	}
	var pending int
	if err := s.root.db["runtime"].QueryRowContext(ctx, "SELECT count(*) FROM ("+fileInputRowsSQL+") WHERE module_key=? AND request_id=?", s.owner, request.RequestID).Scan(&pending); err != nil {
		return nil, err
	}
	if pending != 0 {
		return nil, nil
	}
	var count, own int
	if err := s.root.db["core"].QueryRowContext(ctx, "SELECT count(*),coalesce(sum(setting_key>=? AND setting_key<?),0) FROM app_settings WHERE scope=?", s.owner+":", s.owner+";", fileRequestFenceScope).Scan(&count, &own); err != nil {
		return nil, err
	}
	if count >= 4096 || own >= 128 {
		return nil, errors.New("protected_input_quota_exceeded")
	}
	value = &fileRequestFence{1, request.FileID, request.ExpectedRevision, current.ExpectedRevision + 1, current.VersionID}
	body, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	if err := s.allowed(true); err != nil {
		return nil, err
	}
	if _, err = s.root.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)", fileRequestFenceScope, s.owner+":"+request.RequestID, string(body), time.Now().Unix()); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return value, nil
}
