package runner

import (
	"context"
	"sync"
	"time"
)

const maxInteractionWait = 2 * time.Minute
const maxStorageWait = 30 * time.Second

type interactionBudgetKey struct{}
type invocationBudget struct {
	mu                           sync.Mutex
	ctx                          context.Context
	cancel                       context.CancelFunc
	timer                        *time.Timer
	started                      time.Time
	normal, interaction, storage time.Duration
	waiting, closed              bool
}

func newInvocationBudget(parent context.Context, normal, interaction time.Duration) *invocationBudget {
	ctx, cancel := context.WithCancel(parent)
	budget := &invocationBudget{ctx: ctx, cancel: cancel, normal: normal, interaction: interaction, storage: maxStorageWait, started: time.Now()}
	budget.timer = time.AfterFunc(normal, cancel)
	return budget
}
func (b *invocationBudget) close() {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.closed = true
	if b.timer != nil {
		b.timer.Stop()
	}
	b.cancel()
}
func (b *invocationBudget) begin(ctx context.Context) (context.Context, func() error, error) {
	return b.beginWait(ctx, false)
}
func (b *invocationBudget) beginStorage(ctx context.Context) (context.Context, func() error, error) {
	return b.beginWait(ctx, true)
}
func (b *invocationBudget) beginWait(ctx context.Context, storage bool) (context.Context, func() error, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	remaining := &b.interaction
	if storage {
		remaining = &b.storage
	}
	if b.closed || b.waiting || *remaining <= 0 || ctx.Err() != nil || b.timer == nil || !b.timer.Stop() {
		return nil, nil, ErrLimit
	}
	b.normal -= time.Since(b.started)
	if b.normal <= 0 {
		b.cancel()
		return nil, nil, ErrLimit
	}
	b.waiting = true
	b.timer = nil
	wait, cancel := context.WithTimeout(ctx, *remaining)
	started := time.Now()
	finish := func() error {
		expired := wait.Err()
		cancel()
		b.mu.Lock()
		defer b.mu.Unlock()
		*remaining -= time.Since(started)
		b.waiting = false
		if !b.closed && b.ctx.Err() == nil {
			b.started = time.Now()
			b.timer = time.AfterFunc(b.normal, b.cancel)
		}
		if expired != nil || *remaining <= 0 {
			return ErrLimit
		}
		return b.ctx.Err()
	}
	return wait, finish, nil
}

// WaitForInteraction is trusted Host composition, called only after View/capability authorization.
func WaitForInteraction(ctx context.Context, wait func(context.Context) error) (resultErr error) {
	budget, _ := ctx.Value(interactionBudgetKey{}).(*invocationBudget)
	var interaction context.Context
	var finish func() error
	if budget == nil {
		next, cancel := context.WithTimeout(ctx, maxInteractionWait)
		interaction = next
		finish = func() error { err := next.Err(); cancel(); return err }
	} else {
		var err error
		interaction, finish, err = budget.begin(ctx)
		if err != nil {
			return err
		}
	}
	defer func() {
		if err := finish(); resultErr == nil {
			resultErr = err
		}
	}()
	return wait(interaction)
}
