package syncv1

import (
	"context"
	"crypto/rand"
	"io"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

type Metrics struct {
	LastPublication atomic.Int64
	mu              sync.Mutex
	stages          map[string]*samples
	events          map[string]int64
}

type samples struct {
	Count   int64
	TotalNs int64
	MaxNs   int64
	recent  [256]int64
}

type traceKey struct{}
type measurement struct {
	metrics     *Metrics
	correlation [8]byte
	accounted   time.Duration
	transferred int64
}

func (m *Metrics) Work(ctx context.Context) context.Context {
	if m == nil {
		return ctx
	}
	work := &measurement{metrics: m}
	rand.Read(work.correlation[:])
	return context.WithValue(ctx, traceKey{}, work)
}

func trace(ctx context.Context) *measurement {
	work, _ := ctx.Value(traceKey{}).(*measurement)
	return work
}

func (m *Metrics) Record(stage string, elapsed time.Duration) {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.stages == nil {
		m.stages = make(map[string]*samples)
	}
	sample := m.stages[stage]
	if sample == nil {
		sample = &samples{}
		m.stages[stage] = sample
	}
	n := elapsed.Nanoseconds()
	sample.recent[sample.Count%int64(len(sample.recent))] = n
	sample.Count++
	sample.TotalNs += n
	sample.MaxNs = max(sample.MaxNs, n)
}

func (m *Metrics) Add(event string, count int64) {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.events == nil {
		m.events = make(map[string]int64)
	}
	m.events[event] += count
}

func (m *Metrics) Snapshot() map[string]any {
	m.mu.Lock()
	defer m.mu.Unlock()
	events := make(map[string]int64, len(m.events))
	for key, count := range m.events {
		events[key] = count
	}
	stages := make(map[string]any, len(m.stages))
	for key, sample := range m.stages {
		recent := slices.Clone(sample.recent[:min(sample.Count, int64(len(sample.recent)))])
		slices.Sort(recent)
		stages[key] = map[string]int64{"count": sample.Count, "totalNs": sample.TotalNs, "maxNs": sample.MaxNs, "p50Ns": recent[(len(recent)-1)/2], "p95Ns": recent[(len(recent)*95-1)/100]}
	}
	return map[string]any{"events": events, "stages": stages}
}

func Count(ctx context.Context, event string, n int) {
	if work := trace(ctx); work != nil {
		work.metrics.Add(event, int64(n))
	}
}

func ObserveLock(ctx context.Context, elapsed time.Duration) {
	if work := trace(ctx); work != nil {
		work.metrics.Record("lock.elapsed", elapsed)
	}
}

func Published(ctx context.Context) {
	if work := trace(ctx); work != nil {
		work.metrics.LastPublication.Store(time.Now().UnixMilli())
	}
}

func RecordElapsed(ctx context.Context, stage string, start time.Time) {
	if work := trace(ctx); work != nil {
		elapsed := time.Since(start)
		work.accounted += elapsed
		work.metrics.Record(stage, elapsed)
	}
}

func Measure(ctx context.Context, stage string) func() {
	work := trace(ctx)
	if work == nil {
		return func() {}
	}
	start, prior := time.Now(), work.accounted
	return func() {
		exclusive := max(0, time.Since(start)-(work.accounted-prior))
		work.accounted += exclusive
		work.metrics.Record(stage, exclusive)
	}
}

func Timed(ctx context.Context, stage string, operation func() error) error {
	defer Measure(ctx, stage)()
	return operation()
}

func TransferWorker(ctx context.Context) context.Context {
	if parent := trace(ctx); parent != nil {
		return parent.metrics.Work(ctx)
	}
	return ctx
}

func JoinTransfers(ctx context.Context, workers []context.Context) {
	if parent := trace(ctx); parent != nil {
		for _, worker := range workers {
			parent.transferred += Transferred(worker)
		}
	}
}

func Transferred(ctx context.Context) int64 {
	if work := trace(ctx); work != nil {
		return work.transferred
	}
	return 0
}

type responseMeter struct {
	io.ReadCloser
	work     *measurement
	label    string
	elapsed  time.Duration
	received int64
}

func (meter *responseMeter) Read(buffer []byte) (int, error) {
	start := time.Now()
	n, err := meter.ReadCloser.Read(buffer)
	meter.elapsed += time.Since(start)
	meter.received += int64(n)
	return n, err
}

func (meter *responseMeter) Close() error {
	err := meter.ReadCloser.Close()
	meter.work.accounted += meter.elapsed
	meter.work.transferred += meter.received
	meter.work.metrics.Record(meter.label, meter.elapsed)
	meter.work.metrics.Add(meter.label+".received", meter.received)
	return err
}

func Request(client *http.Client, request *http.Request) (*http.Response, error) {
	work := trace(request.Context())
	endpoint, ok := Endpoint(request)
	if work == nil || !ok || endpoint == "events" {
		return client.Do(request)
	}
	if strings.HasPrefix(endpoint, "blobs/") && endpoint != "blobs/missing" {
		endpoint = "blob." + request.Method
	}
	label := "http." + endpoint
	start := time.Now()
	response, err := client.Do(request)
	elapsed := time.Since(start)
	if err != nil {
		work.metrics.Add(label+".failed", 1)
		work.metrics.Record(label, elapsed)
		work.accounted += elapsed
		return response, err
	}
	sent := max(0, request.ContentLength)
	work.transferred += sent
	work.metrics.Add(label+".sent", sent)
	work.metrics.Add(label+"."+strconv.Itoa(response.StatusCode), 1)
	response.Body = &responseMeter{ReadCloser: response.Body, work: work, label: label, elapsed: elapsed}
	return response, nil
}
