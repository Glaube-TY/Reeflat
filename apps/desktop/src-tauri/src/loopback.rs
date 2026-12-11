use crate::{accepted, Sidecar};
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    header, Method, Request, Response, StatusCode,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{convert::Infallible, fmt::Write, net::Ipv4Addr, time::Duration};
use tauri::AppHandle;
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

const GUARD: &str = "x-reeflat-desktop-guard";
const PROOF: &str = "x-reeflat-desktop-proof";
const BODY_LIMIT: usize = 6 * 1024 * 1024;
type Body = UnsyncBoxBody<Bytes, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Default)]
pub struct LocalApi {
    binding: Option<Binding>,
}

struct Binding {
    state: String,
    origin: String,
    listener: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl LocalApi {
    pub async fn reconcile(
        &mut self,
        app: &AppHandle,
        kernel: &Sidecar,
        settings: &Value,
    ) -> Value {
        let enabled = settings["enabled"] == true;
        let port = settings["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok());
        let state = settings["state"].as_str().unwrap_or_default();
        let mut error = "";
        if self
            .binding
            .as_ref()
            .is_some_and(|binding| !enabled || binding.state != state)
        {
            self.binding.take();
            kernel.invoke("native.desktop-http.close", json!({})).await;
        }
        if enabled && self.binding.is_none() {
            match port {
                Some(port) => match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                    Ok(listener) => {
                        let guard = format!(
                            "{}{}",
                            uuid::Uuid::new_v4().simple(),
                            uuid::Uuid::new_v4().simple()
                        );
                        let reply = kernel
                            .invoke("native.desktop-http.open", json!({"guard":guard}))
                            .await;
                        match (
                            listener.local_addr(),
                            reply["result"]
                                .as_u64()
                                .and_then(|port| u16::try_from(port).ok()),
                        ) {
                            (Ok(address), Some(upstream)) if reply["ok"] == true => {
                                let origin = format!("http://{}", address);
                                let task = tauri::async_runtime::spawn(serve(
                                    app.clone(),
                                    listener,
                                    origin.clone(),
                                    upstream,
                                    guard,
                                ));
                                self.binding = Some(Binding {
                                    state: state.to_owned(),
                                    origin,
                                    listener: task,
                                });
                            }
                            _ => error = "api_unavailable",
                        }
                    }
                    Err(_) => error = "port_unavailable",
                },
                None => error = "api_unavailable",
            }
        }
        accepted(
            json!({"enabled":enabled,"remoteEnabled":settings["remoteEnabled"],"port":settings["port"],"url":self.origin(),"error":error}),
        )
    }

    pub fn origin(&self) -> &str {
        self.binding.as_ref().map_or("", |binding| &binding.origin)
    }

    pub fn stop(&mut self) {
        self.binding.take();
    }
}

async fn serve(
    app: AppHandle,
    listener: TcpListener,
    origin: String,
    upstream: u16,
    guard: String,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = connections.join_next(), if !connections.is_empty() => (),
            socket = listener.accept(), if connections.len() < 24 => {
                let Ok((socket, _)) = socket else { break };
                let (app, origin, guard) = (app.clone(), origin.clone(), guard.clone());
                connections.spawn(async move {
                    let service = hyper::service::service_fn(move |request| {
                        serve_request(app.clone(), origin.clone(), upstream, guard.clone(), request)
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .keep_alive(false)
                        .max_headers(64)
                        .max_buf_size(24 * 1024)
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5))
                        .serve_connection(TokioIo::new(socket), service)
                        .await;
                });
            }
        }
    }
}

fn response(status: StatusCode, body: impl Into<Bytes>, kind: &str) -> Response<Body> {
    let mut reply = Response::new(
        Full::new(body.into())
            .map_err(|never| match never {})
            .boxed_unsync(),
    );
    *reply.status_mut() = status;
    reply
        .headers_mut()
        .insert(header::CONTENT_TYPE, kind.parse().unwrap());
    reply
}

fn failure(status: StatusCode) -> Response<Body> {
    response(
        status,
        status.canonical_reason().unwrap_or("Unavailable"),
        "text/plain; charset=utf-8",
    )
}

fn allowed<T>(request: &Request<T>, origin: &str) -> bool {
    let headers = request.headers();
    request.uri().scheme().is_none()
        && request.uri().authority().is_none()
        && headers.get_all(header::HOST).iter().count() == 1
        && headers
            .get(header::HOST)
            .is_some_and(|host| host.as_bytes() == &origin.as_bytes()[7..])
        && headers.get_all(header::ORIGIN).iter().count() <= 1
        && headers
            .get(header::ORIGIN)
            .is_none_or(|site| site == origin)
        && headers.get_all(header::AUTHORIZATION).iter().count() <= 1
}

