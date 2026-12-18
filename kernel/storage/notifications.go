package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type NotificationJob struct {
	JobID              string
	InstallationID     string
	Provider           string
	SourceKey          string
	ID                 string
	OccurrenceKey      string
	FireAt             int64
	ScheduleState      string
	ScheduleGeneration int64
	Payload            json.RawMessage
	PayloadHash        string
	Target             *contract.NotificationTarget
	DeliveryState      string
	DeliveredAt        *int64
	ReadAt             *int64
	ClearedAt          *int64
	UpdatedAt          int64
}

func (job NotificationJob) State() string {
	return digest([]byte(job.JobID + ":" + job.PayloadHash + ":" + strconv.FormatInt(job.ScheduleGeneration, 10)))
}

func (job NotificationJob) Status() string {
	if job.ReadAt != nil {
		return "dismissed"
	}
	if job.DeliveryState != "none" {
		return job.DeliveryState
	}
	return job.ScheduleState
}

type AlarmJob struct {
	JobID string `json:"jobId"`
	State string `json:"state"`
}

type ScheduledAlarmJob struct {
	AlarmJob
	FireAt int64
}

func (r *Root) ScheduledAlarmJobs(ctx context.Context, installations []string, earliest, now, until, bucket int64) ([]ScheduledAlarmJob, error) {
	if len(installations) == 0 {
		return nil, nil
	}
	scope, args := notificationScope(installations)
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return nil, err
	}
	rows, err := r.db["runtime"].QueryContext(ctx, `
		WITH eligible AS (
			SELECT job_id,payload_hash,schedule_generation,fire_at,fire_at/? AS bucket,CASE WHEN fire_at<? THEN 0 ELSE 1 END AS future
			FROM notification_jobs WHERE `+scope+` AND schedule_state='planned' AND delivery_state='none' AND fire_at>=? AND fire_at<?
		), bounded AS (
			SELECT *,DENSE_RANK() OVER (PARTITION BY future ORDER BY bucket) AS slot,
				ROW_NUMBER() OVER (PARTITION BY bucket ORDER BY fire_at,job_id) AS member
			FROM eligible
		)
		SELECT job_id,payload_hash,schedule_generation,fire_at FROM bounded WHERE slot<=16 AND member<=32 ORDER BY fire_at,job_id`,
		append(append([]any{bucket, now}, args...), earliest, until)...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var result []ScheduledAlarmJob
	for rows.Next() {
		var job NotificationJob
		if err := rows.Scan(&job.JobID, &job.PayloadHash, &job.ScheduleGeneration, &job.FireAt); err != nil {
			return nil, err
		}
		if !bareHashPattern.MatchString(job.JobID) || !bareHashPattern.MatchString(job.PayloadHash) || job.ScheduleGeneration < 1 {
			return nil, ErrIncompatible
		}
		result = append(result, ScheduledAlarmJob{AlarmJob{job.JobID, job.State()}, job.FireAt})
	}
	return result, rows.Err()
}

