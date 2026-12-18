package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"regexp"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxJobRevision int64 = 9007199254740991

type PluginJob struct {
	RequestID    string          `json:"requestId"`
	RunAt        string          `json:"runAt"`
	Input        json.RawMessage `json:"input"`
	OperationKey string          `json:"operationKey"`
	Digest       string          `json:"digest"`
	State        string          `json:"state"`
	Revision     int64           `json:"revision"`
	Result       json.RawMessage `json:"result"`
	Error        *string         `json:"error"`
}
type JobEnqueueRequest struct {
	RequestID    string          `json:"requestId"`
	RunAt        string          `json:"runAt"`
	Input        json.RawMessage `json:"input"`
	OperationKey string          `json:"operationKey"`
}
type JobSummary struct {
	RequestID    string `json:"requestId"`
	OperationKey string `json:"operationKey"`
	RunAt        string `json:"runAt"`
	State        string `json:"state"`
	Revision     int64  `json:"revision"`
}

var jobErrorPattern = regexp.MustCompile("^[a-z_]{1,64}$")

func jobJSON(value json.RawMessage) (json.RawMessage, error) {
	if len(value) > 16384 {
		return nil, ErrBodyTooLarge
	}
	if len(value) == 0 {
		return nil, errors.New("invalid_argument")
	}
	var wrapper struct {
		Value any `json:"value"`
	}
	if contract.Decode(append(append([]byte("{\"value\":"), value...), '}'), &wrapper) != nil {
		return nil, errors.New("invalid_argument")
	}
	normalized, err := contract.NormalizeJSON(value)
	if err != nil {
		return nil, errors.New("invalid_argument")
	}
	if len(normalized) > 4096 {
		return nil, ErrBodyTooLarge
	}
	return normalized, nil
}
func (s *Session) JobsAllowed() bool { return s.recordDeclaration != nil && s.Current() == nil }
func (r *Root) readPluginJobs(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, record *PluginInstallation) ([]*PluginJob, *string, error) {
	var raw sql.NullString
	err := db.QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=1048576 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+record.device, "plugin-jobs:"+record.id).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return []*PluginJob{}, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	if !raw.Valid {
		return nil, nil, ErrIncompatible
	}
	var fields map[string]json.RawMessage
	var stored struct {
		Format         int          `json:"format"`
		Owner          string       `json:"owner"`
		InstallationID string       `json:"installationId"`
		Jobs           []*PluginJob `json:"jobs"`
	}
	source := []byte(raw.String)
	if contract.DecodeControlMetadata(source, &fields) != nil || len(fields) != 4 || contract.DecodeControlMetadata(source, &stored) != nil || stored.Format != 1 || stored.Owner != record.key || stored.InstallationID != record.id || stored.Jobs == nil || len(stored.Jobs) > 64 {
		return nil, nil, ErrIncompatible
	}
	for _, key := range []string{"format", "owner", "installationId", "jobs"} {
		if fields[key] == nil {
			return nil, nil, ErrIncompatible
		}
	}
	normalized, err := contract.NormalizeJSON(source)
	if err != nil || !bytes.Equal(normalized, source) {
		return nil, nil, ErrIncompatible
	}
	var rows []json.RawMessage
	if json.Unmarshal(fields["jobs"], &rows) != nil {
		return nil, nil, ErrIncompatible
	}
	seen := map[string]bool{}
	for i, job := range stored.Jobs {
		var fields map[string]json.RawMessage
		if job == nil || contract.Decode(rows[i], &fields) != nil || len(fields) != 9 || !contract.IsID(job.RequestID) || !contract.PluginKey(job.OperationKey) || !bareHashPattern.MatchString(job.Digest) || job.Revision < 1 || job.Revision > maxJobRevision || job.Error != nil && !jobErrorPattern.MatchString(*job.Error) {
			return nil, nil, ErrIncompatible
		}
		for _, key := range []string{"requestId", "operationKey", "digest", "runAt", "input", "state", "revision", "result", "error"} {
			if fields[key] == nil {
				return nil, nil, ErrIncompatible
			}
		}
		switch job.State {
		case "queued", "running", "completed", "failed", "unknown", "cancelled":
		default:
			return nil, nil, ErrIncompatible
		}
		if _, err := contract.ParseUTCTime(job.RunAt); err != nil {
			return nil, nil, ErrIncompatible
		}
		if _, err := jobJSON(job.Input); err != nil {
			return nil, nil, ErrIncompatible
		}
		if _, err := jobJSON(job.Result); err != nil {
			return nil, nil, ErrIncompatible
		}
		if seen[job.RequestID] {
			return nil, nil, ErrIncompatible
		}
		seen[job.RequestID] = true
	}
	return stored.Jobs, &raw.String, nil
}
func (s *Session) ReadJobs(ctx context.Context) ([]*PluginJob, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.JobsAllowed() {
		return nil, ErrForbidden
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	jobs, _, err := r.readPluginJobs(ctx, r.db["core"], s.selection)
	if err != nil {
		return nil, err
	}
	return jobs, s.Current()
}
func (r *Root) changePluginJobs(ctx context.Context, record *PluginInstallation, guard func(*sql.Tx) error, update func([]*PluginJob) (any, bool, error)) (result any, resultErr error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if record == nil {
		return nil, ErrForbidden
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if guard != nil {
		if err := guard(tx); err != nil {
			return nil, err
		}
	}
	jobs, previous, err := r.readPluginJobs(ctx, tx, record)
	if err != nil {
		return nil, err
	}
	result, changed, err := update(jobs)
	if err != nil {
		return nil, err
	}
	if !changed {
		if guard != nil {
			if err := guard(tx); err != nil {
				return nil, err
			}
		}
		return result, nil
	}
	stored := struct {
		Format         int          `json:"format"`
		Owner          string       `json:"owner"`
		InstallationID string       `json:"installationId"`
		Jobs           []*PluginJob `json:"jobs"`
	}{1, record.key, record.id, jobs}
	// Appending/removing changes the slice header as well as its elements.
	if replacement, ok := result.(jobListChange); ok {
		stored.Jobs = replacement.jobs
		result = replacement.value
	}
	encoded, err := json.Marshal(stored)
	if err != nil {
		return nil, err
	}
	encoded, err = contract.NormalizeJSON(encoded)
	if err != nil {
		return nil, err
	}
	if len(encoded) > 1048576 {
		return nil, ErrBodyTooLarge
	}
	attempted := false
	defer func() {
		if attempted && resultErr != nil {
			result = nil
			resultErr = errors.Join(ErrUnknown, resultErr)
		}
	}()
	if guard != nil {
		if err := guard(tx); err != nil {
			return nil, err
		}
	}
	scope, key := "device:"+record.device, "plugin-jobs:"+record.id
	attempted = true
	var write sql.Result
	if previous == nil {
		write, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?)", scope, key, string(encoded), time.Now().Unix(), scope, key)
	} else {
		write, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(encoded), time.Now().Unix(), scope, key, *previous)
	}
	if err != nil {
		return nil, err
	}
	count, err := write.RowsAffected()
	if err != nil || count != 1 {
		return nil, errors.Join(ErrConflict, err)
	}
	if r.fail != nil {
		if err := r.fail("jobs-written"); err != nil {
			return nil, err
		}
	}
	_, actual, err := r.readPluginJobs(ctx, tx, record)
	if err != nil || actual == nil || *actual != string(encoded) {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if guard != nil {
		if err := guard(tx); err != nil {
			return nil, err
		}
	}
	if err := tx.Commit(); err != nil {
		return nil, err
	}
	if r.fail != nil {
		if err := r.fail("jobs-committed"); err != nil {
			return nil, err
		}
	}
	if guard != nil {
		if err := guard(nil); err != nil {
			return nil, err
		}
	}
	return result, nil
}

type jobListChange struct {
	jobs  []*PluginJob
	value any
}

func (s *Session) jobGuard(ctx context.Context, tx *sql.Tx) error {
	if s.recordDeclaration == nil {
		return ErrForbidden
	}
	if tx == nil {
		return s.Current()
	}
	return s.currentSelection(ctx, tx)
}
func jobByID(jobs []*PluginJob, id string) *PluginJob {
	for _, job := range jobs {
		if job.RequestID == id {
			return job
		}
	}
	return nil
}
func (s *Session) EnqueueJob(ctx context.Context, request JobEnqueueRequest) (*PluginJob, error) {
	if contract.IsReadOnly(ctx) || s.recordDeclaration == nil {
		return nil, ErrForbidden
	}
	if !contract.IsID(request.RequestID) {
		return nil, errors.New("invalid_argument")
	}
	if _, err := contract.ParseUTCTime(request.RunAt); err != nil {
		return nil, err
	}
	input, err := jobJSON(request.Input)
	if err != nil {
		return nil, err
	}
	var wrapper struct {
		Value any `json:"value"`
	}
	if contract.Decode(append(append([]byte("{\"value\":"), input...), '}'), &wrapper) != nil {
		return nil, errors.New("invalid_argument")
	}
	operation, ok := s.recordDeclaration.Operation(request.OperationKey)
	if !ok || !operation.InputSchema.Accepts(map[string]any{"jobId": request.RequestID, "input": wrapper.Value}) {
		return nil, errors.New("invalid_argument")
	}
	result, err := s.root.changePluginJobs(ctx, s.selection, func(tx *sql.Tx) error { return s.jobGuard(ctx, tx) }, func(jobs []*PluginJob) (any, bool, error) {
		if previous := jobByID(jobs, request.RequestID); previous != nil {
			if previous.OperationKey != request.OperationKey || previous.Digest != s.selection.digest || previous.RunAt != request.RunAt || !bytes.Equal(previous.Input, input) {
				return nil, false, ErrConflict
			}
			return previous, false, nil
		}
		if len(jobs) >= 64 {
			return nil, false, errors.New("plugin_storage_quota_exceeded")
		}
		next := &PluginJob{RequestID: request.RequestID, RunAt: request.RunAt, Input: input, OperationKey: request.OperationKey, Digest: s.selection.digest, State: "queued", Revision: 1, Result: json.RawMessage("null")}
		return jobListChange{append(jobs, next), next}, true, nil
	})
	if err != nil {
		return nil, err
	}
	return result.(*PluginJob), nil
}
func (s *Session) ChangeJob(ctx context.Context, id string, revision int64, forget bool) (*PluginJob, error) {
	if contract.IsReadOnly(ctx) || s.recordDeclaration == nil {
		return nil, ErrForbidden
	}
	if !contract.IsID(id) || revision < 1 || revision > maxJobRevision || !forget && revision == maxJobRevision {
		return nil, errors.New("invalid_argument")
	}
	result, err := s.root.changePluginJobs(ctx, s.selection, func(tx *sql.Tx) error { return s.jobGuard(ctx, tx) }, func(jobs []*PluginJob) (any, bool, error) {
		previous := jobByID(jobs, id)
		if previous == nil {
			return nil, false, ErrNotFound
		}
		if previous.Revision != revision {
			return nil, false, ErrConflict
		}
		if forget {
			if previous.State != "completed" && previous.State != "failed" && previous.State != "cancelled" {
				return nil, false, ErrConflict
			}
			remaining := make([]*PluginJob, 0, len(jobs)-1)
			for _, job := range jobs {
				if job != previous {
					remaining = append(remaining, job)
				}
			}
			return jobListChange{remaining, previous}, true, nil
		}
		if previous.State != "queued" {
			return nil, false, ErrConflict
		}
		previous.State = "cancelled"
		previous.Revision++
		return previous, true, nil
	})
	if err != nil {
		return nil, err
	}
	return result.(*PluginJob), nil
}

// JobClaim is a native completion capability for one durable running claim, never a Guest object.
type JobClaim struct {
	root     *Root
	record   *PluginInstallation
	id       string
	revision int64
	Job      PluginJob
}

func (s *Session) ClaimJob(ctx context.Context, id string, revision int64) (*JobClaim, error) {
	if s.recordDeclaration == nil || contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	result, err := s.root.changePluginJobs(ctx, s.selection, func(tx *sql.Tx) error { return s.jobGuard(ctx, tx) }, func(jobs []*PluginJob) (any, bool, error) {
		job := jobByID(jobs, id)
		if job == nil || job.State != "queued" || job.Revision != revision || job.Digest != s.selection.digest || revision >= maxJobRevision-1 {
			return nil, false, ErrConflict
		}
		due, err := contract.ParseUTCTime(job.RunAt)
		if err != nil || due.After(time.Now()) {
			return nil, false, ErrConflict
		}
		job.State = "running"
		job.Revision++
		return job, true, nil
	})
	if err != nil {
		return nil, err
	}
	job := result.(*PluginJob)
	return &JobClaim{s.root, s.selection, id, job.Revision, *job}, nil
}
func (claim *JobClaim) Finish(ctx context.Context, result json.RawMessage, code string) error {
	state := "completed"
	if code != "" {
		state = "unknown"
		result = json.RawMessage("null")
		if !jobErrorPattern.MatchString(code) {
			code = "plugin_job_failed"
		}
	}
	encoded, err := jobJSON(result)
	if err != nil {
		return err
	}
	_, err = claim.root.changePluginJobs(ctx, claim.record, nil, func(jobs []*PluginJob) (any, bool, error) {
		job := jobByID(jobs, claim.id)
		if job == nil || job.State != "running" || job.Revision != claim.revision || job.Digest != claim.record.digest {
			return nil, false, ErrConflict
		}
		job.State = state
		job.Result = encoded
		job.Revision++
		if code != "" {
			job.Error = &code
		}
		return job, true, nil
	})
	return err
}
func (r *Root) RecoverPluginJobs(ctx context.Context, device string) error {
	records, err := r.PluginInstallations(ctx, device)
	if err != nil {
		return err
	}
	for _, record := range records {
		if _, err := r.RecoverInstallationJobs(ctx, record); err != nil {
			return err
		}
	}
	return nil
}
func (r *Root) RecoverInstallationJobs(ctx context.Context, record *PluginInstallation) (bool, error) {
	queued := false
	_, err := r.changePluginJobs(ctx, record, nil, func(jobs []*PluginJob) (any, bool, error) {
		changed := false
		for _, job := range jobs {
			if job.State == "queued" && job.Digest == record.Digest() {
				queued = true
			}
			if job.State == "running" {
				if job.Revision >= maxJobRevision {
					return nil, false, ErrIncompatible
				}
				code := "plugin_outcome_unknown"
				job.State = "unknown"
				job.Error = &code
				job.Revision++
				changed = true
			}
		}
		return nil, changed, nil
	})
	return queued, err
}
