use reeflat_contract::{
    broker::*,
    foundation::{Cell, Patch},
    identity::is_id,
    schema::OperationSchema,
    wire::*,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn bind() -> Broker {
    let directory = Directory::default();
    let current = Arc::new(AtomicBool::new(true));
    for name in [
        "sample.read",
        "sample.write",
        "sample.forward",
        "sample.receipt",
        "platform.search.query",
    ] {
        let check = current.clone();
        let revoke = current.clone();
        let descriptor = Descriptor {
            operation_id: name.into(),
            domain_operation_key: if name == "sample.write" {
                "write"
            } else {
                "read"
            }
            .into(),
            ..Descriptor::default()
        };
        let call: Call = Arc::new(move |ctx, raw| {
            if name == "sample.receipt" {
                ctx.add_system_receipt(SystemReceipt {
                    installation_id: "018bcfe5-6800-7000-8000-000000000003".into(),
                    request_id: "018bcfe5-6800-7000-8000-000000000004".into(),
                });
                return CallEffect::result(&ctx.request_frame_id());
            }
            if raw.is_some_and(|raw| raw.get().contains("revoke")) {
                revoke.store(false, Ordering::Release)
            }
            CallEffect {
                may_write: name == "sample.forward",
                ..CallEffect::result(&"ok")
            }
        });
        directory
            .register(
                vec![Definition { descriptor, call }],
                Some(Arc::new(move |_| {
                    check
                        .load(Ordering::Acquire)
                        .then_some(())
                        .ok_or(Failure::Storage("forbidden"))
                })),
            )
            .unwrap();
    }
    directory.bind(
        None,
        Some(Arc::new(|d| {
            d.operation_id.starts_with("sample.") || d.operation_id == "platform.search.query"
        })),
    )
}
fn result<T>(value: Checked<T>) -> &'static str {
    value.err().unwrap_or("")
}
fn vector(group: &str, input: &Value) -> Value {
    let raw = input.as_str().unwrap_or_default();
    let bytes = raw.as_bytes();
    match group {
        "canonical" => match canonical_source(bytes) {
            Ok(encoded) => json!([
                String::from_utf8(encoded).unwrap(),
                canonical_digest(bytes).unwrap()
            ]),
            Err(error) => json!(error),
        },
        "decode" => json!(result(decode::<Value>(bytes))),
        "budget" => {
            let n = input.as_u64().unwrap() as usize;
            let contents = if n > 100 {
                format!("[{}0]", "0,".repeat(n - 3))
            } else {
                format!("{}0{}", "[".repeat(n), "]".repeat(n))
            };
            let source = format!(r#"{{"n":{contents}}}"#);
            json!([
                result(decode::<Value>(source.as_bytes())),
                result(decode_control_metadata::<Value>(source.as_bytes()))
            ])
        }
        "schema" => {
            let parse = |n: usize| serde_json::from_str(input[n].as_str().unwrap()).unwrap();
            match OperationSchema::decode(&parse(0)) {
                Ok(schema) => {
                    let (field, rule) = schema.input_violation(&parse(1)).unwrap_or_default();
                    json!([std::str::from_utf8(schema.source()).unwrap(), field, rule])
                }
                Err(error) => json!(error),
            }
        }
        "id" => json!(is_id(raw)),
        "cell" => {
            let cell: Cell = serde_json::from_slice(bytes).unwrap();
            assert_eq!(to_json(&cell).unwrap(), bytes);
            json!(result(cell.validate()))
        }
        "patch" => {
            let patch: Patch = serde_json::from_slice(bytes).unwrap();
            json!(String::from_utf8(patch.signing_bytes().unwrap()).unwrap())
        }
        "frame" | "frame-limit" => {
            let mut ctx = Context::default();
            let mut packet = bytes.to_vec();
            if group == "frame" {
                ctx.transport = "http".into()
            } else {
                packet = format!(
                    r#"{{"format":1,"id":"a","operationId":{},"input":{{}}}}"#,
                    input[0]
                )
                .into_bytes();
                packet.resize(input[1].as_u64().unwrap() as usize, b' ');
            }
            json!(String::from_utf8(to_json(&bind().handle_frame(&ctx, &packet)).unwrap()).unwrap())
        }
        "error" => json!(Failure::Cause(raw.into()).code()),
        "api" => json!(
            Failure::Api {
                code: raw.into(),
                status: 0,
                unknown: false
            }
            .code()
        ),
        "descriptor" => {
            use reeflat_contract::schema::{AgentOperationPolicy, EnvironmentSupport};
            let descriptor = Descriptor {
                watchable: true,
                available: Some(Arc::new(|_| true)),
                workbench_collection: None,
                environments: EnvironmentSupport::decode(
                    &json!({"backends":["android"],"frontends":["mobile"],"capabilities":["a.b"]}),
                ),
                operation_id: "p/run".into(),
                domain_operation_key: "read".into(),
                provider: "p".into(),
                operation_key: "run".into(),
                api_contract_key: "a.b".into(),
                input_schema: Some(
                    serde_json::value::to_raw_value(&json!({"type":"string"})).unwrap(),
                ),
                output_schema: Some(serde_json::value::to_raw_value(&json!({})).unwrap()),
                transports: vec!["http".into(), "mcp".into()],
                description: "<&>".into(),
                agent: AgentOperationPolicy::decode(
                    &json!({"safety":"routine","useResult":true,"staging":true}),
                    &OperationSchema::decode(&json!({})).unwrap(),
                ),
            };
            json!(String::from_utf8(to_json(&descriptor).unwrap()).unwrap())
        }
        "response" => {
            let response = Response {
                id: "x".into(),
                ok: true,
                result: CallEffect::result(&"ok").value,
                saved_at: "2026-12-19T00:00:00.000Z".into(),
                space_id: "018bcfe5-6800-7000-8000-000000000001".into(),
                system_delivery: "pending".into(),
                system_receipts: vec![SystemReceipt {
                    installation_id: "018bcfe5-6800-7000-8000-000000000003".into(),
                    request_id: "018bcfe5-6800-7000-8000-000000000004".into(),
                }],
                ..Response::default()
            };
            json!(String::from_utf8(to_json(&response).unwrap()).unwrap())
        }
        "cancel" => {
            let ctx = Context::default();
            let calls = SearchCalls::default();
            let active = calls.begin(&ctx, bytes).unwrap();
            let id = active.id.clone();
            let duplicate = calls.begin(&ctx, bytes).is_err();
            let cancel = calls.cancel(&id);
            let reply = to_json(&bind().handle_frame(&active.context, bytes)).unwrap();
            drop(active);
            json!([
                id,
                duplicate,
                cancel,
                String::from_utf8(reply).unwrap(),
                calls.cancel(&id)
            ])
        }
        "utc" => match parse_utc_time(raw) {
            Ok(micros) => json!(micros),
            Err(code) => json!(code),
        },
        "normalize" => json!(String::from_utf8(normalize_json(bytes).unwrap()).unwrap()),
        _ => panic!("{group}"),
    }
}
#[test]
fn original_bytes() {
    let lines = include_str!("original.jsonl").lines();
    assert_eq!(lines.clone().count(), 197);
    for (index, line) in lines.enumerate() {
        let (group, input, expected): (String, Value, Value) = serde_json::from_str(line).unwrap();
        if matches!(group.as_str(), "account" | "storage" | "contract") {
            let (_, code, _): (&str, &str, &str) = serde_json::from_str(line).unwrap();
            let failure = match group.as_str() {
                "account" => Failure::Account(code),
                "storage" => Failure::Storage(code),
                _ => Failure::Contract(code),
            };
            assert_eq!(failure.code(), expected);
            continue;
        }
        assert_eq!(
            vector(&group, &input),
            expected,
            "line {} {group} {input}",
            index + 1
        );
    }
}
