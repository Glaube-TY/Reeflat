package catalog

import (
	"context"
	"errors"
	"net/http"
	"strconv"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncProgress struct {
	epoch     string
	Remote    *syncv1.Sequence `json:"knownRemoteSeq,omitempty"`
	Persisted syncv1.Sequence  `json:"persistedSeq"`
	Published syncv1.Sequence  `json:"publishedSeq"`
	Last      int64            `json:"lastProgressAtMs,omitempty"`
	Reason    string           `json:"waitReason"`
}

func (h *Host) setSyncProgress(epoch, reason string, remote *syncv1.Sequence, moved bool) {
	for {
		prior := h.syncProgress.Load()
		next := syncProgress{epoch: epoch}
		if prior != nil && prior.epoch == epoch {
			next = *prior
		}
		if remote != nil && (next.Remote == nil || *remote > *next.Remote) {
			current := *remote
			next.Remote = &current
		}
		if moved {
			next.Last = time.Now().UnixMilli()
		}
		next.Reason = reason
		if h.syncProgress.CompareAndSwap(prior, &next) {
			return
		}
	}
}

func (h *Host) readSyncProgress(ctx context.Context) (syncProgress, error) {
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil || binding == nil {
		return syncProgress{Reason: "unbound"}, err
	}
	progress := syncProgress{Reason: "idle"}
	if prior := h.syncProgress.Load(); prior != nil && prior.epoch == binding.Epoch {
		progress = *prior
	}
	if binding.Role == "hub" {
		progress.Last = h.syncMetrics.LastPublication.Load()
	}
	if binding.Paused {
		progress.Reason = "paused"
	}
	progress.Persisted, progress.Published, err = h.root.SyncPosition(ctx, binding.Epoch, binding.Role == "hub")
	return progress, err
}

type syncLimit struct{ delay time.Duration }

func (*syncLimit) Error() string { return "rate_limited" }

func responseFailure(reply *http.Response) error {
	if reply.StatusCode == http.StatusTooManyRequests {
		raw := reply.Header.Get("Retry-After")
		seconds, _ := strconv.ParseUint(raw, 10, 31)
		delay := time.Duration(seconds) * time.Second
		if until, err := http.ParseTime(raw); err == nil {
			now, err := http.ParseTime(reply.Header.Get("Date"))
			if err != nil {
				now = time.Now()
			}
			delay = until.Sub(now)
		}
		return &syncLimit{delay}
	}
	return &syncv1.ProtocolError{Status: reply.StatusCode}
}

func failureKind(err error) string {
	var problem *syncv1.ProtocolError
	var limit *syncLimit
	switch {
	case errors.As(err, &limit):
		return "limited"
	case errors.As(err, &problem):
		switch problem.Status {
		case 401, 403:
			if problem.Code == "device_revoked" || problem.Code == "device_retired" {
				return "revoked"
			}
			return "auth"
		case 429:
			return "limited"
		case 413, 507:
			return "capacity"
		case 423:
			return "maintenance"
		}
		if problem.Status < 500 && !problem.Retryable {
			return "protocol"
		}
	case errors.Is(err, account.ErrAuthentication), errors.Is(err, account.ErrEntitlement), errors.Is(err, storage.ErrForbidden):
		return "auth"
	case errors.Is(err, storage.ErrBodyTooLarge):
		return "capacity"
	case errors.Is(err, storage.ErrIncompatible):
		return "protocol"
	case errors.Is(err, context.Canceled):
		return "cancelled"
	case errors.Is(err, context.DeadlineExceeded):
		return "timeout"
	}
	return "network"
}

type syncBackoff struct {
	handshake, transfer uint
	connected           bool
}

func (b *syncBackoff) authenticated() { b.handshake = 0; b.connected = true }
func (b *syncBackoff) delay(err error) time.Duration {
	attempts := &b.handshake
	if b.connected {
		attempts = &b.transfer
	}
	b.connected = false
	delay := time.Second << min(*attempts, 4)
	*attempts++
	var limit *syncLimit
	if errors.As(err, &limit) {
		return max(delay, limit.delay)
	}
	switch failureKind(err) {
	case "auth", "revoked", "protocol", "capacity":
		return 0
	}
	return delay
}

func (h *Host) leaseWindow(link *syncLink, grant syncv1.Welcome, sent time.Time) error {
	server := int64(grant.ServerTimeMs)
	expires := int64(grant.LeaseExpiresAtMs)
	if server <= 0 || expires <= server {
		return storage.ErrIncompatible
	}
	ttl := time.Duration(min(expires-server, 120000)) * time.Millisecond
	link.deadline = sent.Add(ttl - time.Second)
	remaining := time.Until(link.deadline)
	if remaining < 3*time.Second {
		return context.DeadlineExceeded
	}
	link.renewAt = link.deadline.Add(-min(20*time.Second, remaining/3))
	h.syncMetrics.Record("lease.remaining", remaining)
	h.syncMetrics.Record("lease.proofAge", 120*time.Second-ttl)
	skew := time.UnixMilli(server).Sub(sent.Add(time.Since(sent) / 2))
	switch {
	case skew > 5*time.Second:
		h.syncMetrics.Add("clock.behind", 1)
	case skew < -5*time.Second:
		h.syncMetrics.Add("clock.ahead", 1)
	default:
		h.syncMetrics.Add("clock.close", 1)
	}
	return nil
}

type syncRemainder struct {
	link       *syncLink
	after      syncv1.Sequence
	page       syncv1.Page
	prefetched storage.SyncPage
}

type syncSlice struct {
	remainder *syncRemainder
	start     time.Time
	count     int
	reason    string
}

func (turn *syncSlice) advance(ctx context.Context) bool {
	if turn == nil {
		return false
	}
	turn.count++
	switch {
	case ctx.Err() != nil:
		turn.reason = "cancel"
	case turn.count >= 16:
		turn.reason = "count"
	case syncv1.Transferred(ctx) >= 1<<20:
		turn.reason = "bytes"
	case time.Since(turn.start) >= 200*time.Millisecond:
		turn.reason = "time"
	default:
		return false
	}
	return true
}

type syncGeneration struct {
	link    *syncLink
	domains map[string]int
	stop    context.CancelFunc
	closed  <-chan struct{}
}

type syncRotation struct {
	next syncGeneration
	err  error
}

func (h *Host) syncConnected(ctx context.Context, link *syncLink, domains map[string]int, backoff *syncBackoff) error {
	local, stop, err := h.root.ObserveState()
	if err != nil {
		return err
	}
	defer stop()
	notify := make(chan struct{}, 1)
	cancel, closed, err := openSyncFeed(ctx, link, notify)
	if err != nil {
		return err
	}
	return h.scheduleSync(ctx, syncGeneration{link, domains, cancel, closed}, local, notify, backoff, h.rotateSync, h.transferSync)
}

func (h *Host) rotateSync(ctx context.Context, current *syncLink, notify chan<- struct{}) (syncGeneration, error) {
	next := &syncLink{base: current.base, client: current.client, binding: current.binding}
	work := h.syncMetrics.Work(ctx)
	defer syncv1.Measure(work, "renew")()
	domains, err := h.authenticateSyncLink(work, next)
	if err != nil {
		return syncGeneration{}, err
	}
	if next.grant.Maintenance.Stage != "active" {
		return syncGeneration{}, &syncv1.ProtocolError{Status: 423, Retryable: true}
	}
	cancel, closed, err := openSyncFeed(ctx, next, notify)
	return syncGeneration{next, domains, cancel, closed}, err
}

func (h *Host) transferSync(ctx context.Context, current syncGeneration, push bool, turn *syncSlice) error {
	if !push {
		return h.syncPull(ctx, current.link, current.domains, turn)
	}
	for ctx.Err() == nil {
		sent, err := h.sendWindow(ctx, current.link, max(1, syncv1.MaxPushFrames-turn.count))
		if err != nil || sent == 0 {
			return err
		}
		turn.count += sent - 1
		if turn.advance(ctx) {
			return ctx.Err()
		}
	}
	return ctx.Err()
}

func (h *Host) scheduleSync(parent context.Context, active syncGeneration, local <-chan []storage.SyncStateEvent, notify chan struct{}, backoff *syncBackoff,
	rotate func(context.Context, *syncLink, chan<- struct{}) (syncGeneration, error),
	transfer func(context.Context, syncGeneration, bool, *syncSlice) error) error {
	ctx, cancel := context.WithCancel(parent)
	var tasks sync.WaitGroup
	renewed := make(chan syncRotation)
	finished := make(chan error, 1)
	timer := time.NewTimer(time.Until(active.link.renewAt))
	poll := time.NewTicker(40 * time.Second)
	defer func() {
		timer.Stop()
		poll.Stop()
		cancel()
		active.stop()
		<-active.closed
		tasks.Wait()
		h.background.setRemotePull(false)
	}()
	epoch := active.link.binding.Epoch
	pending := [2]bool{true, true}
	direction := 0
	var turn *syncSlice
	var remainder syncRemainder
	var generation *syncLink
	var stopTransfer context.CancelFunc
	var previous time.Time
	var idleReset <-chan time.Time
	var replay bool
	for ctx.Err() == nil {
		if turn == nil && (pending[0] || pending[1]) {
			idleReset = nil
			if !pending[direction] {
				direction = 1 - direction
			}
			pending[direction] = false
			name := []string{"push", "pull"}[direction]
			turn = &syncSlice{remainder: &remainder, start: time.Now(), reason: "empty"}
			if !previous.IsZero() {
				h.syncMetrics.Record("schedule.interval", turn.start.Sub(previous))
			}
			previous = turn.start
			generation = active.link
			h.setSyncProgress(epoch, name, nil, false)
			current, push, slice := active, direction == 0, turn
			recoverHeld := replay
			replay = false
			work, done := context.WithDeadline(ctx, current.link.deadline)
			stopTransfer = done
			tasks.Go(func() {
				defer done()
				work = h.syncMetrics.Work(work)
				end := syncv1.Measure(work, name)
				var err error
				if recoverHeld && h.root != nil {
					err = h.root.ReplayHeldSyncEntries(work, epoch, current.domains)
				}
				if err == nil {
					err = transfer(work, current, push, slice)
				}
				end()
				finished <- err
			})
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-idleReset:
			idleReset = nil
			backoff.transfer = 0
		case <-active.closed:
			if ctx.Err() != nil {
				return ctx.Err()
			}
			if !time.Now().Before(active.link.deadline) {
				h.syncMetrics.Add("cancel.expired", 1)
			}
			return account.ErrUnavailable
		case <-timer.C:
			current := active.link
			tasks.Go(func() {
				next, err := rotate(ctx, current, notify)
				select {
				case renewed <- syncRotation{next, err}:
				case <-ctx.Done():
					if next.stop != nil {
						next.stop()
						<-next.closed
					}
				}
			})
		case result := <-renewed:
			if result.err != nil {
				if time.Until(active.link.deadline) > 4*time.Second && failureKind(result.err) == "network" {
					timer.Reset(time.Second)
					continue
				}
				return result.err
			}
			if stopTransfer != nil {
				stopTransfer()
			}
			old := active
			active = result.next
			replay = true
			timer.Reset(time.Until(active.link.renewAt))
			old.stop()
			<-old.closed
			h.syncMetrics.Add("lease.switched", 1)
			h.setSyncProgress(epoch, "renewed", &active.link.grant.LatestSeq, false)
			pending[1] = true
		case err := <-finished:
			stopTransfer = nil
			if generation != active.link && errors.Is(err, context.Canceled) && ctx.Err() == nil {
				pending[direction] = true
				err = nil
			}
			if turn.count > 0 {
				backoff.transfer = 0
				idleReset = nil
				h.setSyncProgress(epoch, "moving", nil, true)
			}
			if err != nil {
				turn.reason = "cancel"
				if generation == active.link || !errors.Is(err, context.DeadlineExceeded) {
					h.syncMetrics.Add([]string{"push.cancel", "pull.cancel"}[direction], 1)
					return err
				}
			}
			h.syncMetrics.Add([]string{"push.", "pull."}[direction]+turn.reason, 1)
			if turn.reason != "empty" {
				pending[direction] = true
			}
			direction = 1 - direction
			turn = nil
			if !pending[0] && !pending[1] {
				previous = time.Time{}
				idleReset = time.After(5 * time.Second)
				h.setSyncProgress(epoch, "idle", nil, false)
			}
		case _, open := <-local:
			if !open {
				return context.Canceled
			}
			h.syncMetrics.Add("observer.wake", 1)
			pending[0] = true
		case <-notify:
			pending[1] = true
		case <-h.syncWake:
			pending = [2]bool{true, true}
		case <-poll.C:
			pending = [2]bool{true, true}
		}
	}
	return ctx.Err()
}
