package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncGroup struct {
	keys  map[string]bool
	files bool
	count int
	bytes int64
}

func (r *Root) groupLimit(files bool) int {
	n := int(r.syncGroupLimit.Load())
	if n == 0 {
		n = 8
	}
	if files {
		return min(2, n)
	}
	return n
}

func (r *Root) includeUnit(group *syncGroup, unit *syncv1.Unit, domains map[string]int) bool {
	if unit == nil || unit.Transaction == nil || unit.WorkspaceClear != nil || unit.FileResolution != nil || mobileHomeFileID(*unit) != "" || !r.projectionAvailable(transactionOwner(*unit)) || !syncAllowed(domains, transactionOwner(*unit)) {
		return false
	}
	files := 0
	var size int64
	for _, change := range unit.Changes {
		if !syncAllowed(domains, change.Domain) {
			return false
		}
		if change.Wire() == "platform:managed-file" {
			files++
		}
		for _, ref := range change.Blobs {
			if !ref.Valid() {
				return false
			}
			size += int64(ref.Bytes)
		}
	}
	if files > 1 || group.count != 0 && group.files != (files > 0) || group.count >= r.groupLimit(files > 0) || group.bytes+size > 4<<20 {
		return false
	}
	keys := entityDependencies(*unit)
	for _, change := range unit.Changes {
		if change.Wire() == "platform:managed-file" {
			keys[change.Wire()+"/"+change.ID] = true
			var location string
			if json.Unmarshal(change.Fields["logicalPath"].Value, &location) == nil && location != "" {
				keys["path/"+strings.ToLower(location)] = true
			}
		}
	}
	for _, dep := range unit.Transaction.Dependencies {
		if dep.Write && strings.Contains(dep.Key, "tree") {
			return false
		}
		keys[dep.Key] = keys[dep.Key] || dep.Write
	}
	for key, write := range keys {
		if other, ok := group.keys[key]; ok && (other || write) {
			return false
		}
	}
	if group.keys == nil {
		group.keys = map[string]bool{}
	}
	for key, write := range keys {
		group.keys[key] = write
	}
	group.files = files > 0
	group.count++
	group.bytes += size
	return true
}

type syncSpanKey struct{}

type syncWriteSpan struct {
	root    *Root
	epoch   string
	start   time.Time
	longest time.Duration
	queued  bool
}

func (r *Root) measureSyncWrite(ctx context.Context, epoch string, n int) (context.Context, func()) {
	span := &syncWriteSpan{root: r, epoch: epoch, start: time.Now()}
	return context.WithValue(ctx, syncSpanKey{}, span), func() {
		elapsed := time.Since(span.start)
		syncv1.ObserveLock(ctx, elapsed)
		r.observeGroup(ctx, max(span.longest, elapsed), n)
	}
}

func pinnedSync(ctx context.Context, stage string, flush func() error) error {
	span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan)
	if span == nil || !span.queued {
		return syncv1.Timed(ctx, stage, flush)
	}
	r := span.root
	r.publicationIO = make(chan struct{})
	elapsed := time.Since(span.start)
	syncv1.ObserveLock(ctx, elapsed)
	span.longest = max(span.longest, elapsed)
	r.mu.Unlock()
	r.sharedWrites.Unlock()
	err := func() error {
		defer func() {
			wait := syncv1.Measure(ctx, "shared.wait")
			r.sharedWrites.Lock()
			wait()
			wait = syncv1.Measure(ctx, "root.wait")
			r.mu.Lock()
			wait()
			span.start = time.Now()
			close(r.publicationIO)
			r.publicationIO = nil
		}()
		return syncv1.Timed(ctx, stage, func() error {
			if err := r.fileWriteCheckpoint(ctx, "sync-flush-unlocked"); err != nil {
				return err
			}
			return flush()
		})
	}()
	if err != nil {
		return err
	}
	if err = ctx.Err(); err != nil {
		return err
	}
	return r.guardSyncEpoch(ctx, span.epoch)
}

func (r *Root) observeGroup(ctx context.Context, elapsed time.Duration, n int) {
	if n > 1 && elapsed > 100*time.Millisecond {
		limit := int64(n / 2)
		if current := r.syncGroupLimit.Load(); current == 0 || limit < current {
			r.syncGroupLimit.Store(limit)
			syncv1.Count(ctx, "group.shrink", 1)
		}
	}
}

func syncItem(ctx context.Context, tx *sql.Tx, write func() error) error {
	if _, err := tx.ExecContext(ctx, "SAVEPOINT sync_item"); err != nil {
		return err
	}
	if err := write(); err != nil {
		return err
	}
	_, err := tx.ExecContext(ctx, "RELEASE sync_item")
	return err
}

type syncInput struct {
	entry syncv1.Entry
	raw   []byte
}

func (r *Root) ReceiveSyncPage(ctx context.Context, epoch string, raw []json.RawMessage, first syncv1.Sequence, domains map[string]int, fetch func(context.Context, []syncv1.BlobRef) error) (int, error) {
	var group syncGroup
	var inputs []syncInput
	var bytes int
	for i, body := range raw {
		if i >= 16 || bytes+len(body) > syncv1.MaxPullBytes {
			break
		}
		var entry syncv1.Entry
		if syncv1.Timed(ctx, "decode", func() error { return json.Unmarshal(body, &entry) }) != nil || entry.Seq != first+syncv1.Sequence(i) || entry.Seq < 1 {
			return 0, ErrIncompatible
		}
		eligible := len(entry.Units) == 1 && r.includeUnit(&group, entry.Units[0].Original, domains)
		if !eligible && i != 0 {
			break
		}
		inputs = append(inputs, syncInput{entry, body})
		bytes += len(body)
		if !eligible {
			break
		}
	}
	if len(inputs) == 0 {
		return 0, ErrIncompatible
	}
	stage, flush := r.objectStage(ctx)
	for i, input := range inputs {
		if err := r.stageReceived(stage, epoch, input.entry, func(refs []syncv1.BlobRef) error { return fetch(stage, refs) }); err != nil {
			return 0, err
		}
		if syncv1.Transferred(ctx) >= 1<<20 {
			inputs = inputs[:i+1]
			break
		}
	}
	if err := flush(); err != nil {
		return 0, err
	}
	return len(inputs), r.applyReceived(ctx, epoch, inputs, domains, false)
}
