package broker

import "context"

type transportKey struct{}

// Transport is selected by a trusted adapter, never by a plugin operation's input.
func WithTransport(ctx context.Context, transport string) context.Context {
	return context.WithValue(ctx, transportKey{}, transport)
}
func Transport(ctx context.Context) string {
	value, _ := ctx.Value(transportKey{}).(string)
	return value
}
