use reeflat_contract::{broker::*, ordered_id, schema::*, wire::*};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

fn definition(id: &str) -> Definition {
    Definition {
        descriptor: Descriptor {
            operation_id: id.into(),
            domain_operation_key: "read".into(),
            ..Default::default()
        },
        call: Arc::new(|_, _| CallEffect::default()),
    }
}
fn allow(directory: &Directory) -> Broker {
    directory.bind(None, Some(Arc::new(|_| true)))
}
fn call_code(b: &Broker, ctx: &Context, id: &str) -> String {
    error_code(b.invoke(ctx, id, None).error.as_ref()).into()
}
#[test]
fn batches_are_atomic_and_live() {
    let directory = Directory::default();
    let broker = allow(&directory);
    let ctx = Context::default();
    let batch = |n| {
        (0..n)
            .map(|i| definition(&format!("sample.op{i}")))
            .collect()
    };
    for n in [0, 129] {
        assert_eq!(
            directory.register(batch(n), None).err().unwrap().code(),
            INVALID
        )
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let registration = directory
        .register(
            batch(128),
            Some(Arc::new(move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })),
        )
        .unwrap();
    let discover = broker.discover(&ctx);
    assert_eq!(discover.len(), 128);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(
        discover
            .windows(2)
            .all(|pair| pair[0].operation_id < pair[1].operation_id)
    );
    for invalid in ["sample.op1", "more", "x//y", "bad."] {
        assert_eq!(
            directory
                .register(vec![definition("more"), definition(invalid)], None)
                .err()
                .unwrap()
                .code(),
            "conflict"
        );
        assert_eq!(call_code(&broker, &ctx, "more"), "capability_unavailable");
    }
    registration.close();
    let _new = directory.register(batch(1), None).unwrap();
    registration.close();
    assert_eq!(broker.discover(&ctx).len(), 1);
    assert_eq!(
        call_code(&directory.bind(None, None), &ctx, "sample.op0"),
        "forbidden"
    );
}

#[test]
fn availability_authorization_and_forwarded_writes() {
    let ctx = Context::default();
    let directory = Directory::default();
    let available = Arc::new(AtomicBool::new(true));
    let permitted = Arc::new(AtomicBool::new(true));
    let flag = permitted.clone();
    let broker = directory.bind(None, Some(Arc::new(move |_| flag.load(Ordering::Acquire))));
    let mut op = definition("p/op");
    let flag = available.clone();
    op.descriptor.available = Some(Arc::new(move |_| flag.load(Ordering::Acquire)));
    op.descriptor.provider = "p".into();
    op.descriptor.api_contract_key = "a".into();
    op.descriptor.transports = vec!["http".into()];
    op.call = Arc::new(|_, _| CallEffect {
        may_write: true,
        current: Some(Arc::new(|_| Err(Failure::Cancelled))),
        ..CallEffect::result(&"hidden")
    });
    directory.register(vec![op], None).unwrap();
    assert_eq!(broker.discover(&ctx).len(), 1);
    available.store(false, Ordering::Release);
    assert_eq!(call_code(&broker, &ctx, "p/op"), "capability_unavailable");
    available.store(true, Ordering::Release);
    permitted.store(false, Ordering::Release);
    assert_eq!(call_code(&broker, &ctx, "p/op"), "forbidden");
    permitted.store(true, Ordering::Release);
    let mut transport = Context::default();
    transport.transport = "mcp".into();
    assert_eq!(call_code(&broker, &transport, "p/op"), "forbidden");
    transport.transport = "http".into();
    let effect = broker.invoke(&transport, "p/op", None);
    assert!(effect.value.is_none());
    assert_eq!(effect.error.unwrap().code(), "unknown");
    let ctx = ctx
        .with_current(Arc::new(|_| Err(Failure::Storage("forbidden"))))
        .with_current(Arc::new(|_| Err(Failure::Storage("unknown"))));
    assert_eq!(ctx.check_system_dispatch().unwrap_err().code(), "unknown");
    assert!(broker.discover(&ctx).is_empty());
}

