use super::*;
mod execution;
mod external;
mod history;
mod sessions;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};
pub(super) fn fixture(backend: &str) -> Result<(tempfile::TempDir, Arc<Host>)> {
    let (parent, _, root) = super::super::super::tests::create()?;
    let settings = parent.path().join("settings");
    fs::create_dir(&settings)?;
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: backend.into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )?;
    Ok((parent, host))
}
fn call(host: &Host, op: &str, input: Value) -> Result<Value> {
    let effect = host.api().invoke(
        &Context::default(),
        &format!("platform.agent.{op}"),
        Some(&raw(&input)?),
    );
    if let Some(ref failure) = effect.error {
        println!("{op} {}", failure.code());
    }
    unpack(effect)
}
fn send(stream: &mut std::net::TcpStream, body: &str) {
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap()
}
fn incoming(stream: &mut std::net::TcpStream, expected: &str) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut path = String::new();
    reader.read_line(&mut path).unwrap();
    let mut length = 0;
    let mut signed = false;
    loop {
        let mut row = String::new();
        assert!(reader.read_line(&mut row).unwrap() > 0);
        if row == "\r\n" {
            break;
        }
        let field = row.to_lowercase();
        if let Some(value) = field.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap()
        }
        if let Some((name, value)) = row.split_once(':')
            && name.eq_ignore_ascii_case("authorization")
        {
            signed = value.trim() == format!("Bearer {expected}");
        }
    }
    assert!(signed);
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).unwrap();
    (path, payload)
}
#[test]
fn provider_directory_and_ten_results() -> Result<()> {
    let (_parent, host) = fixture("windows")?;
    let directory = host
        .api()
        .discover(&Context::default())
        .into_iter()
        .filter(|d| {
            d.operation_id.starts_with("platform.agent.settings.")
                || d.operation_id.starts_with("platform.agent.models.")
        })
        .collect::<Vec<_>>();
    assert_eq!(directory.len(), 7);
    assert_eq!(
        directory
            .iter()
            .filter(|d| d.domain_operation_key == "read")
            .count(),
        3
    );
    println!("Provider descriptors {}", json!(directory));
    let server = TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}/v1", server.local_addr()?);
    let service = std::thread::spawn(move || {
        for index in 0..2 {
            let (mut socket, _) = server.accept().unwrap();
            let (path, payload) = incoming(&mut socket, &"界".repeat(6));
            if index == 0 {
                assert!(path.starts_with("GET /v1/models "));
                send(
                    &mut socket,
                    r#"{"data":[{"id":"other"},{"id":"gpt-6-sol","context_window":"10000","max_input_tokens":8192},{"id":"other"},{"id":"unused","output_modalities":["audio"]}]}"#,
                )
            } else {
                assert!(path.starts_with("POST /v1/chat/completions "));
                let input: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(input["model"], "gpt-6-sol");
                assert_eq!(input["messages"][0]["content"], "Reply with OK.");
                send(
                    &mut socket,
                    r#"{"id":"fixture","object":"chat.completion","choices":[{"message":{"role":"assistant","content":"OK"},"finish_reason":"stop","index":0}]}"#,
                )
            }
        }
    });
    let mut rows = vec![];
    let mut record = |op, input| -> Result<Value> {
        let reply = call(&host, op, input)?;
        rows.push(reply.clone());
        Ok(reply)
    };
    let context = record("settings.read", json!({}))?["context"]
        .as_str()
        .unwrap()
        .to_owned();
    let saved = record(
        "models.save",
        json!({"baseUrl":base,"name":"Fixture","proxyMode":"direct","modelId":"gpt-6-sol","apiKey":"界".repeat(6)}),
    )?;
    let provider = saved["id"].as_str().unwrap();
    assert_eq!(saved["keyMask"], "••••界界界界");
    let choices = record("models.refresh", json!({"id":provider,"revision":1}))?;
    assert_eq!(choices["models"].as_array().unwrap().len(), 2);
    let listed = record("models.list", json!({}))?;
    assert_eq!(listed[0]["models"].as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["models"][0]["contextWindow"], 8192);
    let next = record(
        "models.save",
        json!({"id":provider,"revision":1,"name":"Fixture","baseUrl":base,"choice":{"id":"gpt-6-sol","selected":true,"name":"  Demo   Name ","efforts":["low","xhigh","low","bogus"]}}),
    )?;
    assert_eq!(next["models"][0]["efforts"], json!(["low", "xhigh"]));
    assert_eq!(
        call(&host, "models.refresh", json!({"id":provider,"revision":1})),
        Err(CONFLICT)
    );
    record(
        "settings.write",
        json!({"context":context,"state":0,"enabled":true,"selection":{"providerId":provider,"modelId":"gpt-6-sol","reasoningEffort":"low"}}),
    )?;
    assert_eq!(
        call(
            &host,
            "settings.write",
            json!({"context":context,"state":0})
        ),
        Err(CONFLICT)
    );
    assert_eq!(record("models.test", json!({"id":provider}))?, true);
    service.join().unwrap();
    record("models.delete", json!({"id":provider,"revision":2}))?;
    let final_settings = record("settings.read", json!({}))?;
    assert_eq!(final_settings["state"], 2);
    assert_eq!(final_settings["modelId"], "");
    assert_eq!(record("models.list", json!({}))?, json!([]));
    let normalized = json!(rows)
        .to_string()
        .replace(&context, "CONTEXT")
        .replace(provider, "PROVIDER")
        .replace(&base, "ENDPOINT");
    assert!(!normalized.contains(&"界".repeat(6)));
    println!("Provider results {normalized}");
    host.close();
    Ok(())
}
#[test]
fn limits_scopes_and_credential_redaction() -> Result<()> {
    let (_parent, h) = fixture("docker")?;
    let api = h.api();
    let op = "platform.agent.settings.read";
    let input = raw(&json!({}))?;
    for transport in ["http", "mcp"] {
        let mut ctx = Context::default();
        ctx.transport = transport.into();
        assert!(api.invoke(&ctx, op, Some(&input)).error.is_some());
        assert!(
            !api.discover(&ctx)
                .iter()
                .any(|d| d.operation_id.starts_with("platform.agent."))
        );
    }
    let mut ctx = Context::default();
    ctx.transport = "http".into();
    ctx.browser_session = true;
    assert!(api.invoke(&ctx, op, Some(&input)).error.is_some());
    ctx.view_client = Some(id()?);
    assert!(api.invoke(&ctx, op, Some(&input)).error.is_none());
    assert!(
        api.invoke(&ctx.clone().with_view_query(), op, Some(&input))
            .error
            .is_some()
    );
    ctx.transport = "mcp".into();
    assert!(api.invoke(&ctx, op, Some(&input)).error.is_some());
    assert_eq!(
        call(&h, "settings.read", json!({"x":" ".repeat(24000)})),
        Err(INVALID)
    );
    let base = "http://127.0.0.1:1/v1";
    let save = |value| call(&h, "models.save", value);
    for url in [
        "http://localhost",
        "http://127.1",
        "http://2130706433",
        "http://10.0.0.1",
        "https://x?a=b",
        "https://x#x",
        "https://u@x",
        "https://@x",
        "https:///path",
    ] {
        assert_eq!(save(json!({"name":"fixture","baseUrl":url})), Err(INVALID));
    }
    for secret in ["\r".into(), "\n".into(), "\0".into(), "x".repeat(4097)] {
        assert!(save(json!({"name":"fixture","baseUrl":base,"apiKey":secret})).is_err());
    }
    for patch in [
        json!({"temperature":2.1}),
        json!({"timeoutSeconds":4}),
        json!({"timeoutSeconds":601}),
        json!({"proxyMode":"manual"}),
        json!({"proxyMode":"test"}),
        json!({"proxyUrl":"http://host/path"}),
        json!({"extra":1}),
    ] {
        let mut v = json!({"name":"fixture","baseUrl":base});
        v.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(save(v).is_err());
    }
    let secret = id()?;
    let first = save(json!({"name":"fixture","baseUrl":base,"apiKey":secret,"timeoutSeconds":5}))?;
    let provider = &first["id"];
    assert!(!first.to_string().contains(&secret));
    let second = "https://second.invalid";
    assert_eq!(
        save(json!({"id":provider,"revision":1,"name":"new","baseUrl":second})),
        Err(INVALID)
    );
    let replacement = save(
        json!({"id":provider,"revision":1,"name":"new","baseUrl":second,"apiKey":"","proxyUrl":"socks5h://127.0.0.1:1080"}),
    )?;
    assert_eq!(replacement["keyMask"], "");
    assert_eq!(replacement["proxyMode"], "manual");
    assert_eq!(
        call(&h, "models.delete", json!({"id":provider,"revision":1})),
        Err(CONFLICT)
    );
    for i in 1..16 {
        save(json!({"name":format!("entry{i}"),"baseUrl":"http://[::1]","timeoutSeconds":600}))?;
    }
    let saved = save(json!({"name":"additional","baseUrl":base}))?;
    let catalog = (0..514)
        .map(|i| json!({"id":format!("catalog-{i:04}")}))
        .collect::<Vec<_>>();
    h.providers.access(&h, &Context::default(), |s| {
        let mut row = s.model(string(&saved, "id"))?;
        let (choices, windows) = row.model.catalog(json!({"data":catalog}), "")?;
        assert_eq!(choices.len(), 514);
        assert_eq!(windows.len(), 514);
        assert_eq!(choices.last().unwrap().id, "catalog-0513");
        row.model.models = choices;
        s.save(&format!("model:{}", row.model.id), &row)
    })?;
    let updated = save(
        json!({"name":"additional","id":saved["id"],"revision":saved["revision"],"baseUrl":base,"choice":{"id":"last-choice","selected":true}}),
    )?;
    assert_eq!(array(&updated, "models").len(), 515);
    let all = call(&h, "models.list", json!({}))?;
    let profiles = all.as_array().ok_or(BAD)?;
    assert_eq!(profiles.len(), 17);
    let persisted = profiles
        .iter()
        .find(|p| p["id"] == saved["id"])
        .ok_or(BAD)?;
    assert!(
        array(persisted, "models")
            .iter()
            .any(|m| m["id"] == "last-choice")
    );
    println!(
        "F2_AI_PROVIDERS {}",
        json!({"providers":profiles.len(),"remote":catalog.len(),"selected":array(persisted,"models").len()})
    );
    h.close();
    assert!(
        api.invoke(&Context::default(), op, Some(&input))
            .error
            .is_some()
    );
    Ok(())
}