func (r *Root) ApplyAlarmDelivery(ctx context.Context, jobs []AlarmJob, deliveredAt int64, outcome string, allowed map[string]bool, activation bool) ([]NotificationJob, error) {
	if contract.IsReadOnly(ctx) || len(jobs) < 1 || len(jobs) > 32 || !validNotificationTime(deliveredAt) ||
		!slices.Contains([]string{"accepted", "unknown", "failed", "permission-denied"}, outcome) {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return nil, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	var records []NotificationJob
	for _, reference := range jobs {
		if !bareHashPattern.MatchString(reference.JobID) || !bareHashPattern.MatchString(reference.State) {
			return nil, ErrIncompatible
		}
		job, err := notificationJob(ctx, tx, reference.JobID)
		if errors.Is(err, ErrConflict) {
			continue
		}
		if err != nil {
			return nil, err
		}
		if job.State() != reference.State || !allowed[job.InstallationID] || deliveredAt < job.FireAt ||
			deliveredAt-job.FireAt >= (6*time.Hour+15*time.Second).Milliseconds() {
			continue
		}
		if job.DeliveryState == "none" {
			if _, err := tx.ExecContext(ctx, "UPDATE notification_jobs SET delivery_state=?,delivered_at=?,updated_at=? WHERE job_id=? AND delivery_state='none'",
				outcome, deliveredAt, time.Now().UnixMilli(), job.JobID); err != nil {
				return nil, err
			}
			job.DeliveryState, job.DeliveredAt = outcome, &deliveredAt
		}
		if activation && job.ScheduleState == "planned" && job.DeliveryState == "accepted" &&
			job.DeliveredAt != nil && *job.DeliveredAt == deliveredAt {
			records = append(records, job)
		}
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return records, nil
}

type NotificationIntent struct {
	SourceKey string
	Item      contract.NotificationPlanItem
}

const (
	notificationColumns      = "job_id,installation_id,module_key,source_key,notification_id,occurrence_key,fire_at,schedule_state,schedule_generation,payload_json,payload_hash,target_json,delivery_state,delivered_at,read_at,cleared_at,updated_at"
	notificationJobLimit     = 4096
	notificationPayloadLimit = 8192
	notificationRetention    = 30 * 24 * time.Hour
)

var notificationDeliveries = []string{"none", "dispatching", "accepted", "unknown", "missed", "unavailable", "permission-denied", "failed"}

func validNotificationTime(value int64) bool {
	return value >= 0 && value <= 253402300799999
}

func scanNotificationJob(scanner interface{ Scan(...any) error }) (NotificationJob, error) {
	var row NotificationJob
	var payload string
	var target sql.NullString
	err := scanner.Scan(&row.JobID, &row.InstallationID, &row.Provider, &row.SourceKey, &row.ID, &row.OccurrenceKey, &row.FireAt,
		&row.ScheduleState, &row.ScheduleGeneration, &payload, &row.PayloadHash, &target, &row.DeliveryState, &row.DeliveredAt,
		&row.ReadAt, &row.ClearedAt, &row.UpdatedAt)
	if err != nil {
		return row, err
	}
	if target.Valid {
		decoded, err := contract.DecodeNotificationTarget([]byte(target.String))
		if err != nil {
			return row, ErrIncompatible
		}
		row.Target = &decoded
	}
	row.Payload = json.RawMessage(payload)
	return row, validateNotificationJob(row)
}

func readNotificationJobs(ctx context.Context, db sqlQueryer, module string) ([]NotificationJob, error) {
	var args []any
	query := "SELECT " + notificationColumns + " FROM notification_jobs"
	if module != "" {
		query += " WHERE module_key=?"
		args = append(args, module)
	}
	query += " ORDER BY fire_at DESC,job_id LIMIT 4097"
	rows, err := db.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := []NotificationJob{}
	total := 0
	for rows.Next() {
		row, err := scanNotificationJob(rows)
		if err != nil {
			return nil, errors.Join(ErrIncompatible, err)
		}
		total += len(row.Payload)
		if len(result) >= notificationJobLimit || total > 32*1024*1024 {
			return nil, ErrIncompatible
		}
		result = append(result, row)
	}
	return result, rows.Err()
}

func notificationJob(ctx context.Context, db stateReader, id string) (NotificationJob, error) {
	row, err := scanNotificationJob(db.QueryRowContext(ctx, "SELECT "+notificationColumns+" FROM notification_jobs WHERE job_id=?", id))
	if errors.Is(err, sql.ErrNoRows) {
		return row, ErrConflict
	}
	if err != nil {
		return row, errors.Join(ErrIncompatible, err)
	}
	return row, nil
}

func validateNotificationJob(row NotificationJob) error {
	key, err := contract.NotificationKey(row.InstallationID, row.Provider, row.ID, row.OccurrenceKey, row.FireAt)
	if err != nil || key != row.JobID || !contract.PluginKey(row.SourceKey) ||
		row.ScheduleState != "planned" && row.ScheduleState != "cancelled" ||
		row.ScheduleGeneration < 1 || row.ScheduleGeneration > maxSafeInteger ||
		!slices.Contains(notificationDeliveries, row.DeliveryState) || !validNotificationTime(row.UpdatedAt) ||
		(row.DeliveryState == "none") != (row.DeliveredAt == nil) ||
		row.ReadAt != nil && (row.DeliveryState == "none" || row.DeliveryState == "dispatching") ||
		row.ClearedAt != nil && row.ScheduleState != "cancelled" ||
		len(row.Payload) > notificationPayloadLimit || digest(row.Payload) != row.PayloadHash {
		return ErrIncompatible
	}
	for _, stamp := range []*int64{row.DeliveredAt, row.ReadAt, row.ClearedAt} {
		if stamp != nil && !validNotificationTime(*stamp) {
			return ErrIncompatible
		}
	}
	var payload struct {
		Title map[string]string `json:"title"`
		Body  map[string]string `json:"body"`
	}
	if contract.Decode(row.Payload, &payload) != nil {
		return ErrIncompatible
	}
	encoded, err := contract.MarshalJSON(contract.NotificationPlanPage{
		Items: []contract.NotificationPlanItem{{
			ID: row.ID, OccurrenceKey: row.OccurrenceKey, FireAt: time.UnixMilli(row.FireAt).UTC().Format("2006-01-02T15:04:05.000Z"),
			Title: payload.Title, Body: payload.Body, Target: row.Target,
		}},
	})
	if err != nil {
		return ErrIncompatible
	}
	if _, err = contract.DecodeNotificationPlan(encoded); err != nil {
		return ErrIncompatible
	}
	return nil
}

type NotificationFilter struct {
	Installations   []string
	Feed            string
	From, Until     int64
	AfterFire       int64
	AfterID         string
	Limit           int
	ExcludeModule   string
	ExcludeID       string
	OwnInstallation string
	TargetSources   map[string][]string
}

type NotificationCounts struct {
	Unread      int
	Unconfirmed int
}

func notificationScope(installations []string) (string, []any) {
	args := make([]any, len(installations))
	for index, id := range installations {
		args[index] = id
	}
	return "installation_id IN (" + strings.TrimSuffix(strings.Repeat("?,", len(args)), ",") + ")", args
}

func notificationFilter(filter NotificationFilter) (string, []any, error) {
	where, args := notificationScope(filter.Installations)
	switch filter.Feed {
	case "upcoming":
		where += " AND schedule_state='planned' AND delivery_state='none' AND fire_at>=? AND fire_at<?"
		args = append(args, filter.From, filter.Until)
	case "pending":
		where += " AND delivery_state NOT IN ('none','dispatching') AND read_at IS NULL AND cleared_at IS NULL"
	case "history":
		where += " AND delivery_state NOT IN ('none','dispatching') AND (read_at IS NOT NULL OR cleared_at IS NOT NULL)"
	default:
		return "", nil, errors.New("invalid_argument")
	}
	if filter.TargetSources != nil {
		where += " AND (installation_id=?"
		args = append(args, filter.OwnInstallation)
		for _, id := range filter.Installations {
			keys := filter.TargetSources[id]
			if id == filter.OwnInstallation || len(keys) == 0 {
				continue
			}
			where += " OR (installation_id=? AND json_extract(target_json,'$.sourceKey') IN (" +
				strings.TrimSuffix(strings.Repeat("?,", len(keys)), ",") + "))"
			args = append(args, id)
			for _, key := range keys {
				args = append(args, key)
			}
		}
		where += ")"
	}
	if filter.ExcludeModule != "" {
		where += " AND NOT (module_key=? AND notification_id=?)"
		args = append(args, filter.ExcludeModule, filter.ExcludeID)
	}
	return where, args, nil
}

func (r *Root) NotificationPage(ctx context.Context, filter NotificationFilter) ([]NotificationJob, int, error) {
	result := []NotificationJob{}
	if len(filter.Installations) == 0 {
		return result, 0, nil
	}
	if filter.Limit < 1 || filter.Limit > 65 {
		return nil, 0, errors.New("invalid_argument")
	}
	where, args, err := notificationFilter(filter)
	if err != nil {
		return nil, 0, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return nil, 0, err
	}
	db := r.db["runtime"]
	var total int
	if err := db.QueryRowContext(ctx, "SELECT count(*) FROM notification_jobs WHERE "+where, args...).Scan(&total); err != nil {
		return nil, 0, err
	}
	order := "fire_at DESC,job_id DESC"
	operator := "<"
	if filter.Feed == "upcoming" {
		order, operator = "fire_at,job_id", ">"
	}
	if filter.AfterID != "" {
		where += " AND (fire_at,job_id) " + operator + " (?,?)"
		args = append(args, filter.AfterFire, filter.AfterID)
	}
	rows, err := db.QueryContext(ctx, "SELECT "+notificationColumns+" FROM notification_jobs WHERE "+where+" ORDER BY "+order+" LIMIT ?", append(args, filter.Limit)...)
	if err != nil {
		return nil, 0, err
	}
	defer rows.Close()
	for rows.Next() {
		job, err := scanNotificationJob(rows)
		if err != nil {
			return nil, 0, errors.Join(ErrIncompatible, err)
		}
		result = append(result, job)
	}
	return result, total, rows.Err()
}

func (r *Root) NotificationUnread(ctx context.Context, installations []string) (NotificationCounts, error) {
	var counts NotificationCounts
	if len(installations) == 0 {
		return counts, nil
	}
	where, args := notificationScope(installations)
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return counts, err
	}
	err := r.db["runtime"].QueryRowContext(ctx, "SELECT count(*),COALESCE(SUM(delivery_state='unknown'),0) FROM notification_jobs WHERE "+where+
		" AND delivery_state NOT IN ('none','dispatching') AND read_at IS NULL AND cleared_at IS NULL", args...).Scan(&counts.Unread, &counts.Unconfirmed)
	return counts, err
}

func (r *Root) NotificationMinuteCounts(ctx context.Context, installations []string, jobs []NotificationJob) (map[int64]int, error) {
	counts := map[int64]int{}
	if len(installations) == 0 || len(jobs) == 0 {
		return counts, nil
	}
	where, args := notificationScope(installations)
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return nil, err
	}
	for _, job := range jobs {
		start := job.FireAt / 60000 * 60000
		if _, seen := counts[start]; seen {
			continue
		}
		var count int
		if err := r.db["runtime"].QueryRowContext(ctx, "SELECT count(*) FROM notification_jobs WHERE "+where+
			" AND schedule_state='planned' AND delivery_state='none' AND fire_at>=? AND fire_at<?", append(args, start, start+60000)...).Scan(&count); err != nil {
			return nil, err
		}
		counts[start] = count
	}
	return counts, nil
}

