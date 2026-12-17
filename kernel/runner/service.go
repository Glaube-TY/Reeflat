package runner

import (
	"bytes"
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

//go:embed assets/service.js
var serviceBootstrap string

const maxServiceEnvelope = MaxResult*18 + 4096

var hostCallSlots = make(chan struct{}, 8)
var ErrInput = errors.New("invalid_argument")
var ErrUnavailable = errors.New("capability_unavailable")
var ErrOutcomeUnknown = errors.New("plugin_outcome_unknown")

type OperationError struct{ Code string }

func (e *OperationError) Error() string { return e.Code }

type HostReply struct {
	Value                json.RawMessage
	Code                 string
	FileChanged          bool
	ConfigurationChanged bool
}

// HostCall is trusted SDK dispatch; the guest supplies neither principal nor Root.
type HostCall func(context.Context, string, json.RawMessage) HostReply

type Service struct {
	vm                                    *virtualMachine
	declaration                           *contract.PluginDeclaration
	controller, seal, start, poll, settle uint64
	host                                  HostCall
	turn, queue                           chan struct{}
	life                                  context.Context
	cancel                                context.CancelFunc
	closing                               sync.Once
	closed, faulted                       atomic.Bool
	sequence                              uint64
	turnLimit                             time.Duration
}
type turnBudget struct{ remaining time.Duration }

func (b *turnBudget) run(parent context.Context, fn func(context.Context) error) error {
	if b.remaining <= 0 {
		return ErrLimit
	}
	ctx, cancel := context.WithTimeout(parent, b.remaining)
	defer cancel()
	started := time.Now()
	err := fn(ctx)
	b.remaining -= time.Since(started)
	if err != nil {
		return err
	}
	if ctx.Err() != nil || b.remaining < 0 {
		return ErrLimit
	}
	return nil
}

func (e *Engine) NewService(parent context.Context, declaration *contract.PluginDeclaration, source string, host HostCall) (*Service, error) {
	return e.newService(parent, declaration, source, host, MaxTurn)
}

// NewBulkService is selected only by trusted host composition for packaged services with bounded bulk work.
func (e *Engine) NewBulkService(parent context.Context, declaration *contract.PluginDeclaration, source string, host HostCall) (*Service, error) {
	return e.newService(parent, declaration, source, host, 2*time.Second)
}

func (e *Engine) newService(parent context.Context, declaration *contract.PluginDeclaration, source string, host HostCall, turnLimit time.Duration) (service *Service, resultErr error) {
	if declaration == nil || !validSource(source) {
		return nil, ErrLimit
	}
	admitted, err := contract.DecodePluginDeclaration(declaration.Bytes())
	if err != nil {
		return nil, err
	}
	// Instance creation on NAS hardware has its own bound; normal calls keep MaxWall and MaxTurn.
	ctx, cancel := context.WithTimeout(parent, MaxStartup)
	defer cancel()
	vm, err := e.newVM(ctx)
	if err != nil {
		return nil, err
	}
	life, stop := context.WithCancel(context.Background())
	created := &Service{vm: vm, declaration: admitted, host: host, turn: make(chan struct{}, 1), queue: make(chan struct{}, 8), life: life, cancel: stop, turnLimit: turnLimit}
	defer func() {
		if resultErr != nil {
			created.Close()
		}
	}()
	operations, views, intervals, entities := []string{}, []string{}, []string{}, []string{}
	for _, op := range admitted.Operations {
		operations = append(operations, op.Key)
	}
	for _, view := range admitted.Views {
		views = append(views, view.Key)
	}
	for _, interval := range admitted.Intervals {
		intervals = append(intervals, interval.Key)
	}
	for _, source := range admitted.EntitySources {
		entities = append(entities, source.Key)
	}
	encoded, _ := json.Marshal(map[string]any{"operations": operations, "views": views, "intervals": intervals, "entitySources": entities, "configuration": len(admitted.Configuration) > 0})
	// Package initialization and interaction turns have separate budgets.
	budget := turnBudget{MaxWall}
	err = budget.run(ctx, func(ctx context.Context) error {
		var err error
		created.controller, err = vm.evaluateValue(ctx, "("+serviceBootstrap+")("+string(encoded)+")")
		if err != nil {
			return err
		}
		for _, entry := range []struct {
			name   string
			target *uint64
		}{{"seal", &created.seal}, {"start", &created.start}, {"poll", &created.poll}, {"settle", &created.settle}} {
			*entry.target, err = vm.property(ctx, created.controller, entry.name)
			if err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	err = budget.run(ctx, func(ctx context.Context) error { _, err := vm.evaluate(ctx, source+"\n;true", MaxResult); return err })
	if err != nil {
		return nil, err
	}
	err = budget.run(ctx, func(ctx context.Context) error {
		value, err := vm.method(ctx, created.controller, created.seal)
		if err == nil {
			vm.call(ctx, "QJS_FreeValue", vm.context, value)
		}
		return err
	})
	if err != nil {
		return nil, err
	}
	return created, nil
}
func (s *Service) close(faulted bool) error {
	s.closing.Do(func() {
		s.faulted.Store(faulted)
		s.closed.Store(true)
		s.cancel()
	})
	return s.vm.close()
}

func (s *Service) Close() error  { return s.close(false) }
func (s *Service) Faulted() bool { return s.faulted.Load() }
func (s *Service) Closed() bool  { return s.closed.Load() }

func (s *Service) Invoke(parent context.Context, key string, input json.RawMessage) (json.RawMessage, error) {
	return s.invoke(parent, key, input, "operation")
}
func (s *Service) InvokeInterval(parent context.Context, key string) (json.RawMessage, error) {
	return s.invoke(parent, key, json.RawMessage("null"), "interval")
}
func (s *Service) invoke(parent context.Context, key string, input json.RawMessage, mode string) (output json.RawMessage, resultErr error) {
	if s.closed.Load() {
		return nil, ErrUnavailable
	}
	value, err := DecodeServiceValue(input)
	if err != nil {
		return nil, ErrInput
	}
	var operation contract.PluginOperation
	if mode == "interval" {
		found := false
		for _, item := range s.declaration.Intervals {
			found = found || item.Key == key
		}
		if !found {
			return nil, ErrUnavailable
		}
	} else if mode == "watch" || mode == "notice" {
		parent = contract.WithReadOnly(context.WithValue(parent, callbackModeKey{}, mode))
	} else if mode != "configuration" {
		var ok bool
		operation, ok = s.declaration.Operation(key)
		if !ok {
			return nil, ErrUnavailable
		}
		if !operation.InputSchema.Accepts(value) {
			return nil, ErrInput
		}
	}
	select {
	case s.queue <- struct{}{}:
		defer func() { <-s.queue }()
	default:
		return nil, ErrLimit
	}
	if mode == "operation" && operation.DomainOperationKey == "read" {
		parent = contract.WithReadOnly(parent)
	}
	const maxWait = 5 * time.Second
	timer := time.NewTimer(maxWait)
	defer timer.Stop()
	select {
	case s.turn <- struct{}{}:
		defer func() { <-s.turn }()
	case <-parent.Done():
		return nil, ErrUnavailable
	case <-s.life.Done():
		return nil, ErrUnavailable
	case <-timer.C:
		return nil, ErrLimit
	}
	if s.closed.Load() || parent.Err() != nil {
		return nil, ErrUnavailable
	}
	// Drain a cancelled read within the normal budget; its caller does not own the shared VM.
	execution := parent
	if contract.IsReadOnly(parent) {
		execution = context.WithoutCancel(parent)
	}
	// Start the execution deadline only after this call owns the VM.
	wall := newInvocationBudget(execution, maxWait, maxInteractionWait)
	defer wall.close()
	ctx := context.WithValue(wall.ctx, interactionBudgetKey{}, wall)
	stopLife := context.AfterFunc(s.life, wall.cancel)
	defer stopLife()
	mayWrite, outcomeUnknown := false, false
	defer func() {
		if resultErr != nil {
			var rejection *OperationError
			// A completed, drained business rejection is not VM damage; accepted writes still remain Unknown.
			if !errors.As(resultErr, &rejection) {
				s.close(true)
			}
			if mayWrite {
				resultErr = ErrOutcomeUnknown
			}
		}
	}()
	s.sequence = 0
	budget := turnBudget{s.turnLimit}
	err = budget.run(ctx, func(ctx context.Context) error {
		value, err := s.vm.method(ctx, s.controller, s.start, key, string(input), mode)
		if err == nil {
			s.vm.call(ctx, "QJS_FreeValue", s.vm.context, value)
		}
		return err
	})
	if err != nil {
		return nil, err
	}
	for {
		var snapshot struct {
			Requests []struct {
				ID     uint64 `json:"id"`
				Method string `json:"method"`
				Input  string `json:"input"`
			} `json:"requests"`
			Completed *struct {
				Result *string `json:"result"`
				Code   string  `json:"code"`
			} `json:"completed"`
			Pending int `json:"pending"`
		}
		err = budget.run(ctx, func(ctx context.Context) error {
			// QJS_Eval drains engine jobs; its immediate result is a primitive, never the pending guest Promise.
			if _, err := s.vm.evaluate(ctx, "true", MaxResult); err != nil {
				return err
			}
			value, err := s.vm.method(ctx, s.controller, s.poll)
			if err != nil {
				return err
			}
			defer s.vm.call(ctx, "QJS_FreeValue", s.vm.context, value)
			source, err := s.vm.readValue(ctx, value, maxServiceEnvelope)
			if err != nil {
				return err
			}
			return contract.Decode(source, &snapshot)
		})
		if err != nil {
			return nil, err
		}
		if snapshot.Completed != nil {
			if snapshot.Pending != 0 || len(snapshot.Requests) != 0 {
				return nil, ErrExecution
			}
			if code := snapshot.Completed.Code; code != "" {
				if !knownServiceCode(code) {
					return nil, ErrExecution
				}
				if parent.Err() != nil && contract.IsReadOnly(parent) && !mayWrite {
					return nil, &OperationError{"cancelled"}
				}
				return nil, &OperationError{code}
			}
			if snapshot.Completed.Result == nil {
				return nil, ErrExecution
			}
			result := []byte(*snapshot.Completed.Result)
			parsed, err := DecodeServiceValue(result)
			if err != nil || mode == "operation" && !operation.OutputSchema.Accepts(parsed) {
				return nil, ErrExecution
			}
			if s.closed.Load() || ctx.Err() != nil {
				return nil, ErrUnavailable
			}
			if parent.Err() != nil && contract.IsReadOnly(parent) {
				return nil, &OperationError{"cancelled"}
			}
			if outcomeUnknown {
				return nil, &OperationError{"plugin_outcome_unknown"}
			}
			return result, nil
		}
		if len(snapshot.Requests) == 0 || len(snapshot.Requests) > 8 || snapshot.Pending != len(snapshot.Requests) {
			return nil, ErrExecution
		}
		// Validate the entire batch before dispatching any capability.
		for _, request := range snapshot.Requests {
			if request.ID != s.sequence+1 || request.ID > 4096 || !contract.PluginKey(request.Method) {
				return nil, ErrExecution
			}
			if _, err := DecodeServiceValue([]byte(request.Input)); err != nil {
				return nil, ErrExecution
			}
			s.sequence = request.ID
		}
		for _, request := range snapshot.Requests {
			reply := HostReply{Code: "plugin_outcome_unknown"}
			if !outcomeUnknown && parent.Err() != nil && contract.IsReadOnly(parent) {
				reply.Code = "cancelled"
			} else if !outcomeUnknown {
				var written bool
				reply, written, err = s.callHost(ctx, request.Method, []byte(request.Input))
				mayWrite = mayWrite || written
				if err != nil {
					return nil, err
				}
			}
			if reply.Code == "plugin_outcome_unknown" {
				// Drain without dispatching more capabilities; the next operation can check the original outcome.
				mayWrite, outcomeUnknown = true, true
			}
			encoded, err := json.Marshal(struct {
				Value                json.RawMessage `json:"value,omitempty"`
				Code                 string          `json:"code,omitempty"`
				FileChanged          bool            `json:"fileChanged,omitempty"`
				ConfigurationChanged bool            `json:"configurationChanged,omitempty"`
			}{reply.Value, reply.Code, reply.FileChanged, reply.ConfigurationChanged})
			if err != nil {
				return nil, ErrExecution
			}
			err = budget.run(ctx, func(ctx context.Context) error {
				value, err := s.vm.method(ctx, s.controller, s.settle, request.ID, string(encoded))
				if err == nil {
					s.vm.call(ctx, "QJS_FreeValue", s.vm.context, value)
				}
				return err
			})
			if err != nil {
				return nil, err
			}
		}
	}
}
func (s *Service) callHost(ctx context.Context, method string, input json.RawMessage) (reply HostReply, mayWrite bool, resultErr error) {
	if s.closed.Load() || ctx.Err() != nil {
		return HostReply{}, false, ErrUnavailable
	}
	if ctx.Value(callbackModeKey{}) == "notice" {
		return HostReply{Code: "forbidden"}, false, nil
	}
	if s.host == nil {
		return HostReply{Code: "forbidden"}, false, nil
	}
	// Trusted storage shares a bounded I/O budget without spending guest execution time.
	hostContext := ctx
	if strings.HasPrefix(method, "files.") || strings.HasPrefix(method, "data.") {
		if wall, ok := ctx.Value(interactionBudgetKey{}).(*invocationBudget); ok {
			var finish func() error
			var err error
			hostContext, finish, err = wall.beginStorage(ctx)
			if err != nil {
				return HostReply{}, false, err
			}
			defer func() {
				if err := finish(); resultErr == nil {
					resultErr = err
				}
			}()
		}
	}
	select {
	case hostCallSlots <- struct{}{}:
	default:
		return HostReply{Code: "capability_unavailable"}, false, nil
	}
	mayWrite = !slices.Contains([]string{"identity.allocate", "ui.dialog.open", "ui.view.context", "ui.view.state.read", "jobs.get", "jobs.list", "config.read", "api.discover", "api.calendar.sources", "api.calendar.items", "api.watch", "api.event.watch", "api.unwatch", "api.watch.current", "files.conflicts.list", "files.conflicts.versions", "files.conflicts.read", "files.conflicts.outcome", "files.lookup", "files.scoped.read", "files.scoped.pending", "files.scoped.outcome", "files.grants.list", "files.upload.state", "files.upload.read", "files.pending", "files.read", "files.read.chunk", "files.list", "files.recent", "files.search", "files.index.displays", "files.index.filtered", "files.index.branch", "files.index.references", "files.index.summaries", "files.index.rebuild", "data.attachment.read", "data.get", "data.list", "data.pending", "data.outcome", "entities.list", "entities.resolve", "entities.describe", "notifications.status", "system.status", "system.environment", "system.applications.list", "system.applications.icon", "system.desktop.list", "system.desktop.icon", "system.programs.icon", "system.links.icon", "system.icons.normalize", "system.resources.binding", "system.resources.list", "system.resources.icon"}, method)
	if method == "files.materialize" {
		var fields map[string]json.RawMessage
		if contract.Decode(input, &fields) == nil && string(fields["checkOnly"]) == "true" {
			mayWrite = false
		}
	}
	if method == "api.invoke" && contract.IsReadOnly(ctx) {
		mayWrite = false
	}
	failureCode := "capability_unavailable"
	if mayWrite {
		failureCode = "plugin_outcome_unknown"
	}
	completed := make(chan HostReply, 1)
	go func() {
		result := HostReply{Code: failureCode}
		defer func() {
			if recover() != nil {
				result = HostReply{Code: failureCode}
			}
			completed <- result
			<-hostCallSlots
		}()
		result = s.host(hostContext, method, bytes.Clone(input))
	}()
	select {
	case reply = <-completed:
	case <-hostContext.Done():
		return HostReply{}, mayWrite, ErrUnavailable
	}
	if reply.FileChanged {
		value, err := DecodeServiceValue(reply.Value)
		metadata, object := value.(map[string]any)
		if reply.Code != "" || !slices.Contains([]string{"files.write", "files.delete", "files.restore", "files.upload.commit", "files.conflicts.resolve"}, method) || err != nil || !object || metadata["status"] != "committed" {
			return HostReply{}, true, ErrExecution
		}
	}
	if reply.ConfigurationChanged {
		value, err := DecodeServiceValue(reply.Value)
		snapshot, object := value.(map[string]any)
		revision, number := snapshot["revision"].(json.Number)
		n, nerr := revision.Int64()
		request, requestOK := snapshot["requestId"].(string)
		_, values := snapshot["values"].(map[string]any)
		if reply.Code != "" || method != "config.write" || err != nil || !object || len(snapshot) != 3 || !number || nerr != nil || n < 1 || n > 9007199254740991 || !requestOK || !contract.IsID(request) || !values {
			return HostReply{}, true, ErrExecution
		}
	}
	if reply.Code != "" {
		if reply.Code == "unknown" && mayWrite {
			reply.Code = "plugin_outcome_unknown"
		}
		if !knownServiceCode(reply.Code) {
			reply.Code = failureCode
		}
		reply.Value = nil
		if reply.Code != "plugin_outcome_unknown" {
			mayWrite = false
		}
	} else if _, err := DecodeServiceValue(reply.Value); err != nil {
		if mayWrite {
			return HostReply{}, true, ErrExecution
		} else {
			reply = HostReply{Code: "body_too_large"}
		}
	}
	return reply, mayWrite, nil
}
func DecodeServiceValue(source []byte) (any, error) {
	if len(source) == 0 || len(source) > MaxResult {
		return nil, ErrInput
	}
	var value struct {
		Value any `json:"value"`
	}
	if err := contract.Decode(append(append([]byte("{\"value\":"), source...), '}'), &value); err != nil {
		return nil, ErrInput
	}
	return value.Value, nil
}
func knownServiceCode(code string) bool {
	return slices.Contains([]string{"cancelled", "invalid_argument", "not_found", "conflict", "forbidden", "capability_unavailable", "body_too_large", "plugin_storage_quota_exceeded", "plugin_index_not_ready", "plugin_ui_unavailable", "plugin_outcome_unknown", "unknown", "external_change", "protected_input_quota_exceeded", "grant_limit", "system_action_pending"}, code)
}
