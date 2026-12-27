use super::*;
use std::sync::{Mutex, atomic::AtomicBool};
const ENVELOPE: usize = MAX_RESULT * 18 + 4096;
static CALLS: AtomicUsize = AtomicUsize::new(0);
struct Permit<'a>(&'a AtomicUsize);
impl<'a> Permit<'a> {
    fn take(counter: &'a AtomicUsize) -> Result<Self, Failure> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 8).then_some(n + 1)
            })
            .map_err(|_| Failure::Busy)?;
        Ok(Self(counter))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct Reply {
    pub envelope: Value,
    pub may_write: bool,
}
#[derive(Debug, PartialEq)]
pub enum Rejection {
    Fault(Failure),
    Code(String),
    Unknown,
}
impl From<Failure> for Rejection {
    fn from(f: Failure) -> Self {
        Self::Fault(f)
    }
}
struct InstanceState {
    vm: Vm,
    context: i32,
    controller: i64,
    stage: &'static str,
    sequence: u32,
    _slot: Slot,
}
struct ServiceState {
    instance: Option<InstanceState>,
    retry: Instant,
    failures: u32,
}
impl ServiceState {
    fn discard(&mut self) {
        self.instance.take();
        if self.failures > 0 {
            self.retry = Instant::now() + Duration::from_millis(125 << self.failures.min(7));
        }
        self.failures = self.failures.saturating_add(1);
    }
}
pub struct Service {
    state: Mutex<ServiceState>,
    reload: Box<dyn Fn() -> Outcome<InstanceState> + Send + Sync>,
    closed: AtomicBool,
    queued: AtomicUsize,
}
type Outcome<T> = Result<T, Failure>;
impl InstanceState {
    fn release(&mut self, value: i64) -> Outcome<()> {
        self.vm.call("QJS_FreeValue", (self.context, value))
    }
    fn free(&mut self, p: i32) -> Outcome<()> {
        self.vm.call("free", p)
    }
    fn checked(&mut self, value: i64) -> Outcome<i64> {
        if self.vm.call::<_, i32>("JS_HasException", self.context)? != 0 {
            Err(Failure::Execution)
        } else {
            Ok(value)
        }
    }
    fn eval(&mut self, source: &str) -> Outcome<i64> {
        self.evaluate(source, None)
    }
    fn evaluate(&mut self, source: &str, image: Option<&[u8]>) -> Outcome<i64> {
        let (script, code, size) = match image {
            Some(bytes) => (0, self.vm.put_bytes(bytes)?, bytes.len() as i32),
            None => (self.vm.put(source)?, 0, 0),
        };
        let name = self.vm.put("plugin.js")?;
        let options: i32 = self
            .vm
            .call("QJS_CreateEvalOption", (script, code, size, name, 8))?;
        if options == 0 {
            return Err(Failure::Execution);
        }
        let result: i64 = self.vm.call("QJS_Eval", (self.context, options))?;
        for pointer in [script, code, name, options] {
            if pointer != 0 {
                self.free(pointer)?;
            }
        }
        self.checked(result)
    }
    fn method(&mut self, name: &str, args: &[Value]) -> Outcome<i64> {
        let key = self.vm.put(name)?;
        let function: i64 = self
            .vm
            .call("JS_GetPropertyStr", (self.context, self.controller, key))?;
        self.free(key)?;
        let mut values = vec![];
        for arg in args {
            let encoded = self.vm.put(&arg.to_string())?;
            let value: i64 = self.vm.call("QJS_ParseJSON", (self.context, encoded))?;
            self.free(encoded)?;
            values.push(self.checked(value)?)
        }
        let argv: i32 = if values.is_empty() {
            0
        } else {
            self.vm.call("malloc", (values.len() * 8) as i32)?
        };
        if !values.is_empty() && argv <= 0 {
            return Err(Failure::Execution);
        }
        for (i, value) in values.iter().enumerate() {
            self.vm
                .memory
                .write(
                    &mut self.vm.store,
                    argv as usize + i * 8,
                    &value.to_le_bytes(),
                )
                .map_err(|_| Failure::Execution)?;
        }
        let result = self.vm.call(
            "QJS_Call",
            (
                self.context,
                function,
                self.controller,
                values.len() as i32,
                i64::from(argv),
            ),
        )?;
        if argv != 0 {
            self.free(argv)?
        }
        self.release(function)?;
        for value in values {
            self.release(value)?
        }
        self.checked(result)
    }
    fn run(&mut self, name: &str, args: &[Value]) -> Outcome<()> {
        let value = self.method(name, args)?;
        self.release(value)
    }
    fn poll(&mut self) -> Outcome<Value> {
        let jobs = self.eval("true")?;
        self.release(jobs)?;
        let value = self.method("poll", &[])?;
        let pair: i32 = self.vm.call("QJS_ToCString", (self.context, value))?;
        if pair <= 0 {
            return Err(Failure::Execution);
        }
        let mut bytes = [0; 8];
        self.vm
            .memory
            .read(&self.vm.store, pair as usize, &mut bytes)
            .map_err(|_| Failure::Execution)?;
        let raw = u64::from_le_bytes(bytes);
        let len = raw as u32 as usize;
        let offset = (raw >> 32) as usize;
        if !(1..=ENVELOPE).contains(&len) {
            return Err(Failure::Result);
        }
        let source = self
            .vm
            .memory
            .data(&self.vm.store)
            .get(offset..offset + len)
            .ok_or(Failure::Execution)?;
        let result = serde_json::from_slice(source).map_err(|_| Failure::Result)?;
        self.vm
            .call::<_, ()>("JS_FreeCString", (self.context, offset as i32))?;
        self.free(pair)?;
        self.release(value)?;
        Ok(result)
    }
    fn dispatch(
        &mut self,
        mode: &str,
        key: &str,
        input: &str,
        mut host: impl FnMut(&str, &str) -> Reply,
        written: &mut bool,
        closed: &AtomicBool,
    ) -> Result<Value, Rejection> {
        let clock = interaction::Invocation::start(Instant::now() + Duration::from_secs(5));
        let mut sequence = 0;
        let mut unknown = false;
        self.vm.deadline = Instant::now() + MAX_TURN;
        self.stage = "start";
        self.sequence = 0;
        self.run("start", &[json!(key), json!(input), json!(mode)])?;
        loop {
            if closed.load(Ordering::Acquire) || Instant::now() >= clock.deadline() {
                return Err(Failure::Deadline.into());
            }
            self.stage = "poll";
            let snapshot = self.poll()?;
            self.stage = "validate";
            let requests = snapshot["requests"].as_array().ok_or(Failure::Execution)?;
            if requests.len() > 8 || snapshot["pending"] != requests.len() {
                return Err(Failure::Execution.into());
            }
            let completed = &snapshot["completed"];
            if !completed.is_null() {
                if !requests.is_empty() {
                    return Err(Failure::Execution.into());
                }
                if unknown {
                    return Err(Rejection::Unknown);
                }
                if let Some(code) = completed["code"].as_str() {
                    if code == "execution_failed" {
                        return Err(Failure::Execution.into());
                    }
                    return Err(Rejection::Code(code.into()));
                }
                let result = completed["result"]
                    .as_str()
                    .filter(|s| s.len() <= MAX_RESULT)
                    .ok_or(Failure::Result)?;
                return serde_json::from_str(result).map_err(|_| Failure::Result.into());
            }
            if requests.is_empty() {
                return Err(Failure::Execution.into());
            }
            for r in requests {
                sequence += 1;
                self.sequence = sequence;
                if r["id"] != sequence
                    || sequence > 4096
                    || !r["method"].is_string()
                    || !r["input"].as_str().is_some_and(|s| {
                        s.len() <= MAX_RESULT && serde_json::from_str::<Value>(s).is_ok()
                    })
                {
                    return Err(Failure::Execution.into());
                }
            }
            for request in requests {
                let start = Instant::now();
                if closed.load(Ordering::Acquire) || start >= clock.deadline() {
                    return Err(Failure::Deadline.into());
                }
                self.stage = "callback";
                let reply = if unknown {
                    json!({"code":"plugin_outcome_unknown"})
                } else if mode == "notice" {
                    json!({"code":"forbidden"})
                } else if let Ok(_slot) = Permit::take(&CALLS) {
                    let response = host(
                        request["method"].as_str().unwrap(),
                        request["input"].as_str().unwrap(),
                    );
                    *written |= response.may_write;
                    response.envelope
                } else {
                    json!({"code":"capability_unavailable"})
                };
                unknown |= reply["code"] == "plugin_outcome_unknown";
                let encoded = reply.to_string();
                if encoded.len() > ENVELOPE {
                    return Err(Failure::Result.into());
                }
                self.vm.deadline = (self.vm.deadline + start.elapsed()).min(clock.deadline());
                self.stage = "settle";
                self.run("settle", &[request["id"].clone(), json!(encoded)])?;
            }
        }
    }
}
impl Service {
    pub fn new(declaration: &Value, source: &str) -> Outcome<Self> {
        Self::load(declaration, source, None)
    }
    pub fn bundled(declaration: &Value, key: &str, source: &str) -> Outcome<Self> {
        let service = match key {
            "notes" => &NOTES,
            "tasks" => &TASKS,
            "accounting" => &ACCOUNTING,
            "calendar" => &CALENDAR,
            "capsules" => &CAPSULES,
            "journal" => &JOURNAL,
            "files" => &FILES,
            "launcher" => &LAUNCHER,
            "assistant" => &ASSISTANT,
            _ => return Err(Failure::Source),
        };
        Self::load(declaration, source, Some(service))
    }
    fn load(
        declaration: &Value,
        source: &str,
        builtin: Option<&'static bundled::Builtin>,
    ) -> Outcome<Self> {
        if source.is_empty() || source.len() > MAX_SOURCE || source.contains('\0') {
            return Err(Failure::Source);
        }
        let instance = Self::instantiate(declaration, source, builtin)?;
        let declaration = declaration.clone();
        let source = match builtin {
            Some(service) => std::borrow::Cow::Borrowed(service.source),
            None => std::borrow::Cow::Owned(source.to_owned()),
        };
        Ok(Self {
            state: Mutex::new(ServiceState {
                instance: Some(instance),
                retry: Instant::now(),
                failures: 0,
            }),
            reload: Box::new(move || Self::instantiate(&declaration, &source, builtin)),
            closed: AtomicBool::new(false),
            queued: AtomicUsize::new(0),
        })
    }
    fn instantiate(
        declaration: &Value,
        source: &str,
        builtin: Option<&bundled::Builtin>,
    ) -> Outcome<InstanceState> {
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_INSTANCES).then_some(n + 1)
            })
            .map_err(|_| Failure::Busy)?;
        let slot = Slot;
        let deadline = Instant::now() + MAX_STARTUP;
        let module = MODULE
            .get_or_init(compile)
            .as_ref()
            .map_err(|_| Failure::Startup)?;
        let mut vm = Vm::new(module, deadline)?;
        let runtime: i32 = vm.call("New_QJS", (MAX_HEAP, MAX_STACK, 0, MAX_HEAP / 2))?;
        if runtime == 0 {
            return Err(Failure::Startup);
        }
        let context: i32 = vm.call("QJS_GetContext", runtime)?;
        if context == 0 {
            return Err(Failure::Startup);
        }
        vm.deadline = deadline.min(Instant::now() + MAX_WALL);
        let mut state = InstanceState {
            vm,
            context,
            controller: 0,
            stage: "load",
            sequence: 0,
            _slot: slot,
        };
        state.controller =
            state.eval(&format!("({})({declaration})", include_str!("service.js")))?;
        let result = if let Some(service) = builtin {
            state.evaluate("", Some(&service.decode(source)?))?
        } else {
            state.eval(&format!("{source}\n;true"))?
        };
        state.release(result)?;
        state.run("seal", &[])?;
        Ok(state)
    }
    pub fn close(&self) {
        service_trace(json!({"event":"serviceClose","alreadyClosed":self.closed()}));
        self.closed.store(true, Ordering::Release);
        if let Ok(mut locked) = self.state.try_lock() {
            locked.instance.take();
        }
    }
    pub fn busy(&self) -> bool {
        self.queued.load(Ordering::Acquire) > 0
    }
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
    pub fn invoke(
        &self,
        mode: &str,
        key: &str,
        input: &Value,
        host: impl FnMut(&str, &str) -> Reply,
    ) -> Result<Value, Rejection> {
        self.invoke_scoped(mode, key, input, host, || {})
    }
    pub fn invoke_scoped(
        &self,
        mode: &str,
        key: &str,
        input: &Value,
        host: impl FnMut(&str, &str) -> Reply,
        reset: impl FnOnce(),
    ) -> Result<Value, Rejection> {
        let input = input.to_string();
        if input.len() > MAX_RESULT {
            return Err(Failure::Source.into());
        }
        let _permit = Permit::take(&self.queued)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut locked = loop {
            if self.closed() || Instant::now() >= deadline {
                return Err(Failure::Busy.into());
            }
            if let Ok(state) = self.state.try_lock() {
                break state;
            }
            std::thread::sleep(Duration::from_millis(1))
        };
        if self.closed() || Instant::now() < locked.retry {
            return Err(Failure::Busy.into());
        }
        if locked.instance.is_none() {
            match (self.reload)() {
                Ok(state) => locked.instance = Some(state),
                Err(failure) => {
                    locked.discard();
                    return Err(failure.into());
                }
            }
            if self.closed() {
                locked.instance.take();
                return Err(Failure::Busy.into());
            }
        }
        let started = Instant::now();
        let mut written = false;
        let mut result = locked.instance.as_mut().unwrap().dispatch(
            mode,
            key,
            &input,
            host,
            &mut written,
            &self.closed,
        );
        if let Err(Rejection::Fault(failure)) = &result
            && let Some(instance) = locked.instance.as_ref()
        {
            service_trace(json!({
                "event":"fault","mode":mode,"key":key,"stage":instance.stage,
                "fault":format!("{failure:?}"),"elapsedUs":started.elapsed().as_micros(),
                "sequence":instance.sequence,"mayWrite":written,"alreadyClosed":self.closed(),
                "vmDeadline":Instant::now() >= instance.vm.deadline,
                "linearBytes":instance.vm.memory.data(&instance.vm.store).len()
            }));
        }
        if matches!(result, Err(Rejection::Fault(_))) || self.closed() {
            locked.discard();
            reset();
            if result.is_ok() {
                result = Err(Failure::Execution.into())
            }
        } else {
            locked.failures = 0;
        }
        if written && result.is_err() {
            return Err(Rejection::Unknown);
        }
        result
    }
}
#[test]
fn trusted_selection_outlives_normal_wall() {
    let spec = json!({"operations":["choose"],"views":[],"intervals":[],"entitySources":[],"configuration":false});
    let service=Service::new(&spec,"reeflat.registerOperation('choose',async()=>await reeflat.selectResourceDirectory('root'));").unwrap();
    let result = service.invoke("operation", "choose", &json!({}), |method, _| {
        assert_eq!(method, "system.resources.select");
        wait_for_interaction(|_| std::thread::sleep(Duration::from_millis(5100))).unwrap();
        Reply {
            envelope: json!({"value":{"cancelled":true}}),
            may_write: false,
        }
    });
    assert_eq!(result.unwrap(), json!({"cancelled":true}));
}