func (r *Root) NotificationJob(ctx context.Context, id string) (NotificationJob, error) {
	if !bareHashPattern.MatchString(id) {
		return NotificationJob{}, errors.New("invalid_argument")
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return NotificationJob{}, err
	}
	return notificationJob(ctx, r.db["runtime"], id)
}

func (s *Session) NextNotification(ctx context.Context) (NotificationJob, bool, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.recordDeclaration == nil || len(s.recordDeclaration.NotificationSources) == 0 || s.Current() != nil {
		return NotificationJob{}, false, ErrForbidden
	}
	job, err := scanNotificationJob(r.db["runtime"].QueryRowContext(ctx, "SELECT "+notificationColumns+
		" FROM notification_jobs WHERE module_key=? AND installation_id=? AND schedule_state='planned' AND delivery_state='none' ORDER BY fire_at,job_id LIMIT 1", s.owner, s.installation))
	if errors.Is(err, sql.ErrNoRows) {
		return job, false, nil
	}
	return job, err == nil, err
}

func validateNotificationJobs(db sqlQueryer) error {
	_, err := readNotificationJobs(context.Background(), db, "")
	return err
}

func (r *Root) NotificationJobs(ctx context.Context) ([]NotificationJob, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return nil, ErrForbidden
	}
	return readNotificationJobs(ctx, r.db["runtime"], "")
}

