package broker

import (
	"context"
	"errors"
)

type currentScopeKey struct{}

// WithCurrent adds a native caller lease; JSON payloads cannot create or replace it.
func WithCurrent(ctx context.Context, current func(context.Context) error) context.Context {
	previous, _ := ctx.Value(currentScopeKey{}).(func(context.Context) error)
	if previous != nil {
		next := current
		current = func(ctx context.Context) error { return errors.Join(previous(ctx), next(ctx)) }
	}
	return context.WithValue(ctx, currentScopeKey{}, current)
}
func contextCurrent(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if current, _ := ctx.Value(currentScopeKey{}).(func(context.Context) error); current != nil {
		return current(ctx)
	}
	return nil
}
