mod bundled;
mod interaction;
pub use interaction::wait_for_interaction;
mod service;
pub use bundled::{
    ACCOUNTING, ASSISTANT, CALENDAR, CAPSULES, FILES, JOURNAL, LAUNCHER, NOTES, TASKS,
};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
pub use service::{Rejection, Reply, Service};
use std::{
    io::Read,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wasmi::{
    Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedResumableCall, Val, WasmParams, WasmResults,
};

fn service_trace(event: Value) {
    if cfg!(debug_assertions) && std::env::var_os("REEFLAT_SERVICE_TRACE").is_some() {
        use std::io::Write;
        let _ = writeln!(std::io::stderr().lock(), "{event}");
    }
}

pub const MAX_LINEAR_MEMORY: usize = 32 << 20;
pub const MAX_SOURCE: usize = 1 << 20;
pub const MAX_RESULT: usize = 16384;
pub const MAX_HEAP: i32 = 16 << 20;
pub const MAX_STACK: i32 = 256 << 10;
pub const MAX_STARTUP: Duration = Duration::from_secs(3);
pub const MAX_TURN: Duration = Duration::from_millis(250);
pub const MAX_WALL: Duration = Duration::from_secs(1);
pub const MAX_INSTANCES: usize = 16;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Failure {
    Startup,
    Source,
    Execution,
    Deadline,
    Result,
    Busy,
}

impl From<wasmi::Error> for Failure {
    fn from(_: wasmi::Error) -> Self {
        Self::Execution
    }
}

static MODULE: OnceLock<Result<Module, Failure>> = OnceLock::new();
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

fn compile() -> Result<Module, Failure> {
    let mut wasm = Vec::new();
    GzDecoder::new(&include_bytes!("../quickjs.wasm.gz")[..])
        .read_to_end(&mut wasm)
        .map_err(|_| Failure::Startup)?;
    let mut config = Config::default();
    config.consume_fuel(true);
    Module::new(&Engine::new(&config), &wasm).map_err(|_| Failure::Startup)
}

struct Vm {
    store: Store<StoreLimits>,
    instance: Instance,
    memory: Memory,
    deadline: Instant,
}

impl Vm {
    fn new(module: &Module, deadline: Instant) -> Result<Self, Failure> {
        let engine = module.engine();
        let mut store = Store::new(
            engine,
            StoreLimitsBuilder::new()
                .memory_size(MAX_LINEAR_MEMORY)
                .memories(1)
                .build(),
        );
        store.limiter(|limits| limits);
        store.set_fuel(100_000)?;
        let mut linker = Linker::new(engine);
        for import in module.imports() {
            let namespace = import.module();
            let name = import.name();
            let signature = import.ty().func().ok_or(Failure::Startup)?.clone();
            if namespace == "env" && name == "jsFunctionProxy" {
                linker
                    .func_new(namespace, name, signature, |_, _, _| {
                        Err(wasmi::Error::new("undeclared host call"))
                    })
                    .map_err(|_| Failure::Startup)?;
            } else if namespace == "wasi_snapshot_preview1" {
                let clock = name == "clock_time_get";
                linker
                    .func_new(
                        namespace,
                        name,
                        signature,
                        move |mut caller, args, results| {
                            let Some(status) = results.first_mut() else {
                                return Err(wasmi::Error::new("exit"));
                            };
                            *status = Val::I32(76);
                            if clock {
                                let address =
                                    args[2].i32().ok_or(wasmi::Error::new("clock"))? as usize;
                                let memory = caller
                                    .get_export("memory")
                                    .and_then(|item| item.into_memory())
                                    .ok_or(wasmi::Error::new("memory"))?;
                                let now = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_nanos() as u64;
                                memory
                                    .write(&mut caller, address, &now.to_le_bytes())
                                    .map_err(|_| wasmi::Error::new("clock"))?;
                                *status = Val::I32(0);
                            }
                            Ok(())
                        },
                    )
                    .map_err(|_| Failure::Startup)?;
            } else {
                return Err(Failure::Startup);
            }
        }
        let instance = linker
            .instantiate(&mut store, module)?
            .ensure_no_start(&mut store)
            .map_err(|_| Failure::Startup)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or(Failure::Startup)?;
        Ok(Self {
            store,
            instance,
            memory,
            deadline,
        })
    }

    fn call<T: WasmParams, R: WasmResults>(&mut self, name: &str, args: T) -> Result<R, Failure> {
        let function = self.instance.get_typed_func::<T, R>(&self.store, name)?;
        let mut invocation = function.call_resumable(&mut self.store, args)?;
        loop {
            if Instant::now() >= self.deadline {
                return Err(Failure::Deadline);
            }
            match invocation {
                TypedResumableCall::Finished(value) => return Ok(value),
                TypedResumableCall::HostTrap(_) => return Err(Failure::Execution),
                TypedResumableCall::OutOfFuel(paused) => {
                    self.store.set_fuel(paused.required_fuel().max(100_000))?;
                    invocation = paused.resume(&mut self.store)?;
                }
            }
        }
    }

    fn put(&mut self, value: &str) -> Result<i32, Failure> {
        let bytes = std::ffi::CString::new(value).map_err(|_| Failure::Source)?;
        let bytes = bytes.as_bytes_with_nul();
        self.put_bytes(bytes)
    }

    fn put_bytes(&mut self, bytes: &[u8]) -> Result<i32, Failure> {
        let pointer: i32 = self.call("malloc", bytes.len() as i32)?;
        if pointer <= 0 {
            return Err(Failure::Execution);
        }
        self.memory
            .write(&mut self.store, pointer as usize, bytes)
            .map_err(|_| Failure::Execution)?;
        Ok(pointer)
    }

    fn evaluate(mut self, source: &str) -> Result<Value, Failure> {
        let runtime: i32 = self.call("New_QJS", (MAX_HEAP, MAX_STACK, 0, MAX_HEAP / 2))?;
        if runtime == 0 {
            return Err(Failure::Startup);
        }
        let context: i32 = self.call("QJS_GetContext", runtime)?;
        if context == 0 {
            return Err(Failure::Startup);
        }
        self.deadline = self.deadline.min(Instant::now() + MAX_TURN);
        let wrapper = format!(
            "(function(stringify,run){{const value=run({});if(value&&typeof value.then==='function')throw Error('async requires a service host');return stringify(value)}})(JSON.stringify,eval)",
            json!(source)
        );
        let script = self.put(&wrapper)?;
        let name = self.put("plugin.js")?;
        let options: i32 = self.call("QJS_CreateEvalOption", (script, 0, 0, name, 8))?;
        if options == 0 {
            return Err(Failure::Execution);
        }
        let value: i64 = self.call("QJS_Eval", (context, options))?;
        if self.call::<_, i32>("JS_HasException", context)? != 0 {
            return Err(Failure::Execution);
        }
        let packed: i32 = self.call("QJS_ToCString", (context, value))?;
        if packed <= 0 {
            return Err(Failure::Execution);
        }
        let mut pair = [0; 8];
        self.memory
            .read(&self.store, packed as usize, &mut pair)
            .map_err(|_| Failure::Execution)?;
        let bits = u64::from_le_bytes(pair);
        let len = bits as u32 as usize;
        let address = (bits >> 32) as usize;
        if !(1..=MAX_RESULT).contains(&len) {
            return Err(Failure::Result);
        }
        let bytes = self
            .memory
            .data(&self.store)
            .get(address..address + len)
            .ok_or(Failure::Execution)?;
        serde_json::from_slice(bytes).map_err(|_| Failure::Execution)
    }
}

pub fn execute(source: &str) -> Result<Value, Failure> {
    if source.is_empty() || source.len() > MAX_SOURCE || source.contains('\0') {
        return Err(Failure::Source);
    }
    ACTIVE
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_INSTANCES).then_some(n + 1)
        })
        .map_err(|_| Failure::Busy)?;
    let _slot = Slot;
    let start = Instant::now();
    let module = MODULE
        .get_or_init(compile)
        .as_ref()
        .map_err(|_| Failure::Startup)?;
    if start.elapsed() >= MAX_STARTUP {
        return Err(Failure::Startup);
    }
    Vm::new(module, Instant::now() + MAX_WALL)?.evaluate(source)
}

