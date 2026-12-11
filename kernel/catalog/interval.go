package catalog

import (
	"context"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/runner"
)

type intervalWork struct {
	hub    *backgroundHub
	source *binding
	key    string
	period time.Duration
	next   time.Time
}

func (hub *backgroundHub) addIntervals(source *binding) error {
	if len(source.declaration.Intervals) == 0 {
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
	for _, item := range source.declaration.Intervals {
		period := time.Duration(item.PeriodMS) * time.Millisecond
		hub.intervals[source] = append(hub.intervals[source], &intervalWork{hub: hub, source: source, key: item.Key, period: period, next: time.Now().Add(period)})
	}
	hub.mu.Unlock()
	hub.wake()
	return nil
}

func (hub *backgroundHub) nextInterval() (*intervalWork, time.Duration) {
	hub.mu.Lock()
	defer hub.mu.Unlock()
	var next *intervalWork
	for source, items := range hub.intervals {
		if source.closed.Load() || source.backgroundFailed.Load() {
			delete(hub.intervals, source)
			continue
		}
		if source.busy.Load() != 0 {
			continue
		}
		for _, work := range items {
			if work.next.IsZero() {
				continue
			}
			if next == nil || work.next.Before(next.next) {
				next = work
			}
		}
	}
	if next == nil {
		return nil, time.Hour
	}
	return next, max(0, time.Until(next.next))
}

func (b *binding) finishCall() {
	b.busy.Add(-1)
	if b.backgroundFailed.Load() {
		b.failRuntime()
	}
	if b.dirty.Swap(false) {
		b.host.background.invalidate(b)
	}
	b.host.background.wake()
}

func (work *intervalWork) process() {
	hub, source := work.hub, work.source
	hub.mu.Lock()
	valid := !hub.closed && !source.closed.Load() && !source.backgroundFailed.Load() && !work.next.IsZero() && !time.Now().Before(work.next)
	if !valid || source.busy.Load() != 0 {
		hub.mu.Unlock()
		return
	}
	work.next = time.Time{}
	hub.mu.Unlock()
	again := false
	defer func() {
		if recover() != nil {
			source.backgroundFailed.Store(true)
		}
		hub.mu.Lock()
		if again && !hub.closed && !source.closed.Load() && !source.backgroundFailed.Load() {
			work.next = time.Now().Add(work.period)
		}
		hub.mu.Unlock()
		if source.backgroundFailed.Load() {
			source.failRuntime()
		}
		hub.wake()
	}()
	ctx := context.WithValue(source.life, pluginBindingKey{}, source)
	ctx = context.WithValue(ctx, pluginStackKey{}, []string{source.record.Key()})
	if source.current(ctx) != nil {
		source.backgroundFailed.Store(true)
		return
	}
	source.busy.Add(1)
	defer source.finishCall()
	service, err := source.runtime(ctx)
	if err == nil {
		var output []byte
		output, err = service.InvokeInterval(ctx, work.key)
		again = string(output) == "true"
		if err == nil && !again && string(output) != "false" {
			err = runner.ErrExecution
		}
	}
	source.settleRuntime(service)
	if source.current(ctx) != nil {
		source.backgroundFailed.Store(true)
	}
	if err != nil {
		again = false
	}
}
