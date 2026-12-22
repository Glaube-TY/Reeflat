use super::*;
use reeflat_contract::ordered_id;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    time::{Duration, Instant},
};
const NEW: &str = "MCP-Protocol-Version: 2026-07-28\r\n";
const OLD: &str = "MCP-Protocol-Version: 2025-11-25\r\n";
const JSON: &str = "Content-Type: application/json\r\n";
const MCP: &str = "/mcp/agent";
const EVENTS: &str = "/api/agent/events";
struct Reply {
    status: u16,
    headers: String,
    stream: BufReader<TcpStream>,
}
impl Reply {
    fn json(mut self) -> Value {
        assert_eq!(self.status, 200);
        let mut body = String::new();
        self.stream.read_to_string(&mut body).unwrap();
        serde_json::from_str(&body).unwrap()
    }
    fn event(&mut self) -> Value {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(self.stream.read_line(&mut line).unwrap() > 0);
            if let Some(body) = line.strip_prefix("data: ") {
                return serde_json::from_str(body).unwrap();
            }
        }
    }
}
struct Peer {
    address: SocketAddr,
    token: String,
}
impl Peer {
    fn open(&self, method: &str, path: &str, headers: &str, body: &str) -> Reply {
        let mut socket = TcpStream::connect(self.address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(135)))
            .unwrap();
        write!(socket,"{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",self.address,self.token,body.len()).unwrap();
        let mut stream = BufReader::new(socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).unwrap(), 0)
        }
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        Reply {
            status,
            headers,
            stream,
        }
    }
    fn post(&self, path: &str, headers: &str, body: Value) -> Reply {
        self.open("POST", path, &format!("{JSON}{headers}"), &body.to_string())
    }
    fn legacy(&self) -> String {
        let reply=self.post(MCP,OLD,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"elicitation":{"form":{}}}}}));
        let key = reply
            .headers
            .lines()
            .find_map(|s| s.strip_prefix("mcp-session-id: "))
            .unwrap()
            .to_string();
        assert_eq!(reply.json()["result"]["protocolVersion"], "2025-11-25");
        format!("{OLD}Mcp-Session-Id: {key}\r\n")
    }
    fn modern(&self, params: Value) -> Value {
        self.post(MCP, NEW, params).json()["result"].clone()
    }
}
fn invoke(h: &Host, op: &str, v: Value) -> Value {
    let r = public::call(&h.api(), &Context::default(), op, &v);
    assert_eq!(r["ok"], true, "{op} {}", r["code"]);
    r["result"].clone()
}
fn issue(h: &Host) -> Value {
    invoke(
        h,
        "platform.agent.external.issue",
        json!({"title":"Tide","mode":"request"}),
    )
}
async fn loopback(
    desktop: bool,
    enabled: bool,
    test: impl FnOnce(Arc<Host>, Peer) + Send + 'static,
) {
    let parent = tempfile::tempdir().unwrap();
    let key = parent.path().join("key");
    std::fs::write(&key, [66; 32]).unwrap();
    let root = Root::open(
        &parent.path().join("root"),
        workspace::Intent::Create,
        Arc::new(VolumeKey::read(&key).unwrap()),
    )
    .unwrap();
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings).unwrap();
    let h = open_host(Arc::new(root), &settings, "docker", "browser-desktop").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Context::default();
    let routes = Gateway {
        host: Some(h.clone()),
        hub: None,
        origin: format!("http://{address}"),
        bearer: "owner".into(),
        password: "fixture".into(),
        api_enabled: enabled,
        hub_enabled: true,
    }
    .mount(stop.clone(), desktop);
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let host = h.clone();
    tokio::task::spawn_blocking(move || {
        let mut access = invoke(&host, "platform.plugins.api-access.read", json!({}));
        for op in ["platform.workspaces.read", "platform.workspaces.change"] {
            let grant = json!({
                "context":access["context"], "state":access["state"], "enabled":true, "operation":op
            });
            access = invoke(&host, "platform.plugins.api-access.configure", grant);
        }
        let token = issue(&host)["token"].as_str().unwrap().to_owned();
        test(host, Peer { address, token })
    })
    .await
    .unwrap();
    stop.cancel();
    server.abort();
    h.close()
}
fn change(h: &Host) -> Value {
    let workspaces = invoke(h, "platform.workspaces.read", json!({}));
    json!({"action":"invoke","pluginKey":"reeflat/platform","operation":"platform.workspaces.change","requestId":ordered_id().unwrap(),"input":{"action":"create","context":h.context(),"name":"Tide","state":workspaces["state"]}})
}
fn request(args: Value, modern: bool) -> Value {
    let mut v = json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":"reeflat_agent","arguments":args}});
    if modern {
        v["params"]["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{"elicitation":{}}})
    }
    v
}
fn answer(req: &Value, prompt: &Value, decision: Value) -> Value {
    let mut reply = req.clone();
    reply["params"]["requestState"] = prompt["requestState"].clone();
    reply["params"]["inputResponses"] = json!({"approval":decision});
    reply
}
#[tokio::test]
async fn browser_settings_require_current_client() {
    loopback(false,true,|host,agent| {
        let owner=Peer{address:agent.address,token:"owner".into()};
        let browser=Peer{address:agent.address,token:owner.post("/api/auth/login","",json!({"password":"fixture"})).json()["token"].as_str().unwrap().into()};
        let operations=["platform.plugins.api-access.read","platform.plugins.api-access.operations","platform.plugins.api-access.configure","platform.local-api.remote-address.read","platform.local-api.remote-address.write"];
        let packet=|name:&str,input:Value|json!({"format":1,"id":"test","operationId":name,"input":input});
        let context=host.context();
        for mode in ["desktop","mobile"] {
            let header=format!("X-Reeflat-View-Mode: {mode}\r\n");
            let lease=browser.open("POST","/api/views/client",&header,"");
            assert_eq!(lease.status,204);
            let id=lease.headers.lines().find_map(|line|line.strip_prefix("x-reeflat-view-client: ")).unwrap();
            let headers=format!("{header}X-Reeflat-View-Client: {id}\r\nX-Reeflat-Context: {context}\r\n");
            let call=|name:&str,input:Value|browser.post("/api/broker",&headers,packet(name,input)).json();
            let [read,list,update,address,write]=operations;
            let access=call(read,json!({}))["result"].clone();
            assert_eq!(access["context"],context);
            assert_eq!(call(list,json!({}))["result"],invoke(&host,list,json!({})));
            let saved=json!({"context":context,"state":access["state"],"enabled":!access["enabled"].as_bool().unwrap()});
            let mut other=saved.clone();
            other["context"]=json!(ordered_id().unwrap());
            assert_eq!(call(update,other)["code"],"conflict");
            let plugins = access["plugins"].as_array().expect("API access plugin catalogue");
            let plugin = plugins.iter().find(|plugin| {
                plugin["enabled"] == true
                    && plugin["key"].as_str().is_some_and(|key| !key.is_empty())
                    && plugin["installationId"].as_str().is_some_and(|id| !id.is_empty())
                    && plugin["installationRevision"].as_u64().is_some()
            }).unwrap_or_else(|| panic!("{mode}: no available plugin with complete identity ({} rows)", plugins.len()));
            let mut invalid=saved.clone();
            invalid["key"]=plugin["key"].clone();
            invalid["installationId"]=json!(ordered_id().unwrap());
            invalid["installationRevision"]=plugin["installationRevision"].clone();
            let rejected = call(update, invalid);
            let unchanged = call(read, json!({}));
            println!("scope fixture mode={mode} catalogue={} plugin={} installation={} revision={} code={} ok={} unchanged={}",
                plugins.len(), plugin["key"], plugin["installationId"], plugin["installationRevision"],
                rejected["code"], rejected["ok"], unchanged["result"] == access);
            assert_eq!(rejected["code"],"conflict");
            assert_eq!(unchanged["result"], access);
            assert_eq!(call(update,saved.clone())["ok"],true);
            assert_eq!(call(update,saved)["code"],"conflict");
            let current=call(address,json!({"context":context}))["result"].clone();
            let next=format!("https://{mode}.example.org");
            assert_eq!(call(write,json!({"context":context,"address":next,"expected":current}))["result"],next);
            assert_eq!(call(write,json!({"context":context,"address":"","expected":current}))["code"],"conflict");
            assert_eq!(call(address,json!({"context":ordered_id().unwrap()}))["code"],"conflict");
            for op in ["platform.local-api.read","platform.local-api.configure"] {
                assert_eq!(call(op,json!({}))["ok"],false);
            }
            for op in operations {
                let frame=packet(op,json!({}));
                assert_eq!(browser.post("/api/broker","",frame.clone()).json()["ok"],false);
                for source in [&owner,&agent] {
                    assert_ne!(source.post("/api/broker",&headers,frame.clone()).status,200);
                }
                let result=owner.post("/mcp","",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":op,"arguments":{}}})).json();
                assert!(result.get("error").is_some() || result["result"]["isError"]==true);
            }
            assert_eq!(browser.open("DELETE","/api/views/client",&headers,"").status,204);
            for op in operations {
                assert_eq!(browser.post("/api/broker",&headers,packet(op,json!({}))).status,410);
            }
        }
    }).await
}

#[tokio::test]
async fn http_limits_modern_forms_and_revoke() {
    loopback(false, true, verify).await;
    fn verify(h: Arc<Host>, peer: Peer) {
        let action = json!({"action":"session"});
        let invalid = Peer {
            address: peer.address,
            token: format!("rf_agent_{}.{}", ordered_id().unwrap(), "a".repeat(64)),
        };
        assert_eq!(invalid.post("/api/agent", "", action.clone()).status, 403);
        assert_eq!(
            invalid.post(MCP, NEW, request(action.clone(), true)).status,
            401
        );
        let dummy = Peer {
            address: peer.address,
            token: "rf_agent_short".into(),
        };
        assert_eq!(dummy.post("/api", "", action.clone()).status, 401);
        assert_eq!(peer.open("POST", "/api/agent", "", "{}").status, 415);
        assert_eq!(
            peer.post("/api", "Origin: http://example.invalid\r\n", action.clone())
                .status,
            403
        );
        for path in ["/api", "/api/agent"] {
            let mut body = action.to_string();
            body.push_str(&" ".repeat(65536 - body.len()));
            assert_eq!(body.len(), 65536);
            let reply = peer.open("POST", path, JSON, &body);
            assert!(
                reply.headers.contains("cache-control: no-store")
                    && reply.headers.contains("x-content-type-options: nosniff")
            );
            assert_eq!(reply.json()["ok"], true);
            assert_eq!(
                peer.open("POST", path, JSON, &format!("{body} ")).status,
                400
            );
        }
        let denied =
            json!({"action":"invoke","pluginKey":"denied","operation":"private","input":{}});
        assert_eq!(peer.post("/api", "", denied.clone()).status, 403);
        assert_eq!(peer.modern(request(denied, true))["isError"], true);
        let mut list = request(action.clone(), true);
        list["method"] = json!("tools/list");
        list["params"]
            .as_object_mut()
            .unwrap()
            .retain(|k, _| k == "_meta");
        for path in [MCP, "/mcp"] {
            let reply = peer.post(path, NEW, list.clone()).json();
            assert_eq!(reply["result"]["tools"][0]["name"], "reeflat_agent");
            assert_eq!(peer.open("GET", path, OLD, "").status, 405);
        }
        let mut wrong = list.clone();
        wrong["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2025-11-25");
        assert_eq!(peer.post(MCP, NEW, wrong).status, 400);
        assert_eq!(
            peer.post(MCP, NEW, request(action.clone(), false)).status,
            400
        );
        for arg in [
            action.clone(),
            json!({"action":"catalog"}),
            json!({"action":"invoke","pluginKey":"reeflat/platform","operation":"platform.workspaces.read","input":{}}),
        ] {
            assert_eq!(
                peer.modern(request(arg, true))["structuredContent"]["ok"],
                true
            )
        }
        let fresh = request(change(&h), true);
        let prompt = peer.modern(fresh.clone());
        assert_eq!(prompt["resultType"], "input_required");
        assert_eq!(
            prompt["inputRequests"]["approval"]["method"],
            "elicitation/create"
        );
        let mut absent = request(change(&h), true);
        absent["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"] = json!({});
        assert_eq!(
            peer.modern(absent.clone())["structuredContent"]["code"],
            "agent_approval_unavailable"
        );
        absent["params"]["_meta"]
            .as_object_mut()
            .unwrap()
            .remove("io.modelcontextprotocol/clientCapabilities");
        assert_eq!(peer.post(MCP, NEW, absent).status, 400);
        let accepted = answer(
            &fresh,
            &prompt,
            json!({"action":"accept","content":{"confirm":true}}),
        );
        let mut forged = accepted.clone();
        forged["params"]["requestState"] =
            json!(format!("{}x", prompt["requestState"].as_str().unwrap()));
        assert_eq!(
            peer.modern(forged)["structuredContent"]["code"],
            "forbidden"
        );
        let mut changed = accepted.clone();
        changed["params"]["arguments"]["input"]["name"] = json!("Other");
        assert_eq!(
            peer.modern(changed)["structuredContent"]["code"],
            "conflict"
        );
        let plan = peer.modern(accepted.clone())["structuredContent"]["result"].clone();
        assert_eq!(plan["status"], "completed", "{plan}");
        assert_eq!(peer.modern(accepted)["structuredContent"]["result"], plan);
        for negative in [
            json!({"action":"decline"}),
            json!({"action":"cancel"}),
            json!({"action":"accept","content":{"confirm":false}}),
        ] {
            let req = request(change(&h), true);
            let pending = peer.modern(req.clone());
            assert_eq!(
                peer.modern(answer(&req, &pending, negative))["structuredContent"]["result"]["status"],
                "rejected"
            )
        }
        let sid = peer.post("/api", "", action.clone()).json()["result"]["id"].clone();
        invoke(&h, "platform.agent.external.revoke", json!({"id":sid}));
        assert_eq!(peer.post("/api", "", action).status, 403);
        assert_eq!(peer.post(MCP, NEW, list).status, 401);
    }
}
#[tokio::test]
async fn disabled_remote_leaves_agent_unmounted() {
    loopback(false, false, |_, peer| {
        for path in ["/api", "/api/agent", "/mcp", MCP] {
            assert_eq!(peer.post(path, "", json!({})).status, 404)
        }
    })
    .await
}

#[tokio::test]
async fn legacy_post_reverse_channel_and_limits() {
    loopback(true, true, verify).await;
    fn verify(h: Arc<Host>, peer: Peer) {
        for reverse in [false, true] {
            let session = peer.legacy();
            let other = Peer {
                address: peer.address,
                token: issue(&h)["token"].as_str().unwrap().to_string(),
            };
            assert_eq!(other.open("DELETE", MCP, &session, "").status, 403);
            let mut channel = reverse.then(|| peer.open("GET", "/mcp", &session, ""));
            if let Some(stream) = &channel {
                assert_eq!(stream.status, 200)
            }
            let mut call = peer.post(MCP, &session, request(change(&h), false));
            assert_eq!(call.status, 200);
            let message = channel.as_mut().unwrap_or(&mut call).event();
            assert_eq!(message["method"], "elicitation/create");
            let confirmation = json!({"jsonrpc":"2.0","id":message["id"],"result":{"action":"accept","content":{"confirm":!reverse}}});
            assert_eq!(peer.post(MCP, &session, confirmation.clone()).status, 202);
            assert_eq!(
                call.event()["result"]["structuredContent"]["result"]["status"],
                if reverse { "rejected" } else { "completed" }
            );
            assert_eq!(peer.open("DELETE", MCP, &session, "").status, 204);
            assert_eq!(peer.post(MCP, &session, confirmation).status, 404)
        }
        let session = peer.legacy();
        let mut calls = Vec::new();
        for _ in 0..4 {
            let mut call = peer.post(MCP, &session, request(change(&h), false));
            assert_eq!(call.event()["method"], "elicitation/create");
            calls.push(call)
        }
        let pending = peer.post(MCP, &session, request(change(&h), false)).json();
        assert_eq!(
            pending["result"]["structuredContent"]["result"]["status"],
            "pending"
        );
        let mut reverse = Vec::new();
        for _ in 0..4 {
            let session = peer.legacy();
            let channel = peer.open("GET", MCP, &session, "");
            assert_eq!(channel.status, 200);
            reverse.push(channel)
        }
        assert_eq!(
            peer.post("/api", "", json!({"action":"session"})).status,
            429
        );
        drop(reverse);
        drop(calls)
    }
}
#[tokio::test]
async fn legacy_timeout_and_expired_stateless_signature() {
    loopback(false, true, |h, peer| {
        let fresh = request(change(&h), true);
        let prompt = peer.modern(fresh.clone());
        let state = prompt["requestState"]
            .as_str()
            .unwrap()
            .split_once('.')
            .unwrap()
            .0
            .parse::<u64>()
            .unwrap();
        let session = peer.legacy();
        assert_eq!(peer.open("GET", MCP, &session, "").status, 405);
        let start = Instant::now();
        let mut call = peer.post(MCP, &session, request(change(&h), false));
        assert_eq!(call.event()["method"], "elicitation/create");
        assert_eq!(
            call.event()["result"]["structuredContent"]["result"]["status"],
            "pending"
        );
        assert!(start.elapsed() >= Duration::from_secs(119));
        println!("Legacy pending after {} seconds", start.elapsed().as_secs());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(state <= now + 65);
        std::thread::sleep(Duration::from_secs((state + 1).saturating_sub(now)));
        assert_eq!(
            peer.modern(answer(
                &fresh,
                &prompt,
                json!({"action":"accept","content":{"confirm":true}})
            ))["structuredContent"]["code"],
            "forbidden"
        );
        println!(
            "Expired reply denied after {} seconds",
            start.elapsed().as_secs()
        )
    })
    .await
}
#[tokio::test]
async fn protected_stream_deltas_logout_and_final() {
    loopback(false, true, verify).await;
    fn verify(h: Arc<Host>, peer: Peer) {
        let user = Peer {
            address: peer.address,
            token: String::new(),
        };
        let empty = json!({"runId":ordered_id().unwrap(),"afterSeq":0});
        for source in [&peer, &user] {
            assert_eq!(source.post(EVENTS, "", empty.clone()).status, 401)
        }
        let login = || Peer {
            address: peer.address,
            token: user
                .post("/api/auth/login", "", json!({"password":"fixture"}))
                .json()["token"]
                .as_str()
                .unwrap()
                .into(),
        };
        let browser = login();
        let second = login();
        for bad in [
            json!({"runId":"test"}),
            json!({"afterSeq":0}),
            json!({"runId":empty["runId"],"afterSeq":0,"extra":true}),
        ] {
            assert_eq!(browser.post(EVENTS, "", bad).status, 400)
        }
        assert_eq!(
            browser
                .open("POST", EVENTS, JSON, &" ".repeat(16385))
                .status,
            400
        );
        assert_eq!(browser.post(EVENTS, "", empty).status, 503);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let model = invoke(
            &h,
            "platform.agent.models.save",
            json!({"baseUrl":format!("http://{}/v1",listener.local_addr().unwrap()),"name":"Fixture","proxyMode":"direct","modelId":"gpt-6-sol","apiKey":"fixture-only"}),
        );
        let init = invoke(&h, "platform.agent.settings.read", json!({}));
        invoke(
            &h,
            "platform.agent.settings.write",
            json!({"context":init["context"],"state":init["state"],"enabled":true,"selection":{"providerId":model["id"],"modelId":"gpt-6-sol"}}),
        );
        let session = invoke(&h, "platform.agent.sessions.create", json!({}));
        let run = invoke(
            &h,
            "platform.agent.run.start",
            json!({"sessionId":session["id"],"input":"Tide","profile":"light"}),
        );
        listener.set_nonblocking(true).unwrap();
        let begin = Instant::now();
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(begin.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(25))
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).unwrap(), 0)
        }
        let length = headers
            .to_lowercase()
            .lines()
            .find_map(|l| {
                l.strip_prefix("content-length: ")
                    .and_then(|v| v.parse::<usize>().ok())
            })
            .unwrap();
        reader.read_exact(&mut vec![0; length]).unwrap();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let query = json!({"runId":run["runId"],"afterSeq":0});
        let mut live = browser.post(EVENTS, "", query.clone());
        assert_eq!(live.status, 200, "{run}");
        assert!(
            live.headers.contains("text/event-stream")
                && live.headers.contains("x-accel-buffering: no")
                && live.headers.contains("cache-control: no-store")
        );
        assert_eq!(live.event()["snapshot"]["state"], "running");
        let mut revoked = second.post(EVENTS, "", query);
        assert_eq!(revoked.event()["snapshot"]["state"], "running");
        assert_eq!(second.post("/api/auth/logout", "", json!({})).status, 204);
        assert_eq!(revoked.event(), json!({"state":"unavailable"}));
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(live.stream.read_line(&mut line).unwrap(), 0);
            if line.starts_with(": heartbeat") {
                break;
            }
            assert!(!line.starts_with("data:"));
        }
        write!(socket,"data: {}\n\n",json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"Wave"},"finish_reason":null}]})).unwrap();
        let delta = live.event();
        assert_eq!(delta["events"][0]["kind"], "delta");
        assert_eq!(delta["snapshot"]["text"], "Wave");
        write!(
            socket,
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
        )
        .unwrap();
        drop(socket);
        assert_eq!(live.event()["snapshot"]["state"], "completed");
        let mut end = String::new();
        live.stream.read_to_string(&mut end).unwrap();
        assert!(!end.contains("event:"))
    }
}