pub fn verify_isolation() -> bool {
    let format = r#"
        const values = { prefix: "", uppercase: true };
        const text = "Hello";
        if (text.length > 512) throw Error("invalid_argument");
        globalThis.logicOnly = 1;
        ({result: String(values.prefix) + (values.uppercase ? text.toUpperCase() : text)})
    "#;
    execute(format) == Ok(json!({"result":"HELLO"}))
        && execute(
            "[typeof logicOnly,typeof host,typeof fetch,typeof process,typeof require,typeof viewOnly].every(v=>v==='undefined')",
        ) == Ok(json!(true))
        && execute("'a'.repeat(16385)") == Err(Failure::Result)
        && execute("while (true) {}") == Err(Failure::Deadline)
        && execute(format) == Ok(json!({"result":"HELLO"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_isolates_recover() {
        assert_eq!(execute("1+1"), Ok(json!(2)));
        assert!(verify_isolation());
        for source in ["", "a\0b", &" ".repeat(MAX_SOURCE + 1)] {
            assert_eq!(execute(source), Err(Failure::Source));
        }
        assert_eq!(execute("'汉'.repeat(5462)"), Err(Failure::Result));
        assert!(execute("new ArrayBuffer(33554432); 'allocated'").is_err());
        assert!(execute("function recurse(){ return 1 + recurse() } recurse()").is_err());
        assert_eq!(execute("throw Error()"), Err(Failure::Execution));
        assert_eq!(execute("Promise.resolve(1)"), Err(Failure::Execution));
    }
}