func (r *Root) RecoverNotifications(ctx context.Context) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return ErrForbidden
	}
	_, err := r.db["runtime"].ExecContext(ctx, "UPDATE notification_jobs SET delivery_state='unknown',updated_at=? WHERE delivery_state='dispatching'", time.Now().UnixMilli())
	return err
}

func (s *Session) CheckNotificationTarget(ctx context.Context, target contract.NotificationTarget) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.recordDeclaration == nil || len(s.recordDeclaration.NotificationSources) == 0 || s.Current() != nil {
		return ErrForbidden
	}
	return s.validateNotificationTargets(ctx, []NotificationIntent{{Item: contract.NotificationPlanItem{Target: &target}}})
}

func (s *Session) validateNotificationTargets(ctx context.Context, intents []NotificationIntent) error {
	if !slices.ContainsFunc(intents, func(intent NotificationIntent) bool { return intent.Item.Target != nil }) {
		return nil
	}
	tx, err := s.root.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := s.root.guardState(ctx, tx); err != nil {
		return err
	}
	for _, intent := range intents {
		target := intent.Item.Target
		if target == nil {
			continue
		}
		index := slices.IndexFunc(s.entitySources, func(source contract.PluginEntitySource) bool { return source.Key == target.SourceKey })
		if index < 0 || !contract.IsID(target.EntityID) {
			return ErrForbidden
		}
		entity, err := s.publishedEntity(ctx, tx, s.entitySources[index], target.EntityID)
		if err != nil {
			return err
		}
		if entity.Status != "available" {
			return ErrForbidden
		}
	}
	return tx.Commit()
}

