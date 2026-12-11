package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"sort"
	"strings"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/runner"
)

type sourceChecksKey struct{}
type sourceChecks struct {
	mu     sync.Mutex
	checks map[string]func(context.Context) error
}

func withSourceChecks(ctx context.Context) context.Context {
	if _, ok := ctx.Value(sourceChecksKey{}).(*sourceChecks); ok {
		return ctx
	}
	return context.WithValue(ctx, sourceChecksKey{}, &sourceChecks{checks: map[string]func(context.Context) error{}})
}
func rememberSourceCheck(ctx context.Context, key string, current func(context.Context) error) error {
	checks, _ := ctx.Value(sourceChecksKey{}).(*sourceChecks)
	if checks == nil {
		return nil
	}
	checks.mu.Lock()
	defer checks.mu.Unlock()
	if checks.checks[key] == nil {
		if len(checks.checks) >= 4096 {
			return runner.ErrLimit
		}
		checks.checks[key] = current
	}
	return nil
}
func sourceChecksCurrent(ctx context.Context) error {
	checks, _ := ctx.Value(sourceChecksKey{}).(*sourceChecks)
	if checks == nil {
		return nil
	}
	checks.mu.Lock()
	snapshot := make([]func(context.Context) error, 0, len(checks.checks))
	for _, check := range checks.checks {
		snapshot = append(snapshot, check)
	}
	checks.mu.Unlock()
	for _, check := range snapshot {
		if err := check(ctx); err != nil {
			return err
		}
	}
	return nil
}
func sourceChecksReceipt(ctx context.Context) func(context.Context) error {
	checks, _ := ctx.Value(sourceChecksKey{}).(*sourceChecks)
	return func(current context.Context) error {
		if checks == nil {
			return nil
		}
		return sourceChecksCurrent(context.WithValue(current, sourceChecksKey{}, checks))
	}
}

func sourceChecksFingerprint(ctx context.Context) string {
	checks, _ := ctx.Value(sourceChecksKey{}).(*sourceChecks)
	if checks == nil {
		return ""
	}
	checks.mu.Lock()
	keys := make([]string, 0, len(checks.checks))
	for key := range checks.checks {
		keys = append(keys, key)
	}
	checks.mu.Unlock()
	if len(keys) == 0 {
		return ""
	}
	sort.Strings(keys)
	hash := sha256.Sum256([]byte(strings.Join(keys, "\x00")))
	return hex.EncodeToString(hash[:])
}
