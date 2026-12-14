package storage

import (
	"context"
	"sync"
)

type UpdateActivity struct {
	Cancellable int `json:"cancellable"`
	WaitOnly    int `json:"wait_only"`
}

type UpdateGate struct {
	mu        sync.Mutex
	active    UpdateActivity
	idle      chan struct{}
	resume    chan struct{}
	interrupt context.Context
	cancel    context.CancelFunc
}

func (g *UpdateGate) Inspect() UpdateActivity {
	g.mu.Lock()
	defer g.mu.Unlock()
	return g.active
}

func (g *UpdateGate) Enter(ctx context.Context, cancellable bool) (context.Context, func()) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.resume != nil {
		return ctx, nil
	}
	if g.active == (UpdateActivity{}) {
		g.idle = make(chan struct{})
	}
	var stop func() bool
	var cancel context.CancelFunc
	if cancellable {
		if g.interrupt == nil {
			g.interrupt, g.cancel = context.WithCancel(context.Background())
		}
		ctx, cancel = context.WithCancel(ctx)
		stop = context.AfterFunc(g.interrupt, cancel)
		g.active.Cancellable++
	} else {
		g.active.WaitOnly++
	}
	return ctx, func() {
		g.mu.Lock()
		defer g.mu.Unlock()
		if cancellable {
			stop()
			cancel()
			g.active.Cancellable--
		} else {
			g.active.WaitOnly--
		}
		if g.active == (UpdateActivity{}) {
			close(g.idle)
			g.idle = nil
		}
	}
}

func (g *UpdateGate) AwaitAdmission(ctx context.Context) func() {
	for {
		if _, done := g.Enter(ctx, false); done != nil {
			return done
		}
		g.mu.Lock()
		resume := g.resume
		g.mu.Unlock()
		if resume != nil {
			select {
			case <-ctx.Done():
				return nil
			case <-resume:
			}
		}
	}
}

func (g *UpdateGate) Drain(ctx context.Context) error {
	g.mu.Lock()
	if g.resume != nil {
		g.mu.Unlock()
		return ErrConflict
	}
	g.resume = make(chan struct{})
	if g.cancel != nil {
		g.cancel()
		g.interrupt = nil
		g.cancel = nil
	}
	idle := g.idle
	g.mu.Unlock()
	if idle != nil {
		select {
		case <-idle:
		case <-ctx.Done():
		}
	}
	if ctx.Err() != nil {
		g.Release()
		return ctx.Err()
	}
	return nil
}

func (g *UpdateGate) Release() {
	g.mu.Lock()
	if g.resume != nil {
		close(g.resume)
		g.resume = nil
	}
	g.mu.Unlock()
}