func pruneNotificationJobs(ctx context.Context, tx *sql.Tx, now time.Time) error {
	cutoff := now.Add(-notificationRetention).UnixMilli()
	_, err := tx.ExecContext(ctx, `DELETE FROM notification_jobs WHERE job_id IN (
		SELECT job_id FROM notification_jobs
		WHERE fire_at<=? AND updated_at<=? AND delivery_state<>'dispatching'
		AND (schedule_state='cancelled' OR (delivery_state<>'unknown' AND (read_at IS NOT NULL OR cleared_at IS NOT NULL)))
		ORDER BY fire_at,job_id LIMIT 256
	)`, cutoff, cutoff)
	return err
}

func (s *Session) ReconcileNotifications(ctx context.Context, generation uint64, intents []NotificationIntent) ([]NotificationJob, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.recordDeclaration == nil || len(s.recordDeclaration.NotificationSources) == 0 || s.selection == nil || s.Current() != nil {
		return nil, ErrForbidden
	}
	if generation != r.stateGeneration {
		return nil, ErrConflict
	}
	if len(intents) > notificationJobLimit {
		return nil, ErrBodyTooLarge
	}
	if err := s.validateNotificationTargets(ctx, intents); err != nil {
		return nil, err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	jobs, err := readNotificationJobs(ctx, tx, s.owner)
	if err != nil {
		return nil, err
	}
	existing := make(map[string]NotificationJob, len(jobs))
	for _, row := range jobs {
		existing[row.JobID] = row
	}
	now := time.Now()
	wanted := make(map[[2]string]bool, len(intents))
	retained := make(map[string]bool, len(intents))
	next := make([]NotificationJob, 0, len(intents))
	for _, intent := range intents {
		item := intent.Item
		logical := [2]string{item.ID, item.OccurrenceKey}
		if wanted[logical] || !contract.PluginKey(intent.SourceKey) {
			return nil, ErrIncompatible
		}
		wanted[logical] = true
		fire, err := contract.ParseUTCTime(item.FireAt)
		if err != nil {
			return nil, err
		}
		key, err := contract.NotificationKey(s.installation, s.owner, item.ID, item.OccurrenceKey, fire.UnixMilli())
		if err != nil {
			return nil, err
		}
		retained[key] = true
		if _, present := existing[key]; !present && fire.Before(now.Add(-notificationRetention)) {
			continue
		}
		payload, err := contract.MarshalJSON(map[string]any{"title": item.Title, "body": item.Body})
		if err != nil {
			return nil, err
		}
		row := NotificationJob{
			JobID: key, InstallationID: s.installation, Provider: s.owner, SourceKey: intent.SourceKey, ID: item.ID,
			OccurrenceKey: item.OccurrenceKey, FireAt: fire.UnixMilli(), ScheduleState: "planned", ScheduleGeneration: 1,
			Payload: payload, PayloadHash: digest(payload), Target: item.Target, DeliveryState: "none", UpdatedAt: now.UnixMilli(),
		}
		if old, present := existing[key]; present {
			if old.SourceKey != row.SourceKey {
				return nil, ErrIncompatible
			}
			targetMatches := old.Target == nil && row.Target == nil || old.Target != nil && row.Target != nil && *old.Target == *row.Target
			if old.DeliveryState != "none" || old.ScheduleState == "planned" && old.PayloadHash == row.PayloadHash && targetMatches {
				next = append(next, old)
				continue
			}
			row.ScheduleGeneration = old.ScheduleGeneration + 1
		}
		if validateNotificationJob(row) != nil {
			return nil, ErrIncompatible
		}
		next = append(next, row)
	}
	for _, old := range jobs {
		if old.ScheduleState != "planned" || retained[old.JobID] {
			continue
		}
		if _, err := tx.ExecContext(ctx, "UPDATE notification_jobs SET schedule_state='cancelled',cleared_at=CASE WHEN read_at IS NULL THEN COALESCE(cleared_at,?) ELSE cleared_at END,updated_at=? WHERE job_id=?", now.UnixMilli(), now.UnixMilli(), old.JobID); err != nil {
			return nil, err
		}
	}
	if err := pruneNotificationJobs(ctx, tx, now); err != nil {
		return nil, err
	}
	for _, row := range next {
		old, present := existing[row.JobID]
		if present && row.ScheduleGeneration == old.ScheduleGeneration {
			continue
		}
		var target any
		if row.Target != nil {
			body, err := contract.MarshalJSON(row.Target)
			if err != nil {
				return nil, err
			}
			target = string(body)
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO notification_jobs("+notificationColumns+") VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) "+
			"ON CONFLICT(job_id) DO UPDATE SET payload_json=excluded.payload_json,payload_hash=excluded.payload_hash,target_json=excluded.target_json,schedule_state='planned',schedule_generation=excluded.schedule_generation,cleared_at=NULL,updated_at=excluded.updated_at WHERE notification_jobs.delivery_state='none'",
			row.JobID, row.InstallationID, row.Provider, row.SourceKey, row.ID, row.OccurrenceKey, row.FireAt, row.ScheduleState, row.ScheduleGeneration,
			string(row.Payload), row.PayloadHash, target, row.DeliveryState, nil, nil, nil, row.UpdatedAt)
		if err != nil {
			return nil, err
		}
	}
	var total, payloadBytes int
	if err := tx.QueryRowContext(ctx, "SELECT count(*),COALESCE(sum(length(CAST(payload_json AS BLOB))),0) FROM notification_jobs").Scan(&total, &payloadBytes); err != nil {
		return nil, err
	}
	if total > notificationJobLimit || payloadBytes > 32*1024*1024 {
		return nil, ErrBodyTooLarge
	}
	if generation != r.stateGeneration || s.Current() != nil {
		return nil, ErrConflict
	}
	if err = tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return next, nil
}

