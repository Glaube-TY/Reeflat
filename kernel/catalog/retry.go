package catalog

import (
	"context"
	"math/rand/v2"
	"time"
)

const automaticSyncInterval = 3 * time.Second

func waitSyncInterval(ctx context.Context, until time.Time) bool {
	if delay := time.Until(until); delay > 0 {
		timer := time.NewTimer(delay)
		defer timer.Stop()
		select {
		case <-ctx.Done():
			return false
		case <-timer.C:
		}
	}
	return ctx.Err() == nil
}

func retryDelay(failures int) time.Duration {
	maximum := min(time.Duration(1<<min(max(failures, 1), 5))*time.Second, 30*time.Second)
	return maximum/2 + time.Duration(rand.Int64N(int64(maximum/2)+1))
}