fn fixture_probe(origin: &str, model: &str, effort: &str) -> protocol::Request {
    let provider: Provider = parse(json!({"baseUrl":origin,"temperature":0.75})).unwrap();
    protocol::probe(
        &provider,
        &Selection {
            model_id: model.to_string(),
            reasoning_effort: effort.to_string(),
            ..Default::default()
        },
    )
}
#[test]
fn responses_fixed_transport_and_temperature() -> Result<()> {
    let openai = "https://api.openai.com/v1";
    let chat = "/chat/completions";
    for name in ["gpt-6-sol", "o3-pro", "gpt-5-codex"] {
        let probe = fixture_probe(openai, name, "high");
        assert_eq!(probe.path, "/responses");
        assert_eq!(
            probe.body,
            json!({"model":name,"input":[{"role":"user","content":"Reply with OK."}],"store":false,"stream":false,"reasoning":{"effort":"high"}})
        );
        let response = json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"好"}]}]});
        let reply = transport::read(
            probe.path,
            200,
            "application/json",
            false,
            response.to_string().as_bytes(),
            &mut |_, _| {},
        )?;
        assert_eq!(reply["content"], "好");
        let compat = fixture_probe("https://api.openai.com.invalid/v1", name, "low");
        assert_eq!(compat.path, chat);
        assert_eq!(compat.body["reasoning_effort"], "low");
        assert!(compat.body.get("temperature").is_none());
    }
    assert_eq!(
        fixture_probe(openai, "gpt-4o", "none").body["temperature"],
        0.75
    );
    assert_eq!(fixture_probe(openai, "gpt-4o", "").path, chat);
    for name in ["deepseek-v4-flash", "deepseek-flash"] {
        assert!(
            fixture_probe("https://api.deepseek.com", name, "")
                .body
                .get("temperature")
                .is_none()
        );
    }
    Ok(())
}
fn frames(path: &str, values: &[Value]) -> Result<Value> {
    let text = values
        .iter()
        .map(|value| format!("data: {value}\r\n\r\n"))
        .collect::<String>();
    let reader = BufReader::with_capacity(1, text.as_bytes());
    transport::read(path, 200, "text/event-stream", true, reader, &mut |_, _| {})
}
#[test]
fn responses_deltas_terminal_and_tool_integrity() -> Result<()> {
    let api = "/responses";
    let tool = json!({"type":"function_call","call_id":"one","name":"list","arguments":"{}"});
    let delta = json!({"type":"response.output_text.delta","delta":"你好"});
    let mut end = json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"你好"}]},tool]}});
    let combined = frames(api, &[delta.clone(), end.clone(), end.clone()])?;
    assert_eq!(combined["content"], "你好");
    assert_eq!(combined["calls"]["one"]["arguments"], "{}");
    assert_eq!(
        frames(api, std::slice::from_ref(&delta)),
        Err(protocol::INTERRUPTED)
    );
    end["response"]["output"] = json!([tool, tool]);
    assert_eq!(frames(api, std::slice::from_ref(&end)), Err(MODEL));
    end["response"]["output"] = json!([tool]);
    end["response"]["output"][0]["arguments"] = json!("{");
    assert_eq!(frames(api, &[end]), Err(MODEL));
    let failure =
        json!({"type":"response.failed","response":{"error":{"code":"context_length_exceeded"}}});
    assert_eq!(
        frames(api, std::slice::from_ref(&failure)),
        Err(Error("agent_context_limit"))
    );
    assert_eq!(
        frames(api, &[delta, failure]),
        Err(Error("model_output_incomplete"))
    );
    Ok(())
}
#[test]
fn chat_sse_tool_fragments_done_truncation_and_limits() -> Result<()> {
    let path = "/chat/completions";
    let initial = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"one","function":{"name":"test","arguments":"{\"name\":"}}]}}]});
    let final_frame = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"中\"}"}}]},"finish_reason":"tool_calls"}]});
    let result = frames(path, &[initial.clone(), final_frame])?;
    assert_eq!(result["calls"]["0"]["arguments"], r#"{"name":"中"}"#);
    let pending = format!("data: {initial}\n\ndata: [DONE]\n");
    assert_eq!(
        protocol::stream(path, pending.as_bytes(), |_, _| {}),
        Err(protocol::INTERRUPTED)
    );
    let terminal = json!({"choices":[{"finish_reason":"stop"}]});
    assert_eq!(
        frames(path, &[initial, terminal]),
        Err(protocol::INVALID_REPLY)
    );
    for reason in ["length", "content_filter"] {
        assert_eq!(
            frames(path, &[json!({"choices":[{"finish_reason":reason}]})]),
            Err(Error("model_output_incomplete"))
        );
    }
    assert_eq!(
        protocol::stream(path, b"data: [DONE]".as_slice(), |_, _| {}),
        Err(protocol::INTERRUPTED)
    );
    assert_eq!(
        protocol::stream(path, vec![b'x'; (4 << 20) + 2].as_slice(), |_, _| {}),
        Err(protocol::INVALID_REPLY)
    );
    Ok(())
}
#[test]
fn no_raw_errors_or_provider_echo() -> Result<()> {
    let secret = id()?;
    let body = json!({"error":{"message":secret}}).to_string();
    for (status, error) in [
        (401, "model_authorization_failed"),
        (403, "model_authorization_failed"),
        (429, "model_rate_limited"),
        (500, "model_provider_failed"),
        (503, "model_provider_failed"),
        (302, "agent_model_unavailable"),
        (422, "agent_model_unavailable"),
    ] {
        let result = transport::read(
            "/responses",
            status,
            "",
            false,
            body.as_bytes(),
            &mut |_, _| {},
        );
        assert!(matches!(result,Err(Error(code)) if code==error));
    }
    assert!(matches!(
        transport::read("/models", 401, "", false, body.as_bytes(), &mut |_, _| {}),
        Err(DENIED)
    ));
    assert!(matches!(
        transport::read(
            "/responses",
            200,
            "application/json",
            true,
            body.as_bytes(),
            &mut |_, _| {}
        ),
        Err(protocol::INVALID_REPLY)
    ));
    assert!(matches!(
        transport::read(
            "/responses",
            200,
            "",
            false,
            secret.as_bytes(),
            &mut |_, _| {}
        ),
        Err(protocol::INVALID_REPLY)
    ));
    let provider: Provider = parse(json!({"baseUrl":"https://api.openai.com/v1"}))?;
    let (models,windows)=provider.catalog(json!({"data":[{"id":format!("gpt-{secret}")},{"id":"gpt-image"},{"id":"gpt-4o","name":secret}]}),&secret)?;
    assert_eq!(windows.len(), 1);
    assert!(!json!(models).to_string().contains(&secret));
    Ok(())
}