func (s *Session) ClaimNotification(ctx context.Context, id, state string, generation uint64, policy NotificationPolicyValue, startedAt, now int64) (bool, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || s.recordDeclaration == nil || len(s.recordDeclaration.NotificationSources) == 0 || s.Current() != nil {
		return false, ErrForbidden
	}
	if generation != r.stateGeneration {
		return false, ErrConflict
	}
	if !policy.Enabled {
		return false, ErrForbidden
	}
	row, err := notificationJob(ctx, r.db["runtime"], id)
	if err != nil {
		return false, err
	}
	if row.InstallationID != s.installation || row.State() != state || row.ScheduleState != "planned" || row.DeliveryState != "none" || row.FireAt > now {
		return false, ErrConflict
	}
	delivery := "dispatching"
	if row.FireAt < max(startedAt, policy.EnabledAt) {
		delivery = "missed"
	}
	err = writeNotificationResult(ctx, r.db["runtime"], "UPDATE notification_jobs SET delivery_state=?,delivered_at=?,updated_at=? WHERE job_id=? AND schedule_generation=? AND schedule_state='planned' AND delivery_state='none'",
		delivery, now, now, id, row.ScheduleGeneration)
	return delivery == "dispatching" && err == nil, err
}

func (s *Session) NotificationDispatchCurrent(ctx context.Context, id, state string, generation uint64, policy NotificationPolicyValue) error {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if s.Current() != nil || generation != r.stateGeneration {
		return ErrForbidden
	}
	row, err := notificationJob(ctx, r.db["runtime"], id)
	if err != nil {
		return err
	}
	if !policy.Enabled || row.InstallationID != s.installation || row.State() != state ||
		row.ScheduleState != "planned" || row.DeliveryState != "dispatching" || row.FireAt < policy.EnabledAt {
		return ErrForbidden
	}
	return nil
}

