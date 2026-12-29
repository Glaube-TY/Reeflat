use super::*;
mod external;
use crate::public::{Public, document, failure, tool_result};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use reeflat_contract::broker::{Context, Descriptor};
use reeflat_core::workspace;
use serde_json::{Value, json};
use tower::ServiceExt;
#[cfg(windows)]
#[test]
fn provider_dpapi_reopen_and_integrity() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use workspace::Intent;
    let parent = tempfile::tempdir()?;
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let path = parent.path().join("space");
    let root = Root::open(&path, Intent::Create, Arc::new(WindowsCredentials))?;
    let identity = root.generation();
    let serve = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}", serve.local_addr()?);
    let secret = reeflat_contract::ordered_id().unwrap();
    let open = |root| {
        Host::new(
            Arc::new(root),
            Options {
                settings: settings.clone(),
                installation: reeflat_contract::ordered_id().unwrap(),
                backend: "windows".into(),
                frontend: "desktop".into(),
                capabilities: vec![],
                platform: None,
                force_safe: false,
            },
            vec![],
        )
    };
    let invoke = |host: &Host, op: &str, body: Value| {
        let input = serde_json::value::to_raw_value(&body).unwrap();
        let effect = host.api().invoke(&Context::default(), op, Some(&input));
        assert!(effect.error.is_none(), "{op}");
        serde_json::from_str::<Value>(effect.value.unwrap().get()).unwrap()
    };
    let provider = {
        let host = open(root)?;
        let row = invoke(
            &host,
            "platform.agent.models.save",
            json!({"name":"Example","baseUrl":base,"proxyMode":"direct","apiKey":secret}),
        );
        assert!(!row.to_string().contains(&secret));
        host.close();
        row["id"].as_str().unwrap().to_owned()
    };
    let scope = format!(
        "agent:{}:{}:model:{}",
        identity.core_id, identity.device_id, provider
    );
    let mut sealed = WindowsCredentials.protect(&scope, secret.as_bytes())?;
    assert!(
        WindowsCredentials
            .unprotect(&format!("{scope}-other"), &sealed)
            .is_err()
    );
    assert!(WindowsCredentials.unprotect(&scope, &sealed)? == secret.as_bytes());
    sealed[0] ^= 1;
    assert!(WindowsCredentials.unprotect(&scope, &sealed).is_err());
    let host = open(Root::open(
        &path,
        Intent::Resume {
            expected: &identity.space_id,
        },
        Arc::new(WindowsCredentials),
    )?)?;
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = serve.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(4)))
            .unwrap();
        let mut matched = false;
        for line in BufReader::new(&socket).lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("authorization")
            {
                matched = value.trim() == format!("Bearer {secret}");
            }
        }
        assert!(matched);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{{\"data\":[]}}"
        )
        .unwrap();
    });
    let response = invoke(
        &host,
        "platform.agent.models.refresh",
        json!({"id":provider,"revision":1}),
    );
    assert_eq!(response["revision"], 1);
    peer.join().unwrap();
    host.close();
    Ok(())
}

