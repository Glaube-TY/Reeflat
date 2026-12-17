// Package runner hosts the mature QuickJS-NG WASI engine without ambient OS capabilities.
package runner

import (
	"bytes"
	"compress/gzip"
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"io"
	"runtime"
	"sync"
	"sync/atomic"
	"time"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

//go:embed assets/quickjs.wasm.gz
var packedQuickJS []byte

var quickJS = sync.OnceValues(func() ([]byte, error) {
	reader, err := gzip.NewReader(bytes.NewReader(packedQuickJS))
	if err != nil {
		return nil, err
	}
	defer reader.Close()
	return io.ReadAll(reader)
})

var sharedCompilerCache = wazero.NewCompilationCache()
var sharedCompilerMu sync.Mutex

const (
	MaxLinearMemory = 32 * 1024 * 1024
	MaxHeap         = 16 * 1024 * 1024
	MaxStack        = 256 * 1024
	MaxSource       = 1024 * 1024
	MaxResult       = 16384
	MaxTurn         = 250 * time.Millisecond
	MaxWall         = time.Second
	MaxStartup      = 3 * time.Second
)

var (
	ErrExecution = errors.New("execution_failed")
	ErrLimit     = errors.New("execution_limit")
)

type Engine struct {
	host   wazero.Runtime
	code   wazero.CompiledModule
	vms    sync.Map
	closed atomic.Bool
}

func New(ctx context.Context) (*Engine, error) {
	return newEngine(ctx, runtime.GOOS == "ios")
}

func newEngine(ctx context.Context, interpreter bool) (_ *Engine, resultErr error) {
	module, err := quickJS()
	if err != nil {
		return nil, err
	}
	config := wazero.NewRuntimeConfig()
	// Android uses the Linux executable-memory backend but is absent from wazero's automatic compiler selection.
	if runtime.GOOS == "android" {
		config = wazero.NewRuntimeConfigCompiler()
	}
	if interpreter {
		config = wazero.NewRuntimeConfigInterpreter()
	}
	if (runtime.GOOS == "windows" || runtime.GOOS == "android") && !interpreter {
		sharedCompilerMu.Lock()
		defer sharedCompilerMu.Unlock()
		config = config.WithCompilationCache(sharedCompilerCache)
	}
	host := wazero.NewRuntimeWithConfig(ctx, config.WithMemoryLimitPages(MaxLinearMemory/65536).WithCloseOnContextDone(true))
	defer func() {
		if resultErr != nil {
			host.Close(context.Background())
		}
	}()
	if _, err := wasi_snapshot_preview1.Instantiate(ctx, host); err != nil {
		return nil, err
	}
	code, err := host.CompileModule(ctx, module)
	if err != nil {
		return nil, err
	}
	for _, imported := range code.ImportedFunctions() {
		module, name, _ := imported.Import()
		if module == "env" && name == "jsFunctionProxy" {
			_, err = host.NewHostModuleBuilder("env").NewFunctionBuilder().
				WithGoModuleFunction(api.GoModuleFunc(func(context.Context, api.Module, []uint64) {
					panic("undeclared host call")
				}), imported.ParamTypes(), imported.ResultTypes()).Export(name).Instantiate(ctx)
			if err != nil {
				return nil, err
			}
		} else if module != "wasi_snapshot_preview1" {
			return nil, errors.New("unsupported engine import")
		}
	}
	return &Engine{host: host, code: code}, nil
}

func (e *Engine) Close() error {
	e.closed.Store(true)
	e.vms.Range(func(key, value any) bool { key.(*virtualMachine).close(); return true })
	return e.host.Close(context.Background())
}

// EvaluateSync is the M1 pure-logic proof; declared services share the same bounded VM.
func (e *Engine) EvaluateSync(parent context.Context, source string) ([]byte, error) {
	if !validSource(source) {
		return nil, ErrLimit
	}
	ctx, cancel := context.WithTimeout(parent, MaxWall)
	defer cancel()
	vm, err := e.newVM(ctx)
	if err != nil {
		return nil, err
	}
	defer vm.close()
	encoded, _ := json.Marshal(source)
	wrapper := "(function(stringify,run){const value=run(" + string(encoded) + ");if(value&&typeof value.then==='function')throw Error('async requires a service host');return stringify(value)})(JSON.stringify,eval)"
	turn, stop := context.WithTimeout(ctx, MaxTurn)
	defer stop()
	return vm.evaluate(turn, wrapper, MaxResult)
}
