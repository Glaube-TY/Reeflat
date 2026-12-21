use super::*;
use crate::public::{failure, tool_result};
use axum::http::request::Parts;
use reeflat_contract::{APP_VERSION, ordered_id};
use tokio::sync::oneshot;
const STATELESS: &str = "2026-07-28";
const SESSION: &str = "mcp-session-id";
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
type Frames = mpsc::Sender<io::Result<Bytes>>;
struct Session {
    owner: String,
    touched: Instant,
    forms: bool,
    reverse: Option<Frames>,
    pending: BTreeMap<String, oneshot::Sender<Value>>,
}
pub(super) struct Agents {
    desktop: bool,
    active: Arc<Semaphore>,
    dialogs: Arc<Semaphore>,
    sessions: Mutex<BTreeMap<String, Session>>,
}
struct Endpoint {
    server: Arc<Server>,
    token: String,
    transport: &'static str,
}
impl Endpoint {
    async fn invoke(&self, request: &Value, approval: Value) -> Value {
        let api = self.server.config.host.as_ref().unwrap().api();
        let mut ctx = self.server.stop.child();
        ctx.transport = self.transport.into();
        ctx.external_agent = true;
        let packet = json!({"token":self.token,"call":request,"approval":approval});
        tokio::task::spawn_blocking(move || {
            call(&api, &ctx, "platform.agent.external.call", &packet)
        })
        .await
        .unwrap_or_else(|_| failure("unavailable"))
    }
}
fn form(caps: &Value) -> bool {
    let elicitation = &caps["elicitation"];
    elicitation.is_object()
        && (elicitation["form"].is_object()
            || elicitation["form"].is_null() && elicitation["url"].is_null())
}
fn decision(answer: &Value) -> Option<&'static str> {
    match answer["action"].as_str()? {
        "accept" if answer["content"]["confirm"] == true => Some("approve"),
        "accept" | "decline" | "cancel" => Some("reject"),
        _ => None,
    }
}
fn rpc(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: &Value, code: i32, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}
fn stream(rx: mpsc::Receiver<io::Result<Bytes>>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(ReceiverStream::new(rx)),
    )
        .into_response()
}
fn frame(v: Value) -> io::Result<Bytes> {
    Ok(Bytes::from(format!("event: message\ndata: {v}\n\n")))
}
fn tool() -> Value {
    json!({"name":"reeflat_agent","description":"Discover authorized operations, invoke with the session approval mode, or check the original write. Use a UUIDv7 requestId for writes, status and check. Writes requiring approval need a trusted MCP client with form support. If the prompt is interrupted, retry the same requestId.","inputSchema":{"type":"object","properties":{"action":{"type":"string"},"pluginKey":{"type":"string"},"operation":{"type":"string"},"input":{"type":"object","additionalProperties":true},"requestId":{"type":"string"},"offset":{"type":"integer"}},"required":["action"],"additionalProperties":false}})
}
impl Agents {
    pub(super) fn new(desktop: bool) -> Self {
        Self {
            desktop,
            active: Arc::new(Semaphore::new(8)),
            dialogs: Arc::new(Semaphore::new(4)),
            sessions: Mutex::default(),
        }
    }
    pub(super) async fn serve(
        &self,
        server: &Arc<Server>,
        parts: &Parts,
        body: Body,
        token: &str,
    ) -> Response {
        if token.len() != 110 || !token.starts_with("rf_agent_") {
            return reject(401);
        }
        let Ok(slot) = self.active.clone().try_acquire_owned() else {
            return busy("1");
        };
        let mcp = parts.uri.path().starts_with("/mcp");
        let header = |key: &str| {
            parts
                .headers
                .get(key)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
        };
        let endpoint = Endpoint {
            server: server.clone(),
            token: token.into(),
            transport: if mcp { "mcp" } else { "http" },
        };
        let auth = if mcp {
            let reply = endpoint
                .invoke(&json!({"action":"session"}), Value::Null)
                .await;
            if reply["ok"] != true {
                return reject(401);
            }
            reply["result"].clone()
        } else {
            Value::Null
        };
        let version = header("mcp-protocol-version");
        let session = header(SESSION);
        let modern = version >= STATELESS;
        let owner = auth["id"].as_str().unwrap_or_default();
        if parts.method != "POST" {
            if !mcp || modern || session.is_empty() || parts.method == "GET" && !self.desktop {
                return reject(405);
            }
            return self.control(parts, session, owner, endpoint, slot);
        }
        if !header("content-type")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
        {
            return reject(415);
        }
        let raw = match tokio::time::timeout(Duration::from_secs(30), to_bytes(body, 65536)).await {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => return reject(if mcp { 413 } else { 400 }),
            Err(_) => return reject(408),
        };
        let Ok(input) = wire::decode_value(&raw) else {
            return reject(400);
        };
        if !mcp {
            if !valid_request(&input) {
                return reject(400);
            }
            let reply = endpoint.invoke(&input, Value::Null).await;
            let status = if reply["code"] == "forbidden" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            };
            return (status, Json(reply)).into_response();
        }
        let id = &input["id"];
        let params = &input["params"];
        let method = input["method"].as_str().unwrap_or_default();
        if input["jsonrpc"] != "2.0" || !(id.is_null() || id.is_string() || id.is_i64()) {
            return error(id, -32600, "Invalid Request");
        }
        let meta = &params["_meta"];
        let caps = &meta[CAPABILITIES];
        let forms = if modern {
            if !id.is_null() && (meta[VERSION] != version || !caps.is_object()) {
                return reject(400);
            }
            form(caps)
        } else {
            if meta.get(VERSION).is_some() {
                return reject(400);
            }
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, s| s.touched.elapsed() < Duration::from_secs(300));
            if !session.is_empty() {
                let Some(s) = sessions.get_mut(session) else {
                    return reject(404);
                };
                if s.owner != owner {
                    return reject(403);
                }
                s.touched = Instant::now();
                if input.get("method").is_none() {
                    let Some(reply) = id.as_str().and_then(|id| s.pending.remove(id)) else {
                        return reject(400);
                    };
                    let _ = reply.send(input["result"].clone());
                    return reject(202);
                }
                s.forms
            } else if method == "initialize" && !id.is_null() {
                if sessions.len() >= 128 {
                    return busy("1");
                }
                let Ok(key) = ordered_id() else {
                    return reject(503);
                };
                sessions.insert(
                    key.clone(),
                    Session {
                        owner: owner.into(),
                        touched: Instant::now(),
                        forms: form(&params["capabilities"]),
                        pending: BTreeMap::new(),
                        reverse: None,
                    },
                );
                let protocol = params["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05"
                        )
                    })
                    .unwrap_or("2025-11-25");
                return ([(SESSION,key)],Json(rpc(id,json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":"Reeflat Agent","version":APP_VERSION}})))).into_response();
            } else {
                false
            }
        };
        if id.is_null() {
            return if method.starts_with("notifications/") {
                reject(202)
            } else {
                reject(400)
            };
        }
        let complete = |mut result: Value| {
            if modern {
                result["resultType"] = json!("complete")
            }
            Json(rpc(id, result)).into_response()
        };
        match method {
            "ping" => return complete(json!({})),
            "tools/list" => return complete(json!({"tools":[tool()]})),
            "tools/call" if params["name"] == "reeflat_agent" => {}
            "tools/call" => return error(id, -32602, "Invalid params"),
            _ => return error(id, -32601, "Method not found"),
        }
        let args = &params["arguments"];
        if !valid_request(args) || !args["action"].is_string() {
            return complete(tool_result(failure("invalid_argument")));
        }
        let can_prompt = forms && args["action"] == "invoke";
        let approval =
            if params.get("requestState").is_some() || params.get("inputResponses").is_some() {
                let answers = &params["inputResponses"];
                let choice = decision(&answers["approval"]);
                if !can_prompt
                    || !modern
                    || answers.as_object().map(|m| m.len()) != Some(1)
                    || choice.is_none()
                    || params["requestState"].as_str().is_none_or(str::is_empty)
                {
                    return complete(tool_result(failure("invalid_argument")));
                }
                json!({"requestState":params["requestState"],"decision":choice})
            } else if can_prompt {
                json!({})
            } else {
                Value::Null
            };
        let mut reply = endpoint.invoke(args, approval).await;
        let plan = &reply["result"];
        if !can_prompt
            || plan["transport"] != "mcp"
            || plan["status"] != "pending"
            || plan["id"] != args["requestId"]
            || plan["sessionId"] != owner
        {
            return complete(tool_result(reply));
        }
        let Some(prompt) = reply
            .get_mut("result")
            .and_then(Value::as_object_mut)
            .and_then(|o| o.remove("approvalPrompt"))
        else {
            return complete(tool_result(reply));
        };
        let request = json!({"method":"elicitation/create","params":{"mode":"form","message":prompt["message"],"requestedSchema":{"type":"object","properties":{"confirm":{"type":"boolean","title":"Approve"}},"required":["confirm"]}}});
        if modern {
            return Json(rpc(id,json!({"resultType":"input_required","inputRequests":{"approval":request},"requestState":prompt["requestState"]}))).into_response();
        }
        let Ok(dialog) = self.dialogs.clone().try_acquire_owned() else {
            return complete(tool_result(reply));
        };
        let Ok(key) = ordered_id() else {
            return complete(tool_result(reply));
        };
        let (answer, receive) = oneshot::channel();
        let (send, frames) = mpsc::channel(2);
        let mut message = request;
        message["jsonrpc"] = json!("2.0");
        message["id"] = json!(key);
        {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(s) = sessions.get_mut(session) else {
                return complete(tool_result(reply));
            };
            s.pending.insert(key.clone(), answer);
            if s.reverse
                .as_ref()
                .is_none_or(|out| out.try_send(frame(message.clone())).is_err())
            {
                let _ = send.try_send(frame(message));
            }
        }
        let session = session.to_string();
        let id = id.clone();
        let args = args.clone();
        tokio::spawn(async move {
            let _hold = (slot, dialog);
            let response = tokio::select! {
            r=tokio::time::timeout(Duration::from_secs(120),receive)=>r.ok().and_then(Result::ok),
            _=send.closed()=>None,
            _=stopped(&endpoint.server.stop)=>None,
            };
            let open = endpoint
                .server
                .agents
                .sessions
                .lock()
                .unwrap()
                .get_mut(&session)
                .map(|s| s.pending.remove(&key))
                .is_some();
            if open
                && !send.is_closed()
                && let Some(choice) = response.as_ref().and_then(decision)
            {
                reply = endpoint
                    .invoke(
                        &args,
                        json!({"requestState":prompt["requestState"],"decision":choice}),
                    )
                    .await;
            }
            let _ = send.try_send(frame(rpc(&id, tool_result(reply))));
        });
        stream(frames)
    }
    fn control(
        &self,
        parts: &Parts,
        session: &str,
        owner: &str,
        endpoint: Endpoint,
        slot: OwnedSemaphorePermit,
    ) -> Response {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, s| s.touched.elapsed() < Duration::from_secs(300));
        let Some(s) = sessions.get_mut(session) else {
            return reject(404);
        };
        if s.owner != owner {
            return reject(403);
        }
        if parts.method == "DELETE" {
            sessions.remove(session);
            return reject(204);
        }
        if parts.method != "GET" {
            return reject(405);
        }
        if s.reverse.as_ref().is_some_and(|v| !v.is_closed()) {
            return reject(409);
        }
        let (tx, rx) = mpsc::channel(5);
        s.touched = Instant::now();
        s.reverse = Some(tx.clone());
        let session = session.to_string();
        tokio::spawn(async move {
            let _slot = slot;
            loop {
                tokio::select! {_=tx.closed()=>break,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
                let server = &endpoint.server;
                if server.stop.cancelled()
                    || !server
                        .agents
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&session)
                        .is_some_and(|s| s.touched.elapsed() < Duration::from_secs(300))
                {
                    break;
                }
                if endpoint
                    .invoke(&json!({"action":"session"}), Value::Null)
                    .await["ok"]
                    != true
                {
                    break;
                }
            }
            if let Some(s) = endpoint
                .server
                .agents
                .sessions
                .lock()
                .unwrap()
                .get_mut(&session)
                && s.reverse.as_ref().is_some_and(|v| v.same_channel(&tx))
            {
                s.reverse = None
            }
        });
        stream(rx)
    }
}
async fn stopped(stop: &Context) {
    while !stop.cancelled() {
        tokio::time::sleep(Duration::from_millis(250)).await
    }
}
fn valid_request(request: &Value) -> bool {
    request.as_object().is_some_and(|o| {
        o.iter().all(|(key, value)| match key.as_str() {
            "action" | "operation" | "pluginKey" | "requestId" => value.is_string(),
            "offset" => value.is_i64(),
            "input" => value.is_object(),
            _ => false,
        })
    })
}
