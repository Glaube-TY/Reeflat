package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) jobBinding(ctx context.Context, write bool) (*binding, error) {
	source, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if source == nil || source.host != h || !source.session.JobsAllowed() {
		return nil, storage.ErrForbidden
	}
	if write {
		stack, _ := ctx.Value(pluginStackKey{}).([]string)
		if contract.IsReadOnly(ctx) || len(stack) != 1 || stack[0] != source.record.Key() {
			return nil, storage.ErrForbidden
		}
	}
	return source, source.current(ctx)
}
func (h *Host) jobDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, method := range []string{"jobs.enqueue", "jobs.get", "jobs.list", "jobs.cancel", "jobs.forget"} {
		write := method != "jobs.get" && method != "jobs.list"
		effect := "read"
		if write {
			effect = "write"
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: method, DomainOperationKey: effect}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			source, err := h.jobBinding(ctx, write)
			if err != nil {
				return nil, err
			}
			if method != "jobs.list" {
				var fields map[string]json.RawMessage
				required := []string{"requestId"}
				if method == "jobs.enqueue" {
					required = append(required, "operationKey", "runAt", "input")
				} else if write {
					required = append(required, "revision")
				}
				if contract.Decode(input, &fields) != nil || len(fields) != len(required) {
					return nil, errors.New("invalid_argument")
				}
				for _, key := range required {
					if fields[key] == nil {
						return nil, errors.New("invalid_argument")
					}
				}
			}
			if method == "jobs.list" {
				if string(input) != "null" {
					return nil, errors.New("invalid_argument")
				}
				jobs, err := source.session.ReadJobs(ctx)
				if err != nil {
					return nil, err
				}
				result := make([]storage.JobSummary, 0, len(jobs))
				for _, job := range jobs {
					result = append(result, storage.JobSummary{RequestID: job.RequestID, OperationKey: job.OperationKey, RunAt: job.RunAt, State: job.State, Revision: job.Revision})
				}
				encoded, err := json.Marshal(result)
				if err != nil {
					return nil, err
				}
				if len(encoded) > runner.MaxResult {
					return nil, storage.ErrBodyTooLarge
				}
				return result, nil
			}
			if method == "jobs.enqueue" {
				var args storage.JobEnqueueRequest
				if contract.Decode(input, &args) != nil {
					return nil, errors.New("invalid_argument")
				}
				result, err := source.session.EnqueueJob(ctx, args)
				if err == nil || errors.Is(err, storage.ErrUnknown) {
					h.background.wakeJobs(source)
				}
				return result, err
			}
			if method == "jobs.get" {
				var args struct {
					RequestID string `json:"requestId"`
				}
				if contract.Decode(input, &args) != nil || !contract.IsID(args.RequestID) {
					return nil, errors.New("invalid_argument")
				}
				jobs, err := source.session.ReadJobs(ctx)
				if err != nil {
					return nil, err
				}
				for _, job := range jobs {
					if job.RequestID == args.RequestID {
						return job, nil
					}
				}
				return nil, nil
			}
			var args struct {
				RequestID string `json:"requestId"`
				Revision  *int64 `json:"revision"`
			}
			if contract.Decode(input, &args) != nil || args.Revision == nil {
				return nil, errors.New("invalid_argument")
			}
			result, err := source.session.ChangeJob(ctx, args.RequestID, *args.Revision, method == "jobs.forget")
			if err == nil || errors.Is(err, storage.ErrUnknown) {
				h.background.wakeJobs(source)
			}
			return result, err
		}})
	}
	return definitions
}

type scheduledWork interface{ process() }
type jobWork struct {
	hub    *backgroundHub
	source *binding
	next   time.Time
	dirty  bool
}