#[test]
fn chat_loopback_stream_cancel_and_no_redirect() -> Result<()> {
    let (_parent, h) = fixture("windows")?;
    let peer = TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}", peer.local_addr()?);
    let ctx = Context::default();
    let cancel = ctx.clone();
    let secret = id()?;
    let expected = secret.clone();
    let provider: Provider =
        parse(json!({"baseUrl":base,"timeoutSeconds":5,"proxyMode":"direct"}))?;
    let service = std::thread::spawn(move || {
        let (mut socket, _) = peer.accept().unwrap();
        let (_, payload) = incoming(&mut socket, &expected);
        assert_eq!(
            serde_json::from_slice::<Value>(&payload).unwrap()["stream"],
            true
        );
        let frame = "data: {\"choices\":[{\"delta\":{\"content\":\"中\"}}]}\n\ndata: [DONE]\n\n";
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
            frame.len()
        )
        .unwrap();
        for pair in frame.as_bytes().chunks(2) {
            socket.write_all(pair).unwrap()
        }
        let (mut redirect, _) = peer.accept().unwrap();
        incoming(&mut redirect, &expected);
        write!(redirect,"HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}/forbidden\r\nContent-Length: 0\r\n\r\n").unwrap();
        let (mut waiting, _) = peer.accept().unwrap();
        let (path, _) = incoming(&mut waiting, &expected);
        assert!(path.starts_with("POST /chat/completions "));
        write!(waiting, "HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n{{").unwrap();
        cancel.cancel();
        assert!(matches!(waiting.read(&mut [0]), Ok(0) | Err(_)));
    });
    let request = || fixture_probe(&provider.base_url, "local", "");
    let mut streaming = request();
    streaming.body["stream"] = json!(true);
    let run = |request| transport::request(&h, &ctx, &provider, &secret, Some(request));
    assert_eq!(run(streaming)?["content"], "中");
    assert_eq!(run(request()), Err(MODEL));
    assert_eq!(run(request()), Err(DENIED));
    service.join().unwrap();
    h.close();
    Ok(())
}
#[test]
fn racing_catalog_refresh_switch_and_credential_boundary() -> Result<()> {
    let (_parent, h) = fixture("windows")?;
    let peer = TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}", peer.local_addr()?);
    let save = |value| call(&h, "models.save", value);
    let first = save(
        json!({"name":"first","baseUrl":base,"proxyMode":"direct","modelId":"a","apiKey":"界".repeat(4)}),
    )?;
    assert_eq!(first["keyMask"], "••••");
    let second = save(json!({"name":"second","baseUrl":base,"proxyMode":"auto","modelId":"b"}))?;
    assert_eq!(second["timeoutSeconds"], 45);
    let state = call(&h, "settings.read", json!({}))?;
    for (index, provider) in [&first, &second].iter().enumerate() {
        let settings = call(
            &h,
            "settings.write",
            json!({"context":state["context"],"state":index,"modelId":provider["id"]}),
        )?;
        assert_eq!(settings["modelId"], provider["id"]);
    }
    let api = h.clone();
    let source = first["id"].clone();
    let pending =
        std::thread::spawn(move || call(&api, "models.refresh", json!({"id":source,"revision":1})));
    let (mut socket, _) = peer.accept()?;
    incoming(&mut socket, &"界".repeat(4));
    let update = save(
        json!({"name":"first","baseUrl":base,"id":first["id"],"revision":1,"choice":{"id":"a","selected":true,"contextWindowOverride":2048}}),
    )?;
    assert_eq!(update["keyMask"], first["keyMask"]);
    send(
        &mut socket,
        r#"{"data":[{"id":"stale","context_length":40000}]}"#,
    );
    assert_eq!(pending.join().unwrap(), Err(CONFLICT));
    assert!(h.providers.catalogs.lock().unwrap().is_empty());
    assert_eq!(update["models"][0]["contextWindow"], 2048);
    assert_eq!(
        call(&h, "models.test", json!({"id":first["id"],"modelId":"b"})),
        Err(INVALID)
    );
    assert_eq!(
        call(
            &h,
            "models.test",
            json!({"id":first["id"],"reasoningEffort":"invalid"})
        ),
        Err(INVALID)
    );
    h.providers.access(&h, &Context::default(), |store| {
        assert_eq!(store.save("too-big", &"x".repeat(LIMIT)), Err(INVALID));
        assert!(store.read::<String>("too-big")?.is_none());
        let record = store.model(first["id"].as_str().unwrap())?;
        assert!(!json!(record).to_string().contains(&"界".repeat(4)));
        let mut wrong = json!(record);
        wrong["protector"] = json!("other");
        assert!(matches!(parse::<Saved>(wrong)?.open(store), Err(MODEL)));
        let mut corrupt = json!(record);
        corrupt["secret"] = json!("!");
        assert!(matches!(parse::<Saved>(corrupt)?.open(store), Err(MODEL)));
        Ok(())
    })?;
    h.close();
    Ok(())
}
