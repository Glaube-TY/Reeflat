package runner

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"sync"
	"unicode/utf8"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
)

const MaxInstances = 16

var runtimeSlots = make(chan struct{}, MaxInstances)

type virtualMachine struct {
	engine    *Engine
	module    api.Module
	context   uint64
	closeOnce sync.Once
	closeErr  error
}

func (e *Engine) newVM(ctx context.Context) (vm *virtualMachine, resultErr error) {
	if e.closed.Load() {
		return nil, ErrExecution
	}
	select {
	case runtimeSlots <- struct{}{}:
	default:
		return nil, ErrLimit
	}
	module, err := e.host.InstantiateModule(ctx, e.code, wazero.NewModuleConfig().WithName("").WithStartFunctions().WithSysWalltime().WithSysNanotime().WithStdout(io.Discard).WithStderr(io.Discard))
	if err != nil {
		<-runtimeSlots
		return nil, ErrExecution
	}
	vm = &virtualMachine{engine: e, module: module}
	e.vms.Store(vm, struct{}{})
	created := vm
	defer func() {
		if resultErr != nil {
			created.close()
		}
	}()
	if e.closed.Load() {
		return nil, ErrExecution
	}
	runtime, err := vm.call(ctx, "New_QJS", MaxHeap, MaxStack, 0, MaxHeap/2)
	if err != nil || runtime == 0 {
		return nil, ErrExecution
	}
	vm.context, err = vm.call(ctx, "QJS_GetContext", runtime)
	if err != nil || vm.context == 0 {
		return nil, ErrExecution
	}
	return vm, nil
}
func (v *virtualMachine) close() error {
	v.closeOnce.Do(func() { v.closeErr = v.module.Close(context.Background()); v.engine.vms.Delete(v); <-runtimeSlots })
	return v.closeErr
}
func (v *virtualMachine) call(ctx context.Context, name string, args ...uint64) (uint64, error) {
	fn := v.module.ExportedFunction(name)
	if fn == nil {
		return 0, ErrExecution
	}
	result, err := fn.Call(ctx, args...)
	if err != nil {
		return 0, ErrExecution
	}
	if len(result) == 0 {
		return 0, nil
	}
	return result[0], nil
}
func (v *virtualMachine) putString(ctx context.Context, text string) (uint64, error) {
	pointer, err := v.call(ctx, "malloc", uint64(len(text)+1))
	if err != nil || pointer == 0 || pointer > MaxLinearMemory {
		return 0, ErrLimit
	}
	if !v.module.Memory().Write(uint32(pointer), append([]byte(text), 0)) {
		return 0, ErrLimit
	}
	return pointer, nil
}
func (v *virtualMachine) evaluateValue(ctx context.Context, source string) (uint64, error) {
	script, err := v.putString(ctx, source)
	if err != nil {
		return 0, err
	}
	defer v.call(ctx, "free", script)
	name, err := v.putString(ctx, "plugin.js")
	if err != nil {
		return 0, err
	}
	defer v.call(ctx, "free", name)
	options, err := v.call(ctx, "QJS_CreateEvalOption", script, 0, 0, name, 8)
	if err != nil || options == 0 {
		return 0, ErrExecution
	}
	defer v.call(ctx, "free", options)
	result, err := v.call(ctx, "QJS_Eval", v.context, options)
	if err != nil {
		return 0, err
	}
	exception, err := v.call(ctx, "JS_HasException", v.context)
	if err != nil || exception != 0 {
		return 0, ErrExecution
	}
	return result, nil
}

func (v *virtualMachine) evaluate(ctx context.Context, source string, maximum int) ([]byte, error) {
	result, err := v.evaluateValue(ctx, source)
	if err != nil {
		return nil, err
	}
	defer v.call(ctx, "QJS_FreeValue", v.context, result)
	return v.readValue(ctx, result, maximum)
}
func (v *virtualMachine) readValue(ctx context.Context, result uint64, maximum int) ([]byte, error) {
	// Keep the JS string/value alive until its bytes are copied, then release both ABI allocations.
	packedPointer, err := v.call(ctx, "QJS_ToCString", v.context, result)
	if err != nil || packedPointer == 0 || packedPointer > MaxLinearMemory {
		return nil, ErrExecution
	}
	defer v.call(ctx, "free", packedPointer)
	packed, ok := v.module.Memory().ReadUint64Le(uint32(packedPointer))
	if !ok {
		return nil, ErrExecution
	}
	address, length := uint32(packed>>32), uint32(packed)
	defer v.call(ctx, "JS_FreeCString", v.context, uint64(address))
	if length == 0 || uint64(length) > uint64(maximum) {
		return nil, ErrLimit
	}
	output, ok := v.module.Memory().Read(address, length)
	if !ok || !utf8.Valid(output) || !json.Valid(output) || ctx.Err() != nil {
		return nil, ErrExecution
	}
	return bytes.Clone(output), nil
}
func validSource(source string) bool {
	return len(source) > 0 && len(source) <= MaxSource && utf8.ValidString(source) && !bytes.ContainsRune([]byte(source), 0)
}

func (v *virtualMachine) property(ctx context.Context, object uint64, name string) (uint64, error) {
	pointer, err := v.putString(ctx, name)
	if err != nil {
		return 0, err
	}
	defer v.call(ctx, "free", pointer)
	return v.call(ctx, "JS_GetPropertyStr", v.context, object, pointer)
}
func (v *virtualMachine) method(ctx context.Context, object, function uint64, args ...any) (uint64, error) {
	values := make([]uint64, 0, len(args))
	defer func() {
		for _, value := range values {
			v.call(ctx, "QJS_FreeValue", v.context, value)
		}
	}()
	for _, arg := range args {
		encoded, err := json.Marshal(arg)
		if err != nil {
			return 0, ErrExecution
		}
		pointer, err := v.putString(ctx, string(encoded))
		if err != nil {
			return 0, err
		}
		value, err := v.call(ctx, "QJS_ParseJSON", v.context, pointer)
		v.call(ctx, "free", pointer)
		if err != nil {
			return 0, err
		}
		values = append(values, value)
		exception, checkErr := v.call(ctx, "JS_HasException", v.context)
		if checkErr != nil || exception != 0 {
			return 0, ErrExecution
		}
	}
	var argv uint64
	if len(values) > 0 {
		var err error
		argv, err = v.call(ctx, "malloc", uint64(len(values)*8))
		if err != nil || argv == 0 || argv > MaxLinearMemory {
			return 0, ErrLimit
		}
		defer v.call(ctx, "free", argv)
		for i, value := range values {
			if !v.module.Memory().WriteUint64Le(uint32(argv)+uint32(i*8), value) {
				return 0, ErrLimit
			}
		}
	}
	result, err := v.call(ctx, "QJS_Call", v.context, function, object, uint64(len(values)), argv)
	if err != nil {
		return 0, err
	}
	exception, err := v.call(ctx, "JS_HasException", v.context)
	if err != nil || exception != 0 {
		v.call(ctx, "QJS_FreeValue", v.context, result)
		return 0, ErrExecution
	}
	return result, nil
}
