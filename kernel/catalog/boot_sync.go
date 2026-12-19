package catalog

import (
	"context"
	"errors"
	"io"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/s3relay"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var errBootBackground = errors.New("boot_background")

type bootRun struct {
	task     *startupTask
	required bool
	target   syncv1.Sequence
	bytes    int64
	upstream string
}

type bootKey struct{}

type bootReader struct {
	io.ReadCloser
	task *startupTask
}

func (reader bootReader) Read(buffer []byte) (int, error) {
	n, err := reader.ReadCloser.Read(buffer)
	if n > 0 {
		reader.task.advance("", int64(n), 0)
	}
	return n, err
}

func (task *startupTask) watch(cancel context.CancelFunc, required bool, work func() error) error {
	task.begin(cancel, required, time.Now())
	done := make(chan struct{})
	stopped := make(chan struct{})
	go func() {
		defer close(stopped)
		ticker := time.NewTicker(250 * time.Millisecond)
		defer ticker.Stop()
		for {
			select {
			case now := <-ticker.C:
				task.tick(now)
			case <-done:
				return
			}
		}
	}()
	err := work()
	close(done)
	cancel()
	<-stopped
	return err
}

func (h *Host) bootSync(ctx context.Context) error {
	if h.SafeMode() || h.root.RecoveryOffline() {
		return nil
	}
	if h.root.SpaceJoinPending() {
		return storage.ErrGroupUnproven
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return err
	}
	task := &h.startup
	if err = h.loadRelaySettings(ctx); err != nil {
		return err
	}
	relay := h.relay.settings
	join := relay.Phase == "join" && !relay.Paused
	if !join && (binding == nil || binding.Role != "client" || binding.Paused) {
		if relay.Phase != "" && !relay.Paused {
			task.setUpstream("checking")
		}
		return nil
	}
	required := join
	if !join {
		err = h.root.ColdEligible(ctx, binding.Epoch)
		if err != nil && !errors.Is(err, storage.ErrSpaceNotEmpty) {
			return err
		}
		required = err == nil
		if !required && binding.Address == "" && binding.RemoteAddress == "" {
			task.setUpstream("offline")
			return nil
		}
	}
	access := h.syncAccount.Load()
	if access == nil || access.life == nil || h.account == nil {
		task.setUpstream("auth")
		if required {
			return storage.ErrForbidden
		}
		return nil
	}
	s := h.safety
	s.mu.Lock()
	s.record.Network = true
	s.save()
	s.watch()
	s.mu.Unlock()
	var backoff syncBackoff
	for {
		run := &bootRun{task: task, required: required, upstream: "checking"}
		call, cancel := context.WithCancel(context.WithValue(context.WithValue(ctx, syncAccountKey{}, access), bootKey{}, run))
		stop := context.AfterFunc(access.life, cancel)
		err = task.watch(cancel, required, func() error {
			if join {
				if !task.claim() {
					return context.Canceled
				}
				h.relay.mu.Lock()
				defer h.relay.mu.Unlock()
				work := s3relay.WithObjectProgress(call, func(n int) { task.advance("", int64(n), 0) })
				return h.relayTransfer(work, func(work context.Context) error { return h.relayCheck(work, false) })
			}
			return h.runSyncLink(call, *binding, &backoff)
		})
		stop()
		state := h.StartupSnapshot()
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if state.Stage == "failed" || errors.Is(err, storage.ErrGroupUnproven) || errors.Is(err, storage.ErrUnknown) || state.Stage == "publish" && err != nil {
			return errors.Join(storage.ErrGroupUnproven, err)
		}
		if state.Upstream == "deferred" {
			return nil
		}
		if state.ErrorCategory == "timeout" {
			err = context.DeadlineExceeded
		}
		if err == nil {
			task.setUpstream(run.upstream)
			if state.Stage == "publish" {
				return h.rebindGeneration(ctx)
			}
			return nil
		}
		if !join && state.Stage != "probe" {
			if finish := h.root.PublishSyncPending(ctx, binding.Epoch); finish != nil {
				return finish
			}
			persisted, published, check := h.root.SyncPosition(ctx, binding.Epoch, false)
			if check != nil || persisted != published {
				return storage.ErrGroupUnproven
			}
		}
		kind := failureKind(err)
		if !required && access.life.Err() != nil {
			kind = "auth"
		}
		if !required && (kind == "auth" || kind == "revoked") {
			task.setUpstream(kind)
			return nil
		}
		if !required && state.Stage == "probe" && kind == "network" {
			task.setUpstream("offline")
			return nil
		}
		if !task.retry(ctx, kind, backoff.delay(err), required) {
			return ctx.Err()
		}
	}
}

func (task *startupTask) setUpstream(status string) {
	task.mu.Lock()
	defer task.mu.Unlock()
	task.state.Upstream = status
	task.notify()
}

func (task *startupTask) retry(ctx context.Context, kind string, delay time.Duration, required bool) bool {
	task.mu.Lock()
	task.retryAt = time.Now().Add(delay)
	task.state.ErrorCategory = kind
	task.state.Upstream = "pending"
	decision := make(chan string, 1)
	task.decision = decision
	if required {
		actions := []string{"retry", "close"}
		if task.desktop {
			actions = []string{"retry", "choose", "close"}
		}
		task.phase("joinFailed", time.Now(), actions...)
	} else {
		task.phase("syncFailed", time.Now(), "retry", "local", "close")
	}
	task.mu.Unlock()
	select {
	case <-ctx.Done():
		return false
	case action := <-decision:
		if action == "local" {
			return false
		}
	}
	if kind == "limited" {
		select {
		case <-ctx.Done():
			return false
		case <-time.After(time.Until(task.retryAt)):
		}
	}
	return true
}

func (h *Host) rebindGeneration(ctx context.Context) error {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	for _, key := range builtinKeys {
		h.detach(key)
	}
	records, err := h.prepareBuiltins(ctx)
	if err != nil {
		return err
	}
	h.activateRecords(ctx, records)
	return nil
}

func (h *Host) bootPull(ctx context.Context, link *syncLink, domains map[string]int) error {
	run := link.boot
	grant := link.grant
	epoch := grant.Epoch
	run.target = grant.LatestSeq
	if grant.Maintenance.Stage != "active" {
		return storage.ErrConflict
	}
	if run.required && run.target > 0 {
		work := storage.WithColdProgress(ctx, run.task.advance)
		applied, err := h.coldStart(work, link, domains, func(ctx context.Context) error {
			_, err := h.authenticateSyncLink(ctx, link)
			return err
		})
		if err != nil {
			return err
		}
		if applied > 0 {
			run.target = applied
		}
	}
	if h.preparing.Load() {
		h.startup.replay = func(ctx context.Context) error { return h.root.ReplayHeldSyncEntries(ctx, epoch, domains) }
	}
	if err := h.root.ReplayHeldSyncEntries(ctx, epoch, domains); err != nil {
		return err
	}
	after, err := h.root.SyncAfterSeq(ctx, epoch)
	if err != nil {
		return err
	}
	if !run.required && (grant.BaselineRequired || after < grant.FloorSeq || run.target-after > 16) {
		run.upstream = "background"
		return nil
	}
	if after < run.target {
		if err := h.syncPull(ctx, link, domains, nil); err != nil {
			if errors.Is(err, errBootBackground) {
				run.upstream = "background"
				return nil
			}
			return err
		}
	}
	persisted, published, err := h.root.SyncPosition(ctx, epoch, false)
	if err != nil || persisted != published || published < run.target {
		return errors.Join(storage.ErrConflict, err)
	}
	progress, err := h.root.SyncProgress(ctx, epoch)
	if err != nil {
		return err
	}
	pending, err := h.root.SyncPendingCount(ctx)
	if err != nil {
		return err
	}
	if progress.Pending != 0 || progress.Attention || pending > 0 || published != run.target {
		run.upstream = "pending"
	} else {
		run.upstream = "current"
	}
	return nil
}