func (hub *backgroundHub) addJobs(source *binding) error {
	if !slices.Contains(source.declaration.RequiredCapabilities, "jobs.own") {
		return nil
	}
	if err := hub.start(); err != nil {
		return err
	}
	hub.mu.Lock()
	if hub.closed || source.closed.Load() {
		hub.mu.Unlock()
		return runner.ErrUnavailable
	}
	hub.jobs[source] = &jobWork{hub: hub, source: source, next: time.Now()}
	hub.mu.Unlock()
	hub.wake()
	return nil
}
func (hub *backgroundHub) wakeJobs(source *binding) {
	hub.mu.Lock()
	if work := hub.jobs[source]; work != nil {
		work.next = time.Now()
		work.dirty = true
	}
	hub.mu.Unlock()
	hub.wake()
}
func (hub *backgroundHub) nextScheduled() (scheduledWork, time.Duration) {
	interval, delay := hub.nextInterval()
	var next scheduledWork
	if interval != nil {
		next = interval
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	for source, job := range hub.jobs {
		if source.closed.Load() || source.backgroundFailed.Load() {
			delete(hub.jobs, source)
			continue
		}
		if source.busy.Load() != 0 {
			continue
		}
		remaining := max(0, time.Until(job.next))
		if next == nil || remaining < delay {
			next, delay = job, remaining
		}
	}
	for source, work := range hub.notifications {
		if due := work.scheduledAt(); !source.closed.Load() && !source.backgroundFailed.Load() && source.busy.Load() == 0 && !due.IsZero() {
			remaining := max(0, time.Until(due))
			if next == nil || remaining < delay {
				next, delay = work, remaining
			}
		}
	}
	for content := range hub.deliveries {
		if !content.surface.closed.Load() && content.surface.source.busy.Load() == 0 {
			return content, 0
		}
	}
	return next, delay
}
func (work *jobWork) process() {
	hub, source := work.hub, work.source
	hub.mu.Lock()
	valid := !hub.closed && hub.jobs[source] == work && !source.closed.Load() && !source.backgroundFailed.Load() && source.busy.Load() == 0
	if valid {
		work.dirty = false
	}
	hub.mu.Unlock()
	if !valid {
		return
	}
	source.busy.Add(1)
	defer source.finishCall()
	next := time.Now().Add(time.Minute)
	defer func() {
		if recover() != nil {
			source.backgroundFailed.Store(true)
		}
		hub.mu.Lock()
		if hub.jobs[source] == work {
			if work.dirty {
				work.next = time.Now()
			} else {
				work.next = next
			}
		}
		hub.mu.Unlock()
		if source.backgroundFailed.Load() {
			source.failRuntime()
		}
	}()
	ctx := source.life
	if source.current(ctx) != nil {
		source.backgroundFailed.Store(true)
		return
	}
	jobs, err := source.session.ReadJobs(ctx)
	if err != nil {
		return
	}
	var selected *storage.PluginJob
	for _, job := range jobs {
		if job.State != "queued" || job.Digest != source.record.Digest() {
			continue
		}
		due, err := contract.ParseUTCTime(job.RunAt)
		if err != nil {
			source.backgroundFailed.Store(true)
			return
		}
		if due.Before(next) {
			next = due
		}
		if !due.After(time.Now()) && selected == nil {
			selected = job
		}
	}
	if selected == nil {
		return
	}
	claim, err := source.session.ClaimJob(ctx, selected.RequestID, selected.Revision)
	if err != nil {
		if errors.Is(err, storage.ErrConflict) {
			next = time.Now()
		}
		return
	}
	source.dirty.Store(true)
	input, _ := json.Marshal(struct {
		JobID string          `json:"jobId"`
		Input json.RawMessage `json:"input"`
	}{claim.Job.RequestID, claim.Job.Input})
	value, callErr := source.invoke(ctx, claim.Job.OperationKey, input)
	var result json.RawMessage
	code := ""
	if callErr != nil {
		code = broker.ErrorCode(callErr)
	} else {
		result, err = contract.MarshalJSON(value)
		if err != nil || len(result) > 4096 {
			code = "body_too_large"
		}
	}
	// Retain the final observation even when stopping has revoked execution authority.
	finish, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := claim.Finish(finish, result, code); err != nil {
		source.dirty.Store(true)
		return
	}
	source.dirty.Store(true)
	next = time.Now()
}