#[test]
fn registration_can_close_during_callback() {
    let directory = Directory::default();
    let broker = allow(&directory);
    let ctx = Context::default();
    let (started, wait) = std::sync::mpsc::channel();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let resume = barrier.clone();
    let mut op = definition("slow");
    op.call = Arc::new(move |ctx, input| {
        assert_eq!(
            ctx.system_invocation().unwrap(),
            ctx.system_invocation().unwrap()
        );
        assert_eq!(input.unwrap().get(), r#"{ "amount":1.0, "a":-0 }"#);
        started.send(()).unwrap();
        resume.wait();
        CallEffect::result(&"not returned")
    });
    let registration = directory.register(vec![op], None).unwrap();
    let running = std::thread::spawn(move || {
        broker.handle_frame(
            &ctx,
            br#"{"format":1,"id":"a","operationId":"slow","input":{ "amount":1.0, "a":-0 }}"#,
        )
    });
    wait.recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    registration.close();
    barrier.wait();
    let result = running.join().unwrap();
    assert_eq!(result.code, "forbidden");
    assert!(result.result.is_none());
}
struct ReadSession;
impl Session for ReadSession {
    fn current(&self) -> Result<(), Failure> {
        Ok(())
    }
    fn can_read(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool {
        false
    }
    fn configuration_allowed(&self) -> bool {
        false
    }
    fn jobs_allowed(&self) -> bool {
        false
    }
}
struct Block;
impl UpdateGate for Block {
    fn enter(&self, _: &Context, interruptible: bool) -> Option<(Context, Box<dyn Send>)> {
        assert!(interruptible);
        None
    }
}
#[test]
fn search_view_and_gate() {
    let mut directory = Directory::default();
    let mut write = definition("change");
    write.descriptor.domain_operation_key = "write".into();
    directory
        .register(
            vec![
                definition("data.get"),
                definition("config.read"),
                definition("other"),
                write,
            ],
            None,
        )
        .unwrap();
    let broker = directory.bind(Some(Arc::new(ReadSession)), Some(Arc::new(|_| true)));
    let ctx = Context::default().with_search_query("records", "article");
    let read = |k: &str| {
        broker.handle_frame(
            &ctx,
            &serde_json::to_vec(
                &json!({"format":1,"id":"r","operationId":"data.get","input":{"typeKey":k}}),
            )
            .unwrap(),
        )
    };
    assert_eq!(read("other").code, "forbidden");
    assert!(read("article").ok);
    let view = Context::default().with_view_query();
    assert_eq!(broker.discover(&view).len(), 1);
    for denied in ["other", "change", "config.read"] {
        assert_eq!(call_code(&broker, &view, denied), "forbidden")
    }
    directory.update_gate = Some(Arc::new(Block));
    assert_eq!(
        call_code(&allow(&directory), &ctx, "platform.events.next"),
        "conflict"
    );
    let calls = SearchCalls::default();
    let packet = || {
        serde_json::to_vec(
            &json!({"operationId":"platform.search.query","id":ordered_id().unwrap(),"format":1}),
        )
        .unwrap()
    };
    let mut pending: Vec<_> = (0..32)
        .map(|_| calls.begin(&ctx, &packet()).unwrap())
        .collect();
    assert!(calls.begin(&ctx, &packet()).is_err());
    pending.pop();
    assert!(calls.begin(&ctx, &packet()).is_ok());
    ctx.cancel();
    assert!(pending.iter().all(|p| p.context.cancelled()));
}

#[test]
fn typed_failures_and_strict_request() {
    let api = |code: &str, unknown| Failure::Api {
        code: code.into(),
        status: 401,
        unknown,
    };
    assert_eq!(api("unlisted", false).code(), "authentication_required");
    assert_eq!(api("invalid_email", false).code(), "invalid_email");
    assert_eq!(api("invalid_email", true).code(), "unknown");
    assert_eq!(Failure::DeviceLimit.code(), "device_limit_reached");
    assert_eq!(error_code(None), "");
    let request: Request =
        decode(br#"{"format":1,"id":"b","ID":"a","operationId":"p/action","input":null}"#).unwrap();
    assert_eq!(request.id, "a");
    assert_eq!(request.input.unwrap().get(), "null");
    assert!(decode::<Request>(br#"{"bogus":1}"#).is_err());
    for (limit, control) in [(FRAME, false), (PACKAGE, true)] {
        let mut bytes = b"{}".to_vec();
        let parse = |bytes: &[u8]| {
            if control {
                decode_package_control::<Value>(bytes)
            } else {
                decode::<Value>(bytes)
            }
        };
        bytes.resize(limit, b' ');
        assert!(parse(&bytes).is_ok());
        bytes.push(b' ');
        assert!(parse(&bytes).is_err());
    }
}

#[test]
fn wire_layers_preserve_input_and_marshal_results() {
    let input = br#"{ "q":"a \" b", "z":1.0, "a":-0 }"#;
    let raw: &serde_json::value::RawValue = serde_json::from_slice(input).unwrap();
    let effect = CallEffect::result(&(raw, 1.0_f64));
    assert_eq!(raw.get().as_bytes(), input);
    assert_eq!(
        effect.value.unwrap().get(),
        r#"[{"q":"a \" b","z":1.0,"a":-0},1]"#
    );
    let schema = OperationSchema::from_source(br#"{"type":"number","minimum":-0}"#).unwrap();
    assert_eq!(
        to_json(&schema).unwrap(),
        br#"{"minimum":0,"type":"number"}"#
    );
    let desktop = EnvironmentSupport::decode(&json!({"frontends":["desktop"]})).unwrap();
    let mobile = EnvironmentSupport::decode(&json!({"frontends":["mobile"]})).unwrap();
    let any = EnvironmentSupport::default();
    assert!(!mobile.preserves(&any, &desktop, &any));
    assert!(any.preserves(&any, &desktop, &any));
}

#[test]
fn schema_narrowing_limits_and_agent() {
    let parse = OperationSchema::decode;
    let object = |field: Value| json!({"type":"object","properties":{"requestId":{"type":"string"},"key":field},"required":["requestId"],"additionalProperties":false});
    let parent = object(json!({"type":"string","minLength":1}));
    let input = parse(&parent).unwrap();
    let child = parse(&object(json!({"enum":["a","b"]}))).unwrap();
    assert!(input.includes(&child) && !child.includes(&input));
    assert!(child.matches_agent_receipt(&input));
    let policy = json!({"safety":"high-impact","outcome":"query","allocate":["key"],"preserveRequestId":true});
    assert!(AgentOperationPolicy::decode(&policy, &input).is_some());
    let mut invalid = policy.clone();
    invalid["allocate"] = json!(["requestId"]);
    assert!(AgentOperationPolicy::decode(&invalid, &input).is_none());
    let mut union = parent.clone();
    union["oneOf"] =
        json!([{"properties":{"key":{"enum":["a"]}}},{"properties":{"key":{"enum":["b"]}}}]);
    assert!(
        parse(&union)
            .unwrap()
            .accepts(&json!({"requestId":"x","key":"a"}))
    );
    union["oneOf"][0]["properties"]["key"] = json!({"type":"string"});
    assert!(parse(&union).is_err());
    let mut depth = json!({});
    for n in 1..=9 {
        depth = json!({"type":"array","items":depth});
        assert_eq!(parse(&depth).is_ok(), n <= 8)
    }
    for invalid in [
        json!({"type":"string","maxLength":65537}),
        json!({"enum":["x".repeat(8192)]}),
        json!({"type":"integer","enum":[1.5]}),
        json!({"oneOf":[{}]}),
        json!({"type":"object","required":[],"properties":{("🌊".repeat(65)):{}},"additionalProperties":false}),
    ] {
        assert!(parse(&invalid).is_err())
    }
    let leaf = json!({"oneOf":vec![json!({});8]});
    let middle = json!({"oneOf":vec![leaf;8]});
    assert!(parse(&json!({"oneOf":vec![middle;4]})).is_err());
    assert!(ordered_object(&[("z", Value::Null), ("a", Value::Null)]).is_err());
    for depth in [128, 129] {
        let source = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(canonical_source(source.as_bytes()).is_ok(), depth == 128);
    }
}