async fn serve_request(
    app: AppHandle,
    origin: String,
    upstream: u16,
    guard: String,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let path = request.uri().path();
    let docs = if request.method() == Method::GET {
        match path {
            "/api/docs" | "/api/docs/" => Some(("api/docs/index.html", "text/html; charset=utf-8")),
            "/api/docs/bootstrap.js" => {
                Some(("api/docs/bootstrap.js", "text/javascript; charset=utf-8"))
            }
            "/api/docs/swagger-ui-bundle.js" => Some((
                "api/docs/swagger-ui-bundle.js",
                "text/javascript; charset=utf-8",
            )),
            "/api/docs/swagger-ui.css" => {
                Some(("api/docs/swagger-ui.css", "text/css; charset=utf-8"))
            }
            "/api/docs/THIRD_PARTY_NOTICES.txt" => Some((
                "api/docs/THIRD_PARTY_NOTICES.txt",
                "text/plain; charset=utf-8",
            )),
            _ => None,
        }
    } else {
        None
    };
    let mut reply = if !allowed(&request, &origin) {
        failure(StatusCode::FORBIDDEN)
    } else if let Some((asset, kind)) = docs {
        app.asset_resolver().get(asset.into()).map_or_else(
            || failure(StatusCode::NOT_FOUND),
            |asset| response(StatusCode::OK, asset.bytes, kind),
        )
    } else if matches!(
        path,
        "/api"
            | "/api/broker"
            | "/api/observed"
            | "/api/events"
            | "/api/catalog"
            | "/api/operations"
            | "/api/openapi.json"
            | "/api/agent"
            | "/api/agent/events"
            | "/mcp"
            | "/mcp/agent"
    ) || path.starts_with("/api/operations/")
        || path.starts_with("/mcp/plugins/")
    {
        forward(request, upstream, guard).await
    } else {
        failure(StatusCode::NOT_FOUND)
    };
    let headers = reply.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY, if docs.is_some() {
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    } else { "default-src 'none'; frame-ancestors 'none'" }.parse().unwrap());
    Ok(reply)
}

struct CancelUpstream(tokio::task::JoinHandle<()>);

impl Drop for CancelUpstream {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn forward(request: Request<Incoming>, upstream: u16, guard: String) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let body = match timeout(
        Duration::from_secs(30),
        Limited::new(body, BODY_LIMIT).collect(),
    )
    .await
    {
        Err(_) => return failure(StatusCode::REQUEST_TIMEOUT),
        Ok(Err(_)) => return failure(StatusCode::PAYLOAD_TOO_LARGE),
        Ok(Ok(body)) => body.to_bytes(),
    };
    let Ok(Ok(socket)) = timeout(
        Duration::from_secs(2),
        TcpStream::connect((Ipv4Addr::LOCALHOST, upstream)),
    )
    .await
    else {
        return failure(StatusCode::SERVICE_UNAVAILABLE);
    };
    let Ok((mut send, connection)) =
        hyper::client::conn::http1::handshake(TokioIo::new(socket)).await
    else {
        return failure(StatusCode::BAD_GATEWAY);
    };
    let cancel = CancelUpstream(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let mut expected = String::with_capacity(64);
    for byte in Sha256::digest(format!("{guard}:{nonce}")) {
        write!(expected, "{byte:02x}").unwrap();
    }
    let mut handshake = Request::new(Full::new(Bytes::new()));
    *handshake.uri_mut() = format!("/_desktop/verify/{nonce}").parse().unwrap();
    handshake.headers_mut().insert(
        header::HOST,
        format!("127.0.0.1:{upstream}").parse().unwrap(),
    );
    let Ok(Ok(proof)) = timeout(Duration::from_secs(2), send.send_request(handshake)).await else {
        return failure(StatusCode::BAD_GATEWAY);
    };
    if proof.status() != StatusCode::NO_CONTENT
        || proof
            .headers()
            .get(PROOF)
            .is_none_or(|value| value != expected.as_str())
    {
        return failure(StatusCode::BAD_GATEWAY);
    }
    let mut request = Request::new(Full::new(body));
    *request.method_mut() = parts.method;
    *request.uri_mut() = parts.uri;
    for name in [
        "host",
        "origin",
        "accept",
        "authorization",
        "content-type",
        "last-event-id",
        "mcp-session-id",
        "mcp-protocol-version",
        "mcp-method",
        "mcp-name",
    ] {
        for value in parts.headers.get_all(name) {
            request.headers_mut().append(name, value.clone());
        }
    }
    for (name, value) in &parts.headers {
        if name.as_str().starts_with("mcp-param-") {
            request.headers_mut().append(name, value.clone());
        }
    }
    request.headers_mut().insert(GUARD, guard.parse().unwrap());
    request
        .headers_mut()
        .insert(header::CONNECTION, "close".parse().unwrap());
    match send.send_request(request).await {
        Ok(reply) => {
            let (mut parts, body) = reply.into_parts();
            parts.headers.remove(header::CONNECTION);
            if parts
                .headers
                .get(header::CONTENT_TYPE)
                .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"))
            {
                let body = body
                    .map_err(Into::into)
                    .with_trailers(async move {
                        drop(cancel);
                        None
                    })
                    .boxed_unsync();
                Response::from_parts(parts, body)
            } else {
                match Limited::new(body, BODY_LIMIT).collect().await {
                    Ok(body) => Response::from_parts(
                        parts,
                        Full::new(body.to_bytes())
                            .map_err(|never| match never {})
                            .boxed_unsync(),
                    ),
                    Err(_) => failure(StatusCode::BAD_GATEWAY),
                }
            }
        }
        Err(_) => failure(StatusCode::BAD_GATEWAY),
    }
}
