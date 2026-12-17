package broker

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"sort"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

// CallEffect retains a native delegate's actual effect through late authorization checks.
type CallEffect struct {
	Value    any
	MayWrite bool
	Current  func(context.Context) error
}

const MaxRegistrationOperations = contract.MaxPluginOperations

type Definition struct {
	Descriptor
	Call func(context.Context, json.RawMessage) (any, error)
}
type Directory struct {
	UpdateGate *storage.UpdateGate
	mu         sync.RWMutex
	ops        map[string]*registeredOperation
}
type Registration struct {
	directory *Directory
	active    atomic.Bool
	ids       []string
	current   func(context.Context) error
}
type registeredOperation struct {
	definition   Definition
	registration *Registration
}

func NewDirectory() *Directory {
	d := &Directory{ops: make(map[string]*registeredOperation)}
	d.registerFiles()
	d.registerScopedFiles()
	d.registerConfiguration()
	d.registerData()
	return d
}
func (d *Directory) Register(definitions []Definition, current func(context.Context) error) (*Registration, error) {
	if len(definitions) == 0 || len(definitions) > MaxRegistrationOperations {
		return nil, errors.New("invalid_argument")
	}
	registration := &Registration{directory: d, current: current}
	seen := map[string]bool{}
	d.mu.Lock()
	defer d.mu.Unlock()
	for _, definition := range definitions {
		id := definition.OperationID
		if !contract.OperationID(id) || definition.Call == nil || definition.DomainOperationKey != "read" && definition.DomainOperationKey != "write" || seen[id] || d.ops[id] != nil {
			return nil, storage.ErrConflict
		}
		seen[id] = true
	}
	registration.active.Store(true)
	for _, definition := range definitions {
		definition.Transports = append([]string(nil), definition.Transports...)
		definition.InputSchema = bytes.Clone(definition.InputSchema)
		definition.OutputSchema = bytes.Clone(definition.OutputSchema)
		registration.ids = append(registration.ids, definition.OperationID)
		d.ops[definition.OperationID] = &registeredOperation{definition, registration}
	}
	return registration, nil
}
func (r *Registration) Close() {
	if !r.active.Swap(false) {
		return
	}
	r.directory.mu.Lock()
	defer r.directory.mu.Unlock()
	for _, id := range r.ids {
		if op := r.directory.ops[id]; op != nil && op.registration == r {
			delete(r.directory.ops, id)
		}
	}
}
func (r *Registration) check(ctx context.Context) error {
	if !r.active.Load() {
		return storage.ErrForbidden
	}
	if r.current != nil {
		return r.current(ctx)
	}
	return nil
}
func (d *Directory) Bind(session *storage.Session, permit func(Descriptor) bool) *Broker {
	return &Broker{directory: d, session: session, permit: permit}
}
func (b *Broker) current(ctx context.Context) error {
	if b.session != nil {
		if err := b.session.Current(); err != nil {
			return err
		}
	}
	return contextCurrent(ctx)
}

type viewQueryKey struct{}

type searchQueryKey struct{}

func WithSearchQuery(ctx context.Context, binding contract.PluginEntityBinding) context.Context {
	return context.WithValue(contract.WithReadOnly(ctx), searchQueryKey{}, binding)
}

func searchQueryAllowed(binding contract.PluginEntityBinding, descriptor Descriptor) bool {
	if descriptor.Provider != "" || descriptor.DomainOperationKey != "read" {
		return false
	}
	switch descriptor.OperationID {
	case "data.get", "data.list":
		return binding.Kind == "records"
	case "files.list", "files.lookup", "files.read", "files.read.chunk", "files.index.filtered", "files.index.summaries", "files.search":
		return binding.Kind == "files"
	}
	return false
}

func WithViewQuery(ctx context.Context) context.Context {
	return context.WithValue(contract.WithReadOnly(ctx), viewQueryKey{}, true)
}

func viewQueryAllowed(id string) bool {
	switch id {
	case "ui.view.context", "ui.view.state.read", "identity.allocate", "system.status", "system.environment",
		"data.get", "data.list", "data.attachment.read", "config.read", "files.list", "files.lookup", "files.recent", "files.read", "files.read.chunk",
		"files.search", "files.index.filtered", "files.index.branch", "files.index.references", "files.index.summaries",
		"files.conflicts.list", "files.conflicts.versions", "files.conflicts.read", "files.conflicts.outcome",
		"entities.list", "entities.resolve", "entities.describe", "api.discover", "api.invoke", "api.calendar.sources", "api.calendar.items":
		return true
	}
	return false
}

