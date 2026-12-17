package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"runtime"
	"strings"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncGroup struct {
	keys  map[string]bool
	files bool
	count int
	bytes int64
}

type syncGroupControl struct {
	limit atomic.Int64
	quick int
}

func (r *Root) groupControl(files bool) *syncGroupControl {
	if files {
		return &r.fileGroups
	}
	return &r.recordGroups
}

func (r *Root) groupLimit(files bool) int {
	n := int(r.groupControl(files).limit.Load())
	if n == 0 {
		n = 8
	}
	if files && runtime.GOOS == "windows" {
		return min(2, n)
	}
	return n
}

func (r *Root) includeUnit(group *syncGroup, unit *syncv1.Unit, domains map[string]int) bool {
	return r.includeBoundedUnit(group, unit, domains, 0, "")
}

func (r *Root) includeBoundedUnit(group *syncGroup, unit *syncv1.Unit, domains map[string]int, limit int, orderedKey string) bool {
	if unit == nil || unit.Transaction == nil || unit.WorkspaceClear != nil || unit.FileResolution != nil || mobileHomeFileID(*unit) != "" || !r.canProject(*unit) || !syncAllowed(domains, transactionOwner(*unit)) {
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
	if limit == 0 {
		limit = r.groupLimit(files > 0)
		if orderedKey == coldNoteTree && files == 1 && runtime.GOOS == "linux" && r.fileGroups.limit.Load() == 0 {
			limit = 24
		}
	}
	if files > 1 || group.count != 0 && group.files != (files > 0) || group.count >= limit || group.bytes+size > 4<<20 {
		return false
	}
	keys := entityDependencies(*unit)
	for _, change := range unit.Changes {
		if change.Wire() == "platform:managed-file" {
			keys[change.Wire()+"/"+change.ID] = true
			var location string
			for _, field := range []string{"path", "logicalPath"} {
				if json.Unmarshal(change.Fields[field].Value, &location) == nil && location != "" {
					keys["path/"+strings.ToLower(location)] = true
				}
			}
		}
	}
	for _, dep := range unit.Transaction.Dependencies {
		if orderedKey != "" && dep.Key == orderedKey {
			continue
		}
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
	raw     []byte
	pending syncPublication
	bodies  map[syncv1.Sequence][]byte
}

func (r *Root) measureSyncWrite(ctx context.Context, epoch string, n int, files bool) (context.Context, func()) {
	span := &syncWriteSpan{root: r, epoch: epoch, start: time.Now()}
	return context.WithValue(ctx, syncSpanKey{}, span), func() {
		elapsed := time.Since(span.start)
		syncv1.ObserveLock(ctx, elapsed)
		r.groupControl(files).observe(ctx, max(span.longest, elapsed), n)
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

func (control *syncGroupControl) observe(ctx context.Context, elapsed time.Duration, n int) {
	if elapsed > 100*time.Millisecond {
		control.quick = 0
		if n <= 1 {
			return
		}
		limit := int64(n - 1)
		if elapsed > 150*time.Millisecond {
			limit = int64(n / 2)
		}
		if current := control.limit.Load(); current == 0 || limit < current {
			control.limit.Store(limit)
			syncv1.Count(ctx, "group.shrink", 1)
		}
		return
	}
	limit := int(control.limit.Load())
	if limit == 0 || n < limit {
		return
	}
	if elapsed >= 60*time.Millisecond {
		control.quick = 0
		return
	}
	control.quick++
	if control.quick == 4 {
		control.quick = 0
		if limit >= 7 {
			control.limit.Store(0)
		} else {
			control.limit.Store(int64(limit + 1))
		}
		syncv1.Count(ctx, "group.recover", 1)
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

type SyncPage []syncInput

func DecodeSyncPage(ctx context.Context, raw []json.RawMessage, first syncv1.Sequence) (SyncPage, []syncv1.BlobRef, error) {
	var page SyncPage
	var refs []syncv1.BlobRef
	var size int64
	var bytes int
	defer syncv1.Measure(ctx, "decode")()
	for i, body := range raw {
		if i >= 64 || i > 0 && bytes+len(body) > 1<<20 {
			break
		}
		var entry syncv1.Entry
		if len(body) > syncv1.MaxPullBytes || json.Unmarshal(body, &entry) != nil || entry.Seq != first+syncv1.Sequence(i) || entry.Seq < 1 {
			return nil, nil, ErrIncompatible
		}
		next := syncEntryBlobs(entry)
		for _, ref := range next {
			if !ref.Valid() {
				return nil, nil, ErrIncompatible
			}
			size += int64(ref.Bytes)
		}
		if i > 0 && (size > 1<<20 || len(refs)+len(next) > syncv1.MaxChanges) {
			break
		}
		page = append(page, syncInput{entry, body})
		refs = append(refs, next...)
		bytes += len(body)
	}
	if len(page) == 0 {
		return nil, nil, ErrIncompatible
	}
	return page, refs, nil
}

func (r *Root) ReceiveSyncPage(ctx context.Context, epoch string, raw []json.RawMessage, first syncv1.Sequence, domains map[string]int, fetch func(context.Context, []syncv1.BlobRef) error) (int, error) {
	page, _, err := DecodeSyncPage(ctx, raw, first)
	if err != nil {
		return 0, err
	}
	return r.ApplySyncPage(ctx, epoch, page, domains, fetch)
}

func (r *Root) ApplySyncPage(ctx context.Context, epoch string, page SyncPage, domains map[string]int, fetch func(context.Context, []syncv1.BlobRef) error) (int, error) {
	var group syncGroup
	var inputs []syncInput
	for i, input := range page {
		if i >= 16 {
			break
		}
		entry := input.entry
		eligible := len(entry.Units) == 1 && r.includeUnit(&group, entry.Units[0].Original, domains)
		if !eligible && i != 0 {
			break
		}
		inputs = append(inputs, input)
		if !eligible {
			break
		}
	}
	if len(inputs) == 0 {
		return 0, ErrIncompatible
	}
	if group.count == 0 {
		group.files = hasSyncFileChanges(inputs[0].entry.Units)
	}
	startBytes := syncv1.Transferred(ctx)
	for i, input := range inputs {
		if fetch != nil {
			if refs := syncEntryBlobs(input.entry); len(refs) > 0 {
				if err := fetch(ctx, refs); err != nil {
					return 0, err
				}
			}
		}
		if syncv1.Transferred(ctx)-startBytes >= 1<<20 {
			inputs = inputs[:i+1]
			break
		}
	}
	if err := r.stageObjects(ctx, len(inputs), group.files, func(stage context.Context, index int) error {
		return r.stageSyncCommitted(stage, epoch, inputs[index].entry.Units)
	}); err != nil {
		return 0, err
	}
	return len(inputs), r.applyReceived(ctx, epoch, inputs, domains, false, group.files)
}