func (s *Session) FinishNotification(ctx context.Context, id, state, delivery string) error {
	if !slices.Contains([]string{"accepted", "unknown", "missed", "unavailable", "permission-denied", "failed", "cancelled"}, delivery) {
		return errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if contract.IsReadOnly(ctx) || r.RequireRuntime() != nil {
		return ErrForbidden
	}
	row, err := notificationJob(ctx, r.db["runtime"], id)
	if err != nil {
		return err
	}
	if row.InstallationID != s.installation || row.State() != state || row.DeliveryState != "dispatching" {
		return ErrConflict
	}
	now := time.Now().UnixMilli()
	if delivery == "cancelled" {
		return writeNotificationResult(ctx, r.db["runtime"], "UPDATE notification_jobs SET schedule_state='cancelled',delivery_state='none',delivered_at=NULL,cleared_at=?,updated_at=? WHERE job_id=? AND schedule_generation=?",
			now, now, id, row.ScheduleGeneration)
	}
	return writeNotificationResult(ctx, r.db["runtime"], "UPDATE notification_jobs SET delivery_state=?,updated_at=? WHERE job_id=? AND schedule_generation=?",
		delivery, now, id, row.ScheduleGeneration)
}

func (r *Root) DismissNotification(ctx context.Context, id, state string) error {
	if contract.IsReadOnly(ctx) || !bareHashPattern.MatchString(id) || !bareHashPattern.MatchString(state) {
		return ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.RequireRuntime() != nil {
		return ErrForbidden
	}
	row, err := notificationJob(ctx, r.db["runtime"], id)
	if err != nil {
		return err
	}
	if row.State() != state || row.DeliveryState == "none" || row.DeliveryState == "dispatching" {
		return ErrConflict
	}
	if row.ReadAt != nil {
		return nil
	}
	now := time.Now().UnixMilli()
	return writeNotificationResult(ctx, r.db["runtime"], "UPDATE notification_jobs SET read_at=?,updated_at=? WHERE job_id=? AND schedule_generation=? AND read_at IS NULL",
		now, now, id, row.ScheduleGeneration)
}

func writeNotificationResult(ctx context.Context, db *sql.DB, statement string, args ...any) error {
	result, err := db.ExecContext(ctx, statement, args...)
	if err != nil {
		return errors.Join(ErrUnknown, err)
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return ErrConflict
	}
	return nil
}