#[test]
fn fault_discards_guest_not_the_binding_or_write_uncertainty() {
    let spec = json!({"operations":["write","read"],"views":[],"intervals":[],"entitySources":[],"configuration":false});
    let service = Service::new(
        &spec,
        "let n=0;reeflat.registerOperation('write',async()=>{n++;await reeflat.readConfiguration();throw Error('fault')});reeflat.registerOperation('read',()=>n);",
    ).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let mut writes = 0;
    let mut resets = 0;
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| {
            barrier.wait();
            service.invoke("operation", "read", &Value::Null, |_, _| unreachable!())
        });
        let fault = service.invoke_scoped(
            "operation",
            "write",
            &Value::Null,
            |_, _| {
                writes += 1;
                barrier.wait();
                let deadline = Instant::now() + Duration::from_secs(2);
                while service.queued.load(Ordering::Acquire) < 2 {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                Reply {
                    envelope: json!({"value":true}),
                    may_write: true,
                }
            },
            || resets += 1,
        );
        assert_eq!(fault, Err(Rejection::Unknown));
        assert_eq!(pending.join().unwrap(), Ok(json!(0)));
    });
    assert_eq!((writes, resets), (1, 1));
    assert!(!service.closed());
    for _ in 0..2 {
        assert!(matches!(
            service.invoke("operation", "missing", &Value::Null, |_, _| unreachable!()),
            Err(Rejection::Fault(Failure::Execution))
        ));
    }
    assert_eq!(
        service.invoke("operation", "read", &Value::Null, |_, _| unreachable!()),
        Err(Rejection::Fault(Failure::Busy))
    );
    service.close();
    assert!(service.closed());
}

#[test]
fn isolated_service_calls() {
    let spec = json!({"operations":["read"],"views":[],"intervals":[],"entitySources":[],"configuration":false});
    let make = || {
        Service::new(&spec,"let n=0;reeflat.registerOperation('read',async()=>[++n,await reeflat.readConfiguration()]);").unwrap()
    };
    let a = make();
    let b = make();
    let read = |s: &Service| {
        s.invoke("operation", "read", &Value::Null, |method, _| {
            assert_eq!(method, "config.read");
            Reply {
                envelope: json!({"value":"读"}),
                may_write: false,
            }
        })
    };
    assert_eq!(read(&a).unwrap(), json!([1, "读"]));
    assert_eq!(read(&a).unwrap(), json!([2, "读"]));
    assert_eq!(read(&b).unwrap(), json!([1, "读"]));
    a.close();
    assert!(read(&a).is_err());
}
