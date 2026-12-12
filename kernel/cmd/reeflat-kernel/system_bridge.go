package main

import (
	"context"
	"encoding/json"
	"errors"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type nativeResult struct {
	ID     string          `json:"id"`
	OK     bool            `json:"ok"`
	Result json.RawMessage `json:"result,omitempty"`
	Code   string          `json:"code,omitempty"`
}
type nativePending struct {
	ctx            context.Context
	method         string
	write, claimed bool
	result         chan nativeResult
}

// systemBridge is private anonymous-pipe control, never a renderer operation.
type systemBridge struct {
	mu                      sync.Mutex
	send                    func(any) error
	pending                 map[string]*nativePending
	closed                  bool
	workerCalls             map[string]context.CancelFunc
	applyNotificationPolicy func(storage.NotificationPolicy) error
	cleanExit               bool
}

func (b *systemBridge) Notify(ctx context.Context, notification platform.Notification) error {
	return b.call(ctx, "native.notifications.show", notification, nil)
}

func newSystemBridge() *systemBridge { return &systemBridge{pending: map[string]*nativePending{}} }
func (b *systemBridge) close() {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.closed = true
	for _, cancel := range b.workerCalls {
		cancel()
	}
	for id, p := range b.pending {
		select {
		case p.result <- nativeResult{ID: id, Code: "plugin_outcome_unknown"}:
		default:
		}
	}
}
func (b *systemBridge) call(ctx context.Context, method string, input any, output any) error {
	id, err := contract.NewID()
	if err != nil {
		return err
	}
	encoded, err := contract.MarshalJSON(input)
	if err != nil {
		return platform.ErrInvalid
	}
	if len(encoded) > 16384 {
		return platform.ErrTooLarge
	}
	write := method == "native.notifications.show" || method == "system.desktop.open" || method == "native.files.open" || method == "system.applications.open" || method == "system.links.open" || method == "native.resources.open" || method == "native.resources.menu"
	p := &nativePending{ctx: ctx, write: write, method: method, result: make(chan nativeResult, 1)}
	b.mu.Lock()
	if b.closed || b.send == nil || len(b.pending) >= 16 {
		b.mu.Unlock()
		return platform.ErrUnavailable
	}
	b.pending[id] = p
	send := b.send
	b.mu.Unlock()
	defer func() { b.mu.Lock(); delete(b.pending, id); b.mu.Unlock() }()
	call := map[string]any{"id": id, "method": method, "input": input}
	if method == "native.programs.select" || method == "native.resources.select" || method == "native.resources.menu" {
		request := broker.RequestFrameID(ctx)
		if request == "" {
			return platform.ErrUnavailable
		}
		call["requestId"] = request
		defer send(map[string]any{"format": 1, "nativeCancel": map[string]any{"id": id}})
	}
	frame := map[string]any{"format": 1, "nativeCall": call}
	if err := send(frame); err != nil {
		return platform.ErrUnknown
	}
	select {
	case result := <-p.result:
		if !result.OK {
			switch result.Code {
			case "notification_policy_changed":
				return platform.ErrNotificationPaused
			case "notification_permission_denied":
				return platform.ErrNotificationPermission
			case "invalid_argument", "forbidden", "not_found", "capability_unavailable", "body_too_large", "system_action_pending":
				return errors.New(result.Code)
			default:
				return platform.ErrUnknown
			}
		}
		if output == nil {
			if string(result.Result) != "null" {
				return platform.ErrUnknown
			}
			return nil
		}
		envelope := struct {
			Value any `json:"value"`
		}{Value: output}
		wrapped := append(append([]byte(`{"value":`), result.Result...), '}')
		if contract.Decode(wrapped, &envelope) != nil {
			return platform.ErrUnavailable
		}
		return nil
	case <-ctx.Done():
		b.mu.Lock()
		unclaimedMenu := method == "native.resources.menu" && !p.claimed
		b.mu.Unlock()
		if write && !unclaimedMenu {
			return platform.ErrUnknown
		}
		return platform.ErrUnavailable
	}
}
func (b *systemBridge) receive(packet []byte) (bool, error) {
	var header map[string]json.RawMessage
	if json.Unmarshal(packet, &header) != nil {
		return false, nil
	}
	if _, ok := header["nativeExit"]; ok {
		if len(header) != 2 || string(header["format"]) != "1" || string(header["nativeExit"]) != "true" {
			return true, platform.ErrInvalid
		}
		b.cleanExit = true
		return true, nil
	}
	if _, ok := header["notificationPolicy"]; ok {
		var frame struct {
			Format int                        `json:"format"`
			Policy storage.NotificationPolicy `json:"notificationPolicy"`
		}
		if b.applyNotificationPolicy == nil || len(packet) > 1024 || contract.Decode(packet, &frame) != nil || frame.Format != 1 {
			return true, platform.ErrInvalid
		}
		return true, b.applyNotificationPolicy(frame.Policy)
	}
	if source, ok := header["workerCancel"]; ok {
		var frame struct {
			Format int `json:"format"`
			Cancel struct {
				ID string `json:"id"`
			} `json:"workerCancel"`
		}
		if len(packet) > 4096 || len(header) != 2 || contract.Decode(packet, &frame) != nil || frame.Format != 1 || !validWorkerCorrelation(frame.Cancel.ID) || source == nil {
			return true, platform.ErrInvalid
		}
		b.mu.Lock()
		if b.workerCalls == nil {
			b.mu.Unlock()
			return true, platform.ErrInvalid
		}
		cancel := b.workerCalls[frame.Cancel.ID]
		b.mu.Unlock()
		if cancel != nil {
			cancel()
		}
		return true, nil
	}
	_, reply := header["nativeReply"]
	_, claim := header["nativeClaim"]
	if !reply && !claim {
		return false, nil
	}
	if len(packet) > 2*1024*1024 || len(header) != 2 || reply == claim {
		return true, platform.ErrInvalid
	}
	var frame struct {
		Format      int           `json:"format"`
		NativeReply *nativeResult `json:"nativeReply,omitempty"`
		NativeClaim *struct {
			ID string `json:"id"`
		} `json:"nativeClaim,omitempty"`
	}
	if contract.Decode(packet, &frame) != nil || frame.Format != 1 {
		return true, platform.ErrInvalid
	}
	id := ""
	if frame.NativeClaim != nil {
		id = frame.NativeClaim.ID
	} else if frame.NativeReply != nil {
		id = frame.NativeReply.ID
	}
	if !contract.IsID(id) {
		return true, platform.ErrInvalid
	}
	b.mu.Lock()
	p := b.pending[id]
	send := b.send
	if p == nil {
		b.mu.Unlock()
		return true, nil
	}
	if frame.NativeClaim != nil {
		granted := p.write && !p.claimed && !b.closed
		p.claimed = true
		b.mu.Unlock()
		code := ""
		if !granted {
			code = "forbidden"
		} else if err := broker.CheckSystemDispatch(p.ctx); err != nil {
			code = broker.ErrorCode(err)
			if errors.Is(err, platform.ErrNotificationPaused) {
				code = "notification_policy_changed"
			}
		}
		err := send(map[string]any{"format": 1, "nativeClaimResult": nativeResult{ID: id, OK: code == "", Code: code}})
		if code != "" {
			select {
			case p.result <- nativeResult{ID: id, Code: code}:
			default:
			}
		}
		return true, err
	}
	result := *frame.NativeReply
	if p.write && !p.claimed && result.OK {
		var menu platform.ResourceMenuResult
		if p.method != "native.resources.menu" || contract.Decode(result.Result, &menu) != nil || !menu.Cancelled {
			b.mu.Unlock()
			return true, platform.ErrInvalid
		}
	}
	b.mu.Unlock()
	if result.OK && result.Code != "" || !result.OK && result.Code == "" || result.OK && result.Result == nil {
		return true, platform.ErrInvalid
	}
	select {
	case p.result <- result:
	default:
	}
	return true, nil
}

// Worker requests are registered before the scanner admits a following cancellation frame.
func (b *systemBridge) workerScope(ctx context.Context, source []byte) (context.Context, func(), string, error) {
	if b.workerCalls == nil {
		return ctx, func() {}, "", nil
	}
	var request broker.Request
	if len(source) > 16384 || contract.Decode(source, &request) != nil || request.Format != 1 || !validWorkerCorrelation(request.ID) {
		return nil, nil, "", platform.ErrInvalid
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.closed || len(b.workerCalls) >= 16 || b.workerCalls[request.ID] != nil {
		return nil, nil, request.ID, platform.ErrUnavailable
	}
	next, cancel := context.WithCancel(ctx)
	b.workerCalls[request.ID] = cancel
	return next, func() { cancel(); b.mu.Lock(); delete(b.workerCalls, request.ID); b.mu.Unlock() }, request.ID, nil
}

func (b *systemBridge) SelectResourceDirectory(ctx context.Context, request platform.ResourceSelection) (*platform.DirectoryGrant, error) {
	var result *platform.DirectoryGrant
	err := b.call(ctx, "native.resources.select", request, &result)
	return result, err
}

func (b *systemBridge) Applications(ctx context.Context) ([]platform.Application, error) {
	var result []platform.Application
	err := b.call(ctx, "system.applications.list", map[string]any{}, &result)
	if err == nil && result == nil {
		err = platform.ErrUnavailable
	}
	return result, err
}
func (b *systemBridge) ApplicationIcon(ctx context.Context, key string, size int) ([]byte, error) {
	var result []byte
	err := b.call(ctx, "system.applications.icon", map[string]any{"applicationKey": key, "pixelSize": size}, &result)
	return result, err
}
func (b *systemBridge) OpenApplication(ctx context.Context, key string) error {
	return b.call(ctx, "system.applications.open", map[string]any{"applicationKey": key}, nil)
}
func (b *systemBridge) OpenManagedFile(ctx context.Context, file platform.ManagedFile) error {
	return b.call(ctx, "native.files.open", file, nil)
}
func (b *systemBridge) OpenLink(ctx context.Context, uri string) error {
	return b.call(ctx, "system.links.open", map[string]any{"uri": uri}, nil)
}

func (b *systemBridge) ListResourceDirectory(ctx context.Context, grant platform.DirectoryGrant, parent string, offset, limit int) (platform.ResourcePage, error) {
	var result platform.ResourcePage
	err := b.call(ctx, "native.resources.list", map[string]any{"grant": grant, "parent": parent, "offset": offset, "limit": limit}, &result)
	return result, err
}
func (b *systemBridge) ShowResourceContextMenu(ctx context.Context, grant platform.DirectoryGrant, key string) (platform.ResourceMenuResult, error) {
	var result platform.ResourceMenuResult
	err := b.call(ctx, "native.resources.menu", map[string]any{"grant": grant, "entryKey": key}, &result)
	return result, err
}
func (b *systemBridge) OpenResourceEntry(ctx context.Context, grant platform.DirectoryGrant, key string) error {
	return b.call(ctx, "native.resources.open", map[string]any{"grant": grant, "entryKey": key}, nil)
}
func (b *systemBridge) ResourceEntryIcon(ctx context.Context, grant platform.DirectoryGrant, key string, size int) ([]byte, error) {
	var result []byte
	err := b.call(ctx, "native.resources.icon", map[string]any{"grant": grant, "entryKey": key, "pixelSize": size}, &result)
	return result, err
}

// The main-owned worker opens no Root and only exposes this bounded native port.
func systemWorkerHandle(system platform.System, bridge *systemBridge) func(context.Context, []byte) broker.Response {
	return func(ctx context.Context, source []byte) broker.Response {
		var request broker.Request
		if len(source) > 16384 || contract.Decode(source, &request) != nil || request.Format != 1 || !validWorkerCorrelation(request.ID) {
			return broker.Response{Code: "invalid_argument"}
		}
		reply := broker.Response{ID: request.ID}
		if system == nil {
			reply.Code = "capability_unavailable"
			return reply
		}
		if bridge != nil && (request.OperationID == "system.desktop.open" || request.OperationID == "native.files.open" || request.OperationID == "system.applications.open" || request.OperationID == "system.links.open" || request.OperationID == "native.resources.open" || request.OperationID == "native.resources.menu") {
			ctx = platform.WithDispatchCheck(ctx, func(now context.Context) error {
				return bridge.call(now, "system.execution.claim", map[string]any{"requestId": request.ID}, nil)
			})
		}
		var value any
		var err error
		switch request.OperationID {
		case "native.files.open":
			var input struct {
				platform.ManagedFile
				DataRoot string `json:"dataRoot"`
			}
			var fields map[string]json.RawMessage
			native, ok := system.(interface {
				OpenResource(context.Context, string) error
			})
			if !ok {
				err = platform.ErrUnavailable
			} else if contract.Decode(request.Input, &input) != nil || contract.Decode(request.Input, &fields) != nil || len(fields) != 4 {
				err = platform.ErrInvalid
			} else {
				err = storage.WithManagedFile(ctx, input.DataRoot, input.ManagedFile, native.OpenResource)
			}
		case "native.programs.choose", "native.programs.inspect":
			value, err = workerProgramCall(ctx, system, request.OperationID, request.Input)
		case "native.resources.choose":
			value, err = workerDirectoryChoose(ctx, system, request.Input)
		case "native.resources.inspect", "native.resources.list", "native.resources.icon", "native.resources.open", "native.resources.menu":
			value, err = workerResourceCall(ctx, system, request.OperationID, request.Input)
		case "system.desktop.list", "system.desktop.icon", "system.desktop.open":
			value, err = workerDesktopCall(ctx, system, request.OperationID, request.Input)
		case "system.applications.list":
			var empty struct{}
			if contract.Decode(request.Input, &empty) != nil {
				err = platform.ErrInvalid
			} else {
				value, err = system.Applications(ctx)
			}
		case "system.applications.icon", "system.applications.open":
			var input struct {
				ApplicationKey string `json:"applicationKey"`
				PixelSize      *int   `json:"pixelSize,omitempty"`
			}
			var fields map[string]json.RawMessage
			if contract.Decode(request.Input, &input) != nil || contract.Decode(request.Input, &fields) != nil || !platform.ValidSystemText(input.ApplicationKey, 2048) || fields["applicationKey"] == nil {
				err = platform.ErrInvalid
				break
			}
			if request.OperationID == "system.applications.open" {
				if len(fields) != 1 {
					err = platform.ErrInvalid
				} else {
					err = system.OpenApplication(ctx, input.ApplicationKey)
				}
			} else {
				size := 24
				if input.PixelSize != nil {
					size = *input.PixelSize
				}
				if len(fields) > 2 || fields["pixelSize"] == nil && len(fields) != 1 || !platform.ValidResourceIconSize(size) {
					err = platform.ErrInvalid
				} else {
					value, err = system.ApplicationIcon(ctx, input.ApplicationKey, size)
				}
			}
		case "system.links.open":
			var input struct {
				URI string `json:"uri"`
			}
			var fields map[string]json.RawMessage
			if contract.Decode(request.Input, &input) != nil || contract.Decode(request.Input, &fields) != nil || len(fields) != 1 || fields["uri"] == nil || !platform.ValidLink(input.URI) {
				err = platform.ErrInvalid
			} else {
				err = system.OpenLink(ctx, input.URI)
			}
		default:
			err = platform.ErrUnavailable
		}
		if err != nil {
			reply.Code = broker.ErrorCode(err)
			return reply
		}
		encoded, err := contract.MarshalJSON(value)
		if err != nil || len(encoded) > 1024*1024 {
			reply.Code = "body_too_large"
			return reply
		}
		reply.OK = true
		reply.Result = json.RawMessage(encoded)
		return reply
	}
}
func validWorkerCorrelation(id string) bool {
	if len(id) < 1 || len(id) > 64 {
		return false
	}
	for _, r := range id {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_') {
			return false
		}
	}
	return true
}

func (b *systemBridge) DesktopItems(ctx context.Context) ([]platform.DesktopItem, error) {
	var out []platform.DesktopItem
	err := b.call(ctx, "system.desktop.list", map[string]any{}, &out)
	return out, err
}
func (b *systemBridge) DesktopIcon(ctx context.Context, key string, size int) ([]byte, error) {
	var out []byte
	err := b.call(ctx, "system.desktop.icon", map[string]any{"entryKey": key, "pixelSize": size}, &out)
	return out, err
}
func (b *systemBridge) OpenDesktopItem(ctx context.Context, key string) error {
	return b.call(ctx, "system.desktop.open", map[string]any{"entryKey": key}, nil)
}
func (b *systemBridge) ShowShellContextMenu(ctx context.Context, kind, key string) (platform.ResourceMenuResult, error) {
	var out platform.ResourceMenuResult
	err := b.call(ctx, "native.resources.menu", map[string]any{"kind": kind, "entryKey": key}, &out)
	return out, err
}

func (b *systemBridge) SelectPrograms(ctx context.Context, request platform.ProgramSelection) ([]platform.LocalProgram, error) {
	var result []platform.LocalProgram
	err := b.call(ctx, "native.programs.select", request, &result)
	return result, err
}