fn reference() -> Value {
    serde_json::from_str(include_str!("api.json")).unwrap()
}
#[test]
fn openapi_and_mcp_match_reference() {
    let ops = [
        Descriptor {
            operation_id: "system.status".into(),
            domain_operation_key: "read".into(),
            ..Default::default()
        },
        Descriptor {
            operation_id: "notes.notes.show".into(),
            domain_operation_key: "read".into(),
            operation_key: "show".into(),
            api_contract_key: "notes".into(),
            provider: "notes".into(),
            watchable: true,
            transports: vec!["http".into(), "mcp".into()],
            input_schema: Some(serde_json::value::to_raw_value(&json!({"type":"object"})).unwrap()),
            ..Default::default()
        },
    ];
    let fixture = reference();
    assert_eq!(json!(ops), fixture["ops"]);
    assert_eq!(document(&ops, "http://localhost"), fixture["openapi"]);
    let mut result = tool_result(failure("forbidden"));
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, result["structuredContent"]);
    result["content"][0]["text"] = fixture["mcp"]["content"][0]["text"].clone();
    assert_eq!(result, fixture["mcp"]);
}
#[tokio::test]
async fn cache_upgrade_requires_private_origin_no_credentials_and_a_provider() {
    let parent = tempfile::tempdir().unwrap();
    let base = parent.path();
    let secret = base.join("key");
    std::fs::write(&secret, [31; 32]).unwrap();
    let key = Arc::new(VolumeKey::read(&secret).unwrap());
    let root = Root::open(&base.join("workspace"), workspace::Intent::Create, key).unwrap();
    let settings = base.join("settings");
    std::fs::create_dir(&settings).unwrap();
    let host = open_host(Arc::new(root), &settings, "docker", "browser-desktop").unwrap();
    let routes = |origin: String| {
        Gateway {
            host: Some(host.clone()),
            hub: None,
            origin,
            bearer: "owner".into(),
            password: String::new(),
            api_enabled: true,
            hub_enabled: true,
        }
        .routes(Context::default())
    };
    let request = |authority: &str| {
        Request::post("/api/sync/cache")
            .header("host", authority)
            .header("connection", "Upgrade")
            .header("upgrade", "reeflat-cache-v1")
            .header("content-length", "0")
    };
    let authority = format!("{}:8787", std::net::Ipv4Addr::new(10, 0, 0, 7));
    let origin = format!("http://{authority}");
    let gateway = routes(origin.clone());
    let valid = || request(&authority);
    assert_eq!(
        gateway
            .clone()
            .oneshot(valid().body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status(),
        404
    );
    for endpoint in [
        "localhost",
        "127.0.0.1",
        "192.0.2.1",
        "example.invalid",
        "[::1]",
    ] {
        let response = routes(format!("http://{endpoint}"))
            .oneshot(request(endpoint).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    for invalid in [
        request("other.invalid"),
        valid().method("GET"),
        valid().uri("/api/sync/cache?mode=read"),
        valid().uri(format!("{origin}/api/sync/cache")),
        valid().header("origin", origin.as_str()),
        valid().header("authorization", "Bearer owner"),
        valid().header("cookie", "session=unused"),
        valid().header(crate::clients::HEADER, "client"),
        valid().header("proxy-authorization", "unused"),
        valid().header("transfer-encoding", "chunked"),
        valid().header("connection", "close"),
        valid().header("upgrade", "other"),
        valid().header("content-length", "1"),
    ] {
        let response = gateway
            .clone()
            .oneshot(invalid.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    assert_eq!(
        gateway
            .oneshot(valid().body(Body::from("extra")).unwrap())
            .await
            .unwrap()
            .status(),
        403
    );
    host.close();
}

async fn send(routes: &Router, path: &str, token: &str, input: Value) -> (u16, Value) {
    let builder = Request::builder()
        .uri(path)
        .header("host", "localhost")
        .header("authorization", format!("Bearer {token}"));
    let req = if input.is_null() {
        builder.body(Body::empty())
    } else {
        builder
            .method("POST")
            .header("content-type", "application/json")
            .body(Body::from(input.to_string()))
    }
    .unwrap();
    let response = routes.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}
#[tokio::test]
async fn same_principal_distinct_entries_and_revocation() {
    let parent = tempfile::tempdir().unwrap();
    let base = parent.path();
    let secret = base.join("key");
    std::fs::write(&secret, [31; 32]).unwrap();
    let key = Arc::new(VolumeKey::read(&secret).unwrap());
    let root = Root::open(&base.join("workspace"), workspace::Intent::Create, key).unwrap();
    let settings = base.join("settings");
    std::fs::create_dir(&settings).unwrap();
    let host = open_host(Arc::new(root), &settings, "docker", "browser-desktop").unwrap();
    #[cfg(windows)]
    {
        host.listener_config(std::net::Ipv4Addr::LOCALHOST).unwrap();
        assert!(
            host.listener_config(std::net::Ipv4Addr::UNSPECIFIED)
                .is_err()
        );
    }
    let stop = Context::default();
    let routes = Gateway {
        host: Some(host.clone()),
        hub: None,
        origin: "http://localhost".into(),
        bearer: "owner".into(),
        password: "fixture".into(),
        api_enabled: true,
        hub_enabled: false,
    }
    .routes(stop.clone());
    let api = host.api();
    let ctx = Context::default();
    assert_eq!(
        public::call(&api, &ctx, "system.status", &json!({}))["ok"],
        true
    );
    assert_eq!(
        public::call(&api, &ctx, "platform.local-api.read", &json!({}))["ok"],
        true
    );
    let (status, login) = send(
        &routes,
        "/api/auth/login",
        "",
        json!({"password":"fixture"}),
    )
    .await;
    assert_eq!(status, 200);
    let token = login["token"].as_str().unwrap();
    let client = |method: &str, token: &str, key: &str, agent: &str| {
        Request::builder()
            .method(method)
            .uri("/api/views/client")
            .header("host", "localhost")
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", agent)
            .header("x-reeflat-view-client", key)
            .body(Body::empty())
            .unwrap()
    };
    let run = |request| routes.clone().oneshot(request);
    assert_eq!(
        run(client("POST", token, "", "desktop"))
            .await
            .unwrap()
            .status(),
        403
    );
    let lease = run(client("POST", token, "", "mobile")).await.unwrap();
    let desktop = |method: &str, key: &str| {
        let mut request = client(method, token, key, "desktop");
        request
            .headers_mut()
            .insert("x-reeflat-view-mode", "desktop".parse().unwrap());
        request
    };
    let acquire = || run(desktop("POST", ""));
    let first = acquire().await.unwrap();
    let second = acquire().await.unwrap();
    assert_eq!(first.status(), 204);
    let first = first.headers()["x-reeflat-view-client"].to_str().unwrap();
    let second = second.headers()["x-reeflat-view-client"].to_str().unwrap();
    assert_ne!(first, second);
    let extension = async |route: &str, caller: &str, tab: &str, ticket: &str, payload: Value| {
        let response = run(Request::post(route)
            .header("host", "localhost")
            .header("origin", "http://localhost")
            .header("authorization", format!("Bearer {caller}"))
            .header("x-reeflat-view-client", tab)
            .header("x-reeflat-context", host.context())
            .header("x-reeflat-extension-ticket", ticket)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap())
        .await
        .unwrap();
        let code = response.status().as_u16();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap_or_default();
        (code, body)
    };
    let verify = "/api/auth/extensions";
    let broker = "/api/broker";
    let password = json!({"password":"fixture"});
    let read = json!({"format":1,"id":"trust","operationId":"platform.extensions.trust.status","input":{}});
    let (_, status) = extension(broker, token, first, "", read.clone()).await;
    assert_eq!(status["ok"], true, "{status}");
    let change = json!({"format":1,"id":"trust","operationId":"platform.extensions.trust.set","input":{"context":host.context(),"value":"trusted","state":status["result"]["state"]}});
    assert_ne!(
        extension(broker, token, first, "", change.clone()).await.1["ok"],
        true
    );
    assert_eq!(
        extension(verify, "owner", first, "", password.clone())
            .await
            .0,
        403
    );
    assert_eq!(
        extension(verify, token, "", "", password.clone()).await.0,
        403
    );
    assert_eq!(
        extension(verify, token, first, "", json!({"password":"wrong"}))
            .await
            .0,
        401
    );
    let (code, grant) = extension(verify, token, first, "", password).await;
    assert_eq!(code, 200);
    let ticket = grant["token"].as_str().unwrap();
    for (caller, tab) in [(token, second), ("owner", first), (token, "")] {
        assert_ne!(
            extension(broker, caller, tab, ticket, change.clone())
                .await
                .1["ok"],
            true
        );
    }
    assert_eq!(
        extension(broker, token, first, ticket, change).await.1["ok"],
        true
    );
    let snapshot = extension(broker, token, second, "", read).await.1;
    assert_eq!(snapshot["result"]["value"], "trusted");
    println!(
        "extension management password=verified missing=denied wrong=denied foreign_tab=denied external=denied"
    );
    let upload = |tab: &str, grant: &str, length: usize, stream: Body| {
        run(Request::post("/api/attachments/extension")
            .header("host", "localhost")
            .header("origin", "http://localhost")
            .header("authorization", format!("Bearer {token}"))
            .header("x-reeflat-view-client", tab)
            .header("x-reeflat-context", host.context())
            .header("x-reeflat-extension-ticket", grant)
            .header("content-type", "application/octet-stream")
            .header("content-length", length)
            .body(stream)
            .unwrap())
    };
    for (tab, grant) in [(first, ""), (second, ticket)] {
        let denied = upload(tab, grant, 2, Body::from("PK")).await.unwrap();
        assert_eq!(denied.status(), 403);
    }
    let chunks = tokio_stream::iter((0..65).map(|_| Ok::<_, std::io::Error>(vec![11u8; 1 << 17])));
    let selected = upload(first, ticket, 65 << 17, Body::from_stream(chunks))
        .await
        .unwrap();
    assert_eq!(selected.status(), 200);
    assert_eq!(selected.headers()["cache-control"], "no-store");
    let receipt: Value =
        serde_json::from_slice(&to_bytes(selected.into_body(), 512).await.unwrap()).unwrap();
    assert_eq!(receipt.as_object().unwrap().len(), 1);
    assert!(receipt["ticket"].as_str().is_some_and(|v| !v.is_empty()));
    let rejected = upload(first, ticket, 3, Body::from("PK")).await.unwrap();
    assert_eq!(rejected.status(), 422);
    let desktop_call = |key: &str, operation: &str| {
        let input = if matches!(
            operation,
            "platform.sync.maintenance.read" | "platform.sync.conflicts.list"
        ) {
            json!({"context":host.context()})
        } else {
            json!({})
        };
        run(Request::post("/api/broker")
            .header("host", "localhost")
            .header("user-agent", "desktop")
            .header("authorization", format!("Bearer {token}"))
            .header("x-reeflat-view-client", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"format":1,"id":"tab","operationId":operation,"input":input}).to_string(),
            ))
            .unwrap())
    };
    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    sender.try_send(Ok::<_, std::io::Error>("PK")).unwrap();
    let stream = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver));
    let (interrupted, ()) = tokio::join!(upload(first, ticket, 2, stream), async {
        drop(sender.reserve().await.unwrap());
        assert_eq!(run(desktop("DELETE", first)).await.unwrap().status(), 204);
        drop(sender);
    });
    assert_eq!(interrupted.unwrap().status(), 403);
    assert_eq!(
        desktop_call(first, "platform.workspaces.read")
            .await
            .unwrap()
            .status(),
        410
    );
    for (op, allowed) in [
        ("platform.workspaces.read", true),
        ("platform.local-api.read", false),
        ("platform.sync.conflicts.list", false),
        ("platform.sync.relay.read", false),
    ] {
        let response = desktop_call(second, op).await.unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
        if allowed {
            assert_eq!(body["result"]["panels"][0]["moduleKey"], "welcome");
        }
    }
    for (key, allowed) in [(second, true), ("", false)] {
        let response = desktop_call(key, "platform.sync.maintenance.read")
            .await
            .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
        if allowed {
            assert_eq!(body["result"]["role"], "none");
        }
    }
    assert_eq!(lease.status(), 204);
    let mobile = lease.headers()["x-reeflat-view-client"].to_str().unwrap();
    let sync_read = "platform.sync.status.read";
    let known_context = json!({"context":host.context()});
    for (caller, key, operation, input, allowed) in [
        (token, mobile, sync_read, known_context.clone(), true),
        (token, second, sync_read, known_context.clone(), false),
        (token, "", sync_read, known_context.clone(), false),
        ("owner", "", sync_read, known_context.clone(), false),
        (token, mobile, sync_read, json!({"context":"stale"}), false),
        (
            token,
            mobile,
            sync_read,
            json!({"context":host.context(),"diagnostics":true}),
            false,
        ),
        (
            token,
            mobile,
            "platform.sync.connection.resume",
            known_context,
            false,
        ),
    ] {
        let response = run(Request::post("/api/broker")
            .header("host", "localhost")
            .header("user-agent", "mobile")
            .header("authorization", format!("Bearer {caller}"))
            .header("x-reeflat-view-client", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"format":1,"id":"sync","operationId":operation,"input":input}).to_string(),
            ))
            .unwrap())
        .await
        .unwrap();
        if caller == "owner" {
            assert_eq!(response.status(), 404);
            continue;
        }
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
        if allowed {
            assert_eq!(
                body["result"],
                json!({"attention":false,"protocol":2,"received":0,"materialized":0,"pendingMaterialization":0,
                    "conflicts":0,"validationFailed":0,"pendingSend":0,"pendingReceive":0,"owners":[]})
            );
        }
    }

    for (caller, key, operation, input, allowed) in [
        (
            token,
            mobile,
            "platform.sync.conflicts.list",
            json!({"context":host.context()}),
            true,
        ),
        (
            token,
            mobile,
            "platform.sync.relay.read",
            json!({"context":host.context()}),
            false,
        ),
        (
            token,
            mobile,
            "platform.sync.conflicts.list",
            json!({"context":host.context(),"target":{}}),
            false,
        ),
        (
            token,
            mobile,
            "platform.sync.relay.read",
            json!({"context":"stale"}),
            false,
        ),
        (
            token,
            "",
            "platform.sync.relay.read",
            json!({"context":host.context()}),
            false,
        ),
        (
            token,
            mobile,
            "platform.sync.conflicts.version",
            json!({"context":host.context()}),
            false,
        ),
        (
            token,
            mobile,
            "platform.sync.relay.configure",
            json!({"context":host.context()}),
            false,
        ),
    ] {
        let response = run(Request::post("/api/broker")
            .header("host", "localhost")
            .header("user-agent", "mobile")
            .header("authorization", format!("Bearer {caller}"))
            .header("x-reeflat-view-client", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"format":1,"id":"sync-neighbor","operationId":operation,"input":input})
                    .to_string(),
            ))
            .unwrap())
        .await
        .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
        if allowed {
            assert!(body["result"].get("credentials").is_none());
        }
    }

    let workspace_pending = "platform.workspaces.pending";
    let safety_read = "platform.safety.read";
    for (caller, key, agent, operation, input, allowed) in [
        (
            token,
            second,
            "desktop",
            workspace_pending,
            json!({"context":host.context()}),
            true,
        ),
        (
            token,
            mobile,
            "mobile",
            workspace_pending,
            json!({"context":host.context()}),
            true,
        ),
        (
            token,
            "",
            "mobile",
            workspace_pending,
            json!({"context":host.context()}),
            false,
        ),
        (
            token,
            first,
            "desktop",
            workspace_pending,
            json!({"context":host.context()}),
            false,
        ),
        (
            token,
            mobile,
            "mobile",
            workspace_pending,
            json!({"context":"stale"}),
            false,
        ),
        (token, second, "desktop", safety_read, json!({}), true),
        (token, mobile, "mobile", safety_read, json!({}), true),
        (token, "", "mobile", safety_read, json!({}), false),
        ("owner", "", "desktop", safety_read, json!({}), false),
        (
            token,
            mobile,
            "mobile",
            safety_read,
            json!({"extra":true}),
            false,
        ),
        (
            token,
            second,
            "desktop",
            "platform.safety.startup",
            json!({"spaceContext":host.context(),"action":"safe"}),
            false,
        ),
    ] {
        let response = run(Request::post("/api/broker")
            .header("host", "localhost")
            .header("user-agent", agent)
            .header("authorization", format!("Bearer {caller}"))
            .header("x-reeflat-view-client", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"format":1,"id":"workspace-observation","operationId":operation,"input":input}).to_string(),
            ))
            .unwrap())
        .await
        .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap_or_default();
        assert_eq!(body["ok"] == true, allowed, "{operation}: {body}");
        if allowed && operation == workspace_pending {
            assert_eq!(body["result"], json!([]));
        }
        if allowed && operation == safety_read {
            assert_eq!(body["result"]["safeMode"], false);
            assert_eq!(body["result"]["stage"], "ready");
        }
    }

    let shared = |lease: &str, context: &str, operation: &str, input: Value| {
        run(Request::post("/api/broker")
        .header("host","localhost").header("user-agent","desktop")
        .header("authorization",format!("Bearer {token}"))
        .header("x-reeflat-view-client",lease).header("x-reeflat-context",context)
        .header("content-type","application/json")
        .body(Body::from(json!({"format":1,"id":"mobile","operationId":format!("platform.settings.shared.{operation}"),"input":input}).to_string())).unwrap())
    };
    let layout = json!({"schema":1,"icons":[],"cards":[],"tabs":[]});
    let read = json!({"key":"mobile-home","defaultValue":layout});
    assert_eq!(
        shared(second, "stale", "read", read.clone())
            .await
            .unwrap()
            .status(),
        409
    );
    let mut state = Value::Null;
    for (lease, key, allowed) in [
        (second, "mobile-home", true),
        (second, "other", false),
        ("", "mobile-home", false),
    ] {
        let response = shared(
            lease,
            host.context(),
            "read",
            json!({"key":key,"defaultValue":layout}),
        )
        .await
        .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
        if allowed {
            state = body["result"]["state"].clone();
        }
    }
    for (key, allowed) in [("other", false), ("mobile-home", true)] {
        let response=shared(second,host.context(),"change",json!({"key":key,"requestId":reeflat_contract::ordered_id().unwrap(),"state":state,"value":layout})).await.unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], allowed, "{body}");
    }
    let subscribe = |lease: &str| {
        run(Request::post("/api/broker")
        .header("host","localhost").header("user-agent","desktop")
        .header("authorization",format!("Bearer {token}"))
        .header("x-reeflat-view-client",lease)
        .header("content-type","application/json")
        .body(Body::from(json!({"format":1,"id":"watch","operationId":"platform.events.subscribe","input":{"operationId":"platform.events.entities","input":{}}}).to_string())).unwrap())
    };
    for _ in 0..8 {
        let response = subscribe(second).await.unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["ok"], true, "{body}");
    }
    assert_eq!(run(desktop("DELETE", second)).await.unwrap().status(), 204);
    let response = subscribe(lease.headers()["x-reeflat-view-client"].to_str().unwrap())
        .await
        .unwrap();
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(lease.status(), 204);
    let key = lease.headers()["x-reeflat-view-client"].to_str().unwrap();
    let broker = |token: &str| {
        Request::post("/api/broker")
            .header("host", "localhost")
            .header("user-agent", "mobile")
            .header("authorization", format!("Bearer {token}"))
            .header("x-reeflat-view-client", key)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"format":1,"id":"view","operationId":"system.status","input":{}}"#,
            ))
            .unwrap()
    };
    assert_eq!(run(broker(token)).await.unwrap().status(), 200);
    assert_eq!(run(broker("owner")).await.unwrap().status(), 403);
    assert_eq!(
        run(client("DELETE", token, key, "mobile"))
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(run(broker(token)).await.unwrap().status(), 410);
    for name in [
        "",
        "/swagger-ui-bundle.js",
        "/swagger-ui.css",
        "/bootstrap.js",
    ] {
        let doc = run(Request::get(format!("/api/docs{name}"))
            .header("host", "localhost")
            .body(Body::empty())
            .unwrap())
        .await
        .unwrap();
        assert_eq!(doc.status(), 200);
        assert_eq!(doc.headers()["cache-control"], "no-store");
        assert!(!to_bytes(doc.into_body(), 1 << 20).await.unwrap().is_empty());
    }
    let packet = |op: &str| json!({"format":1,"id":"probe","operationId":op,"input":{}});
    let rpc = |op: &str| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"reeflat_call","arguments":{"operationId":op,"input":{}}}});
    for (op, allowed) in [("system.status", true), ("platform.local-api.read", false)] {
        let (_, browser) = send(&routes, "/api/broker", token, packet(op)).await;
        assert_eq!(browser["ok"], allowed, "{browser}");
        let (_, http) = send(
            &routes,
            &format!("/api/operations/{op}"),
            "owner",
            json!({}),
        )
        .await;
        assert_eq!(http["ok"], allowed, "{http}");
        let (_, mcp) = send(&routes, "/mcp", "owner", rpc(op)).await;
        assert_eq!(mcp["result"]["structuredContent"]["ok"], allowed, "{mcp}");
        let (status, _) = send(
            &routes,
            "/api/agent",
            "rf_agent_fixture",
            json!({"action":"invoke","operationId":op,"input":{}}),
        )
        .await;
        assert_eq!(status, 401);
    }
    let (_, encoded) = send(
        &routes,
        "/api/operations/system%2Estatus",
        "owner",
        json!({}),
    )
    .await;
    assert_eq!(encoded["ok"], true);
    let (_, twice) = send(
        &routes,
        "/api/operations/system%252Estatus",
        "owner",
        json!({}),
    )
    .await;
    assert_eq!(twice["code"], "forbidden");
    let list = "platform.notifications.list";
    let (_, feed) = send(&routes, "/api/broker", token, packet(list)).await;
    assert_eq!(feed["ok"], true, "{feed}");
    assert_eq!(feed["result"]["items"], json!([]));
    let (_, denied) = send(
        &routes,
        "/api/operations/platform.notifications.list",
        "owner",
        json!({}),
    )
    .await;
    assert_eq!(denied["ok"], false);
    let (_, denied) = send(
        &routes,
        "/api/broker",
        token,
        packet("platform.notifications.configure"),
    )
    .await;
    assert_eq!(denied["ok"], false);
    let (_, spec) = send(&routes, "/api/openapi.json", "owner", Value::Null).await;
    assert!(
        spec["paths"]
            .get("/api/operations/platform.local-api.read")
            .is_none()
    );
    let (_, tools) = send(
        &routes,
        "/mcp",
        "owner",
        json!({"id":2,"jsonrpc":"2.0","method":"tools/list"}),
    )
    .await;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 2);
    let mut scoped = Context::default();
    scoped.transport = "mcp".into();
    assert!(
        Public {
            api: &api,
            ctx: &scoped,
            scope: "missing"
        }
        .operations()
        .is_empty()
    );
    let stream = || {
        Request::builder()
            .method("POST")
            .uri("/api/events")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", "Bearer owner")
    };
    let denied = routes
        .clone()
        .oneshot(
            stream()
                .header("last-event-id", "3")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(json!(denied.status().as_u16()), reference()["last"]);
    let mut streams = vec![];
    for _ in 0..8 {
        let reply = routes
            .clone()
            .oneshot(
                stream()
                    .body(Body::from(
                        r#"{"operationId":"platform.events.entities","input":{}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reply.status(), 200);
        streams.push(reply);
    }
    let overflow = routes
        .clone()
        .oneshot(stream().body(Body::from("{}")).unwrap())
        .await
        .unwrap();
    assert_eq!(json!(overflow.status().as_u16()), reference()["busy"]);
    drop(streams);
    assert_eq!(
        send(&routes, "/api/auth/logout", token, json!({})).await.0,
        204
    );
    assert_eq!(
        send(&routes, "/api/broker", token, packet("system.status"))
            .await
            .0,
        401
    );
    let login_and_extension_checks = 1 + 2;
    for _ in login_and_extension_checks..8 {
        assert_eq!(
            send(&routes, "/api/auth/login", "", json!({"password":"bad"}))
                .await
                .0,
            401
        )
    }
    assert_eq!(
        send(&routes, "/api/auth/login", "", json!({"password":"bad"}))
            .await
            .0,
        429
    );
    stop.cancel();
    assert_eq!(
        send(&routes, "/api/catalog", "owner", Value::Null).await.0,
        503
    );
    host.close();
}
