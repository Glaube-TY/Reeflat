package contract

import "context"

type readOnlyCall struct{}

// WithReadOnly only narrows an already bound caller, including nested plugin API calls.
func WithReadOnly(parent context.Context) context.Context {
	return context.WithValue(parent, readOnlyCall{}, true)
}
func IsReadOnly(ctx context.Context) bool { value, _ := ctx.Value(readOnlyCall{}).(bool); return value }