func (b *Broker) allowed(ctx context.Context, descriptor Descriptor) bool {
	if b.permit == nil || !b.permit(descriptor) || contract.IsReadOnly(ctx) && descriptor.DomainOperationKey == "write" {
		return false
	}
	if descriptor.Provider == "" && ctx.Value(viewQueryKey{}) != nil && !viewQueryAllowed(descriptor.OperationID) {
		return false
	}
	if binding, ok := ctx.Value(searchQueryKey{}).(contract.PluginEntityBinding); ok && !searchQueryAllowed(binding, descriptor) {
		return false
	}
	if transport := Transport(ctx); transport != "" && descriptor.Provider != "" && (descriptor.APIContractKey == "" || !slices.Contains(descriptor.Transports, transport)) {
		return false
	}
	if descriptor.Provider == "" && strings.HasPrefix(descriptor.OperationID, "jobs.") {
		return b.session != nil && b.session.JobsAllowed()
	}
	if descriptor.Provider == "" && strings.HasPrefix(descriptor.OperationID, "data.") {
		return b.session != nil && (descriptor.DomainOperationKey == "read" && b.session.DataReadAllowed() || descriptor.DomainOperationKey == "write" && b.session.DataWriteAllowed())
	}
	if descriptor.Provider == "" && strings.HasPrefix(descriptor.OperationID, "config.") {
		return b.session != nil && b.session.ConfigurationAllowed()
	}
	if descriptor.Provider == "" && strings.HasPrefix(descriptor.OperationID, "files.") {
		if b.session == nil {
			return false
		}
		if descriptor.OperationID == "files.search" || strings.HasPrefix(descriptor.OperationID, "files.index.") {
			return b.session.FileSearchAllowed()
		}
		read, write := b.session.Capabilities()
		if strings.HasPrefix(descriptor.OperationID, "files.conflicts.") {
			if descriptor.DomainOperationKey == "read" {
				return read || b.session.DataReadAllowed()
			}
			return read && write || b.session.DataReadAllowed() && b.session.DataWriteAllowed()
		}
		if descriptor.OperationID == "files.upload.read" || descriptor.OperationID == "files.edit.prepare" || descriptor.OperationID == "files.candidate.capture" {
			return read && write
		}
		return descriptor.DomainOperationKey == "read" && read || descriptor.DomainOperationKey == "write" && write
	}
	return true
}
func (b *Broker) Discover(ctx context.Context) []Descriptor {
	result := make([]Descriptor, 0)
	if b.current(ctx) != nil {
		return result
	}
	b.directory.mu.RLock()
	ops := make([]*registeredOperation, 0, len(b.directory.ops))
	for _, op := range b.directory.ops {
		ops = append(ops, op)
	}
	b.directory.mu.RUnlock()
	checked := map[*Registration]bool{}
	valid := map[*Registration]bool{}
	for _, op := range ops {
		if op.definition.Available != nil && !op.definition.Available(ctx) || !b.allowed(ctx, op.definition.Descriptor) {
			continue
		}
		registration := op.registration
		if !checked[registration] {
			valid[registration] = registration.check(ctx) == nil
			checked[registration] = true
		}
		if !valid[registration] {
			continue
		}
		descriptor := op.definition.Descriptor
		descriptor.Transports = append([]string(nil), descriptor.Transports...)
		descriptor.InputSchema = bytes.Clone(descriptor.InputSchema)
		descriptor.OutputSchema = bytes.Clone(descriptor.OutputSchema)
		result = append(result, descriptor)
	}
	if b.current(ctx) != nil {
		return []Descriptor{}
	}
	sort.Slice(result, func(i, j int) bool { return result[i].OperationID < result[j].OperationID })
	return result
}
func (b *Broker) Invoke(ctx context.Context, id string, input json.RawMessage) (any, error) {
	if gate := b.directory.UpdateGate; gate != nil {
		call, done := gate.Enter(ctx, id == "platform.search.query" || id == "platform.events.next")
		if done == nil {
			return nil, storage.ErrConflict
		}
		defer done()
		ctx = call
	}
	ctx = systemDeliveryContext(ctx)
	if !contract.OperationID(id) {
		return nil, errors.New("invalid_argument")
	}
	if err := b.current(ctx); err != nil {
		return nil, err
	}
	b.directory.mu.RLock()
	operation := b.directory.ops[id]
	b.directory.mu.RUnlock()
	if operation == nil {
		return nil, errors.New("capability_unavailable")
	}
	if operation.definition.Available != nil && !operation.definition.Available(ctx) {
		return nil, errors.New("capability_unavailable")
	}
	if !b.allowed(ctx, operation.definition.Descriptor) {
		return nil, storage.ErrForbidden
	}
	if binding, ok := ctx.Value(searchQueryKey{}).(contract.PluginEntityBinding); ok && binding.Kind == "records" {
		var request struct {
			TypeKey string `json:"typeKey"`
		}
		if json.Unmarshal(input, &request) != nil || request.TypeKey != binding.TypeKey {
			return nil, storage.ErrForbidden
		}
	}
	if err := operation.registration.check(ctx); err != nil {
		return nil, err
	}
	ctx = context.WithValue(ctx, fileSessionKey{}, b.session)
	result, err := operation.definition.Call(ctx, input)
	if err != nil {
		if forwarded, ok := result.(CallEffect); ok {
			result = forwarded.Value
		}
		return result, err
	}
	mayWrite := operation.definition.DomainOperationKey == "write"
	var delegatedErr error
	if forwarded, ok := result.(CallEffect); ok {
		mayWrite = mayWrite || forwarded.MayWrite
		result = forwarded.Value
		if forwarded.Current != nil {
			delegatedErr = forwarded.Current(ctx)
		}
	}
	if currentErr := errors.Join(b.current(ctx), operation.registration.check(ctx), delegatedErr); currentErr != nil || !b.allowed(ctx, operation.definition.Descriptor) || operation.definition.Available != nil && !operation.definition.Available(ctx) {
		if mayWrite {
			return nil, storage.ErrUnknown
		}
		return nil, storage.ErrForbidden
	}
	return result, nil
}

type fileSessionKey struct{}

func fileSession(ctx context.Context) *storage.Session {
	value, _ := ctx.Value(fileSessionKey{}).(*storage.Session)
	return value
}
