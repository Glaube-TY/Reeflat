package platform

import "context"

type backendKey struct{}
type frontendKey struct{}

// These values are supplied by the native or HTTP host, never plugin input.
func WithBackend(ctx context.Context, backend string) context.Context {
	return context.WithValue(ctx, backendKey{}, backend)
}
func Backend(ctx context.Context) string {
	value, _ := ctx.Value(backendKey{}).(string)
	return value
}
func WithFrontend(ctx context.Context, frontend string) context.Context {
	return context.WithValue(ctx, frontendKey{}, frontend)
}
func Frontend(ctx context.Context) string {
	value, _ := ctx.Value(frontendKey{}).(string)
	return value
}
