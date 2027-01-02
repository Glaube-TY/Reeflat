use crate::public::{Public, call, document};
use axum::{
    Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use reeflat_contract::{broker::Context, wire};
use reeflat_core::workspace::{catalog::Host, sync::SyncHub};
use ring::hmac;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_stream::wrappers::ReceiverStream;
pub(crate) mod access;
use access::{Access, Attempts, NativePassword, Origins};
mod agent;
#[cfg(any(windows, target_os = "linux"))]
mod cache;
mod runs;
enum Upload {
    Attachment(reeflat_core::workspace::AttachmentWriter),
    Document(String),
    Extension(String),
    Difference,
}

struct DocumentBody {
    chunks: mpsc::Receiver<Option<Vec<u8>>>,
    current: io::Cursor<Vec<u8>>,
    complete: bool,
}

impl io::Read for DocumentBody {
    fn read(&mut self, destination: &mut [u8]) -> io::Result<usize> {
        while !self.complete && !destination.is_empty() {
            let count = io::Read::read(&mut self.current, destination)?;
            if count != 0 {
                return Ok(count);
            }
            match self.chunks.blocking_recv() {
                Some(Some(chunk)) => self.current = io::Cursor::new(chunk),
                Some(None) => self.complete = true,
                None => return Err(io::ErrorKind::UnexpectedEof.into()),
            }
        }
        Ok(0)
    }
}

pub struct Gateway {
    pub host: Option<Arc<Host>>,
    pub hub: Option<Arc<SyncHub>>,
    pub origin: String,
    pub bearer: String,
    pub password: String,
    pub api_enabled: bool,
    pub hub_enabled: bool,
}
pub(crate) struct Server {
    pub(crate) clients: Mutex<BTreeMap<String, crate::clients::Lease>>,
    pub(crate) config: Gateway,
    downloads: Mutex<BTreeMap<String, Download>>,
    transfers: Arc<Semaphore>,
    sessions: Mutex<BTreeMap<String, (Instant, String)>>,
    attempts: Mutex<Attempts>,
    access: Access,
    agents: agent::Agents,
    normal: Arc<Semaphore>,
    waiting: Arc<Semaphore>,
    events: Arc<Semaphore>,
    envelopes: Arc<Semaphore>,
    #[cfg(any(windows, target_os = "linux"))]
    cache_streams: Arc<Semaphore>,
    stop: Context,
}
impl Gateway {
    pub fn routes(self, stop: Context) -> Router {
        self.mount(stop, false)
    }
    pub(crate) fn mount(self, stop: Context, desktop: bool) -> Router {
        let origins = Origins::new(std::slice::from_ref(&self.origin)).ok();
        Router::new().fallback(dispatch).with_state(self.build(
            stop,
            desktop,
            Access::new(origins, None),
        ))
    }
    pub fn native(
        self,
        stop: Context,
        origins: Origins,
        password: NativePassword,
    ) -> (Router, access::NativeAccess) {
        let server = self.build(stop, false, Access::new(Some(origins), Some(password)));
        (
            Router::new().fallback(dispatch).with_state(server.clone()),
            access::NativeAccess(server),
        )
    }
    fn build(self, stop: Context, desktop: bool, access: Access) -> Arc<Server> {
        Arc::new(Server {
            agents: agent::Agents::new(desktop),
            config: self,
            clients: Mutex::default(),
            downloads: Mutex::default(),
            transfers: Arc::new(Semaphore::new(3)),
            sessions: Mutex::default(),
            attempts: Mutex::default(),
            access,
            normal: Arc::new(Semaphore::new(8)),
            waiting: Arc::new(Semaphore::new(16)),
            events: Arc::new(Semaphore::new(8)),
            envelopes: Arc::new(Semaphore::new(16)),
            #[cfg(any(windows, target_os = "linux"))]
            cache_streams: Arc::new(Semaphore::new(2)),
            stop,
        })
    }
}
fn current_ticket(ticket: &Option<(String, Instant)>, token: &str) -> bool {
    ticket.as_ref().is_some_and(|(expected, start)| {
        start.elapsed() < Duration::from_secs(120) && same(expected, token)
    })
}
#[test]
fn extension_ticket_expiry_does_not_slide() {
    let issued = Instant::now();
    assert!(current_ticket(&Some(("ticket".into(), issued)), "ticket"));
    assert!(!current_ticket(
        &Some(("ticket".into(), issued - Duration::from_secs(120))),
        "ticket"
    ));
}
fn same(expected: &str, value: &str) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, expected.as_bytes());
    !expected.is_empty()
        && hmac::verify(
            &key,
            value.as_bytes(),
            hmac::sign(&key, expected.as_bytes()).as_ref(),
        )
        .is_ok()
}
pub(crate) fn busy(delay: &'static str) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, delay)],
        "busy",
    )
        .into_response()
}
fn reject(code: u16) -> Response {
    StatusCode::from_u16(code).unwrap().into_response()
}
impl Server {
    fn issue(&self, client: Option<(&str, &str)>, origin: &str) -> Response {
        let mut bytes = [0u8; 32];
        if getrandom::fill(&mut bytes).is_err() {
            return reject(503);
        }
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        if let Some((owner, key)) = client {
            let mut leases = self.clients.lock().unwrap();
            let Some(lease) = leases.get_mut(key).filter(|v| v.owner == owner) else {
                return reject(403);
            };
            lease.extension_ticket = Some((token.clone(), Instant::now()));
        } else {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, (start, _)| start.elapsed() < Duration::from_secs(12 * 3600));
            if sessions.len() >= 128 {
                return busy("60");
            }
            sessions.insert(token.clone(), (Instant::now(), origin.to_owned()));
        }
        (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"token":token})),
        )
            .into_response()
    }
    fn authenticated(&self, bearer: &str) -> bool {
        self.sessions
            .lock()
            .unwrap()
            .get(bearer)
            .is_some_and(|(time, _)| time.elapsed() < Duration::from_secs(43200))
    }
    fn extension_access(&self, owner: &str, key: &str, id: Option<&str>, ticket: &str) -> bool {
        ticket.len() == 64
            && self.authenticated(owner)
            && self.clients.lock().unwrap().get(key).is_some_and(|lease| {
                lease.owner == owner
                    && Some(lease.id.as_str()) == id
                    && current_ticket(&lease.extension_ticket, ticket)
            })
    }
    async fn acquire(&self, path: &str) -> Option<OwnedSemaphorePermit> {
        let pool = match path {
            "/api/events" | "/api/agent/events" => &self.events,
            p if p.starts_with("/api/sync/") => &self.envelopes,
            _ => &self.normal,
        };
        if let Ok(slot) = pool.clone().try_acquire_owned() {
            return Some(slot);
        }
        if !Arc::ptr_eq(pool, &self.normal) {
            return None;
        }
        let _waiting = self.waiting.clone().try_acquire_owned().ok()?;
        tokio::time::timeout(Duration::from_millis(1500), pool.clone().acquire_owned())
            .await
            .ok()?
            .ok()
    }
}
async fn dispatch(State(server): State<Arc<Server>>, req: Request) -> Response {
    let path = req.uri().path();
    let streaming = server.access.native.is_some()
        && matches!(
            path,
            "/api/events" | "/api/agent/events" | "/api/attachments/download"
        );
    let mut revoked = server.access.revoked.subscribe();
    let response = dispatch_request(server, req).await;
    if !streaming || !response.status().is_success() {
        return response;
    }
    let (parts, body) = response.into_parts();
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        use tokio_stream::StreamExt;
        let mut source = body.into_data_stream();
        loop {
            tokio::select! {
             _=revoked.changed()=>break,
             _=tx.closed()=>break,
             item=source.next()=>{
               let Some(chunk)=item else{break};
               tokio::select!{_=revoked.changed()=>break, sent=tx.send(chunk)=>if sent.is_err(){break}}
             }
            }
        }
    });
    Response::from_parts(parts, Body::from_stream(ReceiverStream::new(rx)))
}
async fn dispatch_request(server: Arc<Server>, req: Request) -> Response {
    let (mut parts, body) = req.into_parts();
    let path = parts.uri.path();
    let cfg = &server.config;

    if server.stop.cancelled() {
        return reject(503);
    }
    let headers = &parts.headers;
    for name in [
        "host",
        "authorization",
        "origin",
        "content-type",
        "mcp-session-id",
        "mcp-protocol-version",
        "x-reeflat-context",
        "x-reeflat-document",
        "x-reeflat-extension-ticket",
        crate::clients::HEADER,
    ] {
        if headers.get_all(name).iter().count() > 1 {
            return reject(400);
        }
    }
    let field = |key: &str| {
        headers
            .get(key)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let Some(origins) = &server.access.origins else {
        return reject(403);
    };
    if access::forwarded(headers) || parts.uri.authority().is_some() {
        return reject(403);
    }
    let proxy = parts.extensions.remove::<access::ProxyOrigin>();
    let origin = match proxy
        .as_ref()
        .map(|v| v.0.as_str())
        .or_else(|| origins.select(headers))
    {
        Some(value) => value,
        None if cfg.hub_enabled
            && parts.method == "POST"
            && matches!(
                path,
                "/api/sync/header" | "/api/sync/sealed" | "/api/sync/transfer"
            )
            && !headers.contains_key("origin")
            && cfg
                .host
                .as_ref()
                .is_some_and(|host| host.matches_hub_address(field("host"))) =>
        {
            &cfg.origin
        }
        None => return reject(403),
    };
    let transport_allowed = reeflat_core::workspace::sync::service_origin(origin).is_ok();
    #[cfg(any(windows, target_os = "linux"))]
    if path == "/api/sync/cache" {
        return cache::upgrade(&server, origin, Request::from_parts(parts, body));
    }
    let sync = path.starts_with("/api/sync/");
    let reachability = path == "/api/sync/reachability"
        && cfg.host.as_ref().is_some_and(|host| {
            host.replication_mounted() && (host.hub_candidate() || cfg.hub_enabled)
        });
    if sync && !reachability && (!cfg.hub_enabled || cfg.hub.is_none() && cfg.host.is_none())
        || !sync && (!cfg.api_enabled || cfg.host.is_none())
    {
        return reject(404);
    }
    let bearer = field("authorization")
        .strip_prefix("Bearer ")
        .unwrap_or_default();
    let native = server.access.native.is_some();
    if server
        .sessions
        .lock()
        .unwrap()
        .get(bearer)
        .is_some_and(|(_, issued)| issued != origin)
    {
        return reject(403);
    }
    if native
        && !sync
        && !matches!(
            path,
            "/api/auth/login"
                | "/api/auth/logout"
                | "/api/auth/extensions"
                | "/api/auth/password"
                | "/api/views/client"
                | "/api/broker"
                | "/api/events"
                | "/api/agent/events"
                | "/api/documents/import"
        )
        && !path.starts_with("/api/attachments/")
    {
        return reject(404);
    }
    if matches!(path, "/api" | "/api/agent" | "/mcp/agent")
        || path == "/mcp" && bearer.starts_with("rf_agent_")
    {
        let mut response = server.agents.serve(&server, &parts, body, bearer).await;
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            header::HeaderValue::from_static("nosniff"),
        );
        return response;
    }
    if path.starts_with("/api/attachments/") || path == "/api/documents/import" {
        if parts.method != "POST" || field("origin") != origin || parts.uri.query().is_some() {
            return reject(403);
        }
        let Ok(slot) = server.transfers.clone().try_acquire_owned() else {
            return busy("1");
        };
        let host = cfg.host.as_ref().unwrap().clone();
        let media = field("content-type");
        if path == "/api/attachments/download" && media == "application/x-www-form-urlencoded" {
            let Ok(raw) = to_bytes(body, 128).await else {
                return reject(400);
            };
            let Ok(ticket) = std::str::from_utf8(&raw) else {
                return reject(400);
            };
            let Some(access) = server
                .downloads
                .lock()
                .unwrap()
                .remove(ticket.strip_prefix("ticket=").unwrap_or_default())
            else {
                return reject(403);
            };
            if access.created.elapsed() > Duration::from_secs(45)
                || !server.authenticated(&access.owner)
                || server.bind_client(&access.owner, &access.client).is_none()
            {
                return reject(403);
            }
            let (size, copy): (u64, Box<dyn FnOnce(&mut Chunks) -> bool + Send>) =
                if access.difference {
                    let Ok(mut source) = host.difference_source(&access.ticket) else {
                        return reject(410);
                    };
                    let Ok(info) = source.metadata() else {
                        return reject(410);
                    };
                    let size = info.len();
                    (
                        size,
                        Box::new(move |out| io::copy(&mut source, out).ok() == Some(size)),
                    )
                } else {
                    let Ok(mut reader) = host.take_attachment(&access.ticket) else {
                        return reject(410);
                    };
                    (
                        reader.size,
                        Box::new(move |out| reader.copy_verified(out).is_ok()),
                    )
                };
            let (tx, rx) = mpsc::channel(4);
            tokio::task::spawn_blocking(move || {
                let _slot = slot;
                let mut output = Chunks(tx);
                if !copy(&mut output) {
                    let _ = output
                        .0
                        .blocking_send(Err(io::ErrorKind::InvalidData.into()));
                }
            });
            return Response::builder()
                .header(header::CACHE_CONTROL, "no-store")
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, size)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .header(
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename*=UTF-8''{}", access.filename),
                )
                .body(Body::from_stream(ReceiverStream::new(rx)))
                .unwrap();
        }
        let client = field(crate::clients::HEADER);
        if !server.authenticated(bearer) || field("x-reeflat-context") != host.context() {
            return reject(403);
        }
        let Some((client_id, _)) = server.bind_client(bearer, client) else {
            return reject(403);
        };
        if path == "/api/attachments/paste" && media == "application/octet-stream" {
            let mut fields = field("x-reeflat-paste").split(':');
            let (Some(upload), Some(size), Some(offset), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return reject(400);
            };
            let Ok(bytes) = to_bytes(body, 512 << 10).await else {
                return reject(400);
            };
            if !server.authenticated(bearer) || server.bind_client(bearer, client).is_none() {
                return reject(403);
            }
            let client = client.to_owned();
            let (upload, size, offset) = (upload.to_owned(), size.to_owned(), offset.to_owned());
            return tokio::task::spawn_blocking(move || {
                let _slot = slot;
                host.paste_slice(&client, &upload, &size, &offset, &bytes)
                    .map(|value| Json(value).into_response())
                    .unwrap_or_else(|_| reject(422))
            })
            .await
            .unwrap_or_else(|_| reject(500));
        }
        if matches!(path, "/api/attachments/grant" | "/api/attachments/preview")
            && media == "application/json"
        {
            let Ok(raw) = to_bytes(body, 2048).await else {
                return reject(400);
            };
            let Ok(input) = wire::decode_value(&raw) else {
                return reject(400);
            };
            let Some(ticket) = input["ticket"]
                .as_str()
                .filter(|id| reeflat_contract::identity::is_id(id))
            else {
                return reject(400);
            };
            if path == "/api/attachments/preview" {
                let Ok(source) = host.take_attachment(ticket) else {
                    return reject(410);
                };
                return tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    source
                        .preview(input["image"] == true)
                        .map(|value| Json(value).into_response())
                        .unwrap_or_else(|_| reject(422))
                })
                .await
                .unwrap_or_else(|_| reject(500));
            }
            let Some(name) = input["name"].as_str().filter(|n| {
                !n.is_empty()
                    && n.len() <= 512
                    && !n.contains(['/', '\\'])
                    && !n.chars().any(char::is_control)
            }) else {
                return reject(400);
            };
            let difference = input["kind"] == "difference";
            if difference
                && (name != format!("{ticket}.zip") || host.difference_source(ticket).is_err())
            {
                return reject(403);
            }
            let filename = name.bytes().map(|byte| format!("%{byte:02X}")).collect();
            let Ok(key) = reeflat_contract::ordered_id() else {
                return reject(500);
            };
            let mut grants = server.downloads.lock().unwrap();
            grants.retain(|_, grant| grant.created.elapsed() < Duration::from_secs(45));
            if grants.len() >= 128 {
                return busy("1");
            }
            grants.insert(
                key.clone(),
                Download {
                    created: Instant::now(),
                    ticket: ticket.to_owned(),
                    owner: bearer.to_owned(),
                    client: client.to_owned(),
                    filename,
                    difference,
                },
            );
            return Json(json!({"ticket":key})).into_response();
        }
        if path == "/api/attachments/capacity" && media == "text/plain" {
            let Ok(bytes) = to_bytes(body, 19).await else {
                return reject(400);
            };
            let Some(size) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(reeflat_core::workspace::attachment_length)
            else {
                return reject(400);
            };
            let Ok(writer) = host.attachment_writer(Some(size)) else {
                return reject(400);
            };
            return Json(writer.shortage().unwrap_or_else(|| json!({}))).into_response();
        }
        let document = path == "/api/documents/import";
        let difference = path == "/api/attachments/difference";
        let extension = path == "/api/attachments/extension";
        if !document && !difference && !extension && path != "/api/attachments/upload"
            || media != "application/octet-stream"
        {
            return reject(415);
        }
        let Some(size) = reeflat_core::workspace::attachment_length(field("content-length")) else {
            return reject(411);
        };
        let authorized = || {
            server.extension_access(
                bearer,
                client,
                Some(&client_id),
                field("x-reeflat-extension-ticket"),
            )
        };
        let upload = if extension {
            if !authorized() {
                return reject(403);
            }
            Upload::Extension(client_id.clone())
        } else if difference {
            Upload::Difference
        } else if document {
            let Ok(name) =
                percent_encoding::percent_decode_str(field("x-reeflat-document")).decode_utf8()
            else {
                return reject(400);
            };
            Upload::Document(name.into_owned())
        } else {
            let Ok(writer) = host.attachment_writer(Some(size)) else {
                return reject(400);
            };
            if let Some(detail) = writer.shortage() {
                return (StatusCode::INSUFFICIENT_STORAGE, Json(detail)).into_response();
            }
            Upload::Attachment(writer)
        };
        const WRITE_SIZE: usize = 256 * 1024;
        let (tx, mut rx) = mpsc::channel::<Option<Vec<u8>>>(8);
        let mut buffer = Vec::with_capacity(WRITE_SIZE);
        let pending = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let mut writer = match upload {
                Upload::Attachment(writer) => writer,
                transfer => {
                    let mut body = DocumentBody {
                        chunks: rx,
                        current: io::Cursor::new(Vec::new()),
                        complete: false,
                    };
                    let staged = match transfer {
                        Upload::Document(name) => host.stage_note(&name, Some(size), &mut body),
                        Upload::Extension(id) => host.stage_extension(&id, Some(size), &mut body),
                        Upload::Difference => host.receive_difference(&mut body, size, |_, _| true),
                        Upload::Attachment(_) => unreachable!(),
                    };
                    return match staged {
                        Ok(receipt) if body.complete => {
                            ([(header::CACHE_CONTROL, "no-store")], Json(receipt)).into_response()
                        }
                        Ok(_) => reject(400),
                        Err(error) => (
                            StatusCode::UNPROCESSABLE_ENTITY,
                            Json(json!({"error":error.0})),
                        )
                            .into_response(),
                    };
                }
            };
            while let Some(part) = rx.blocking_recv() {
                match part {
                    Some(bytes) => {
                        if writer.append(&bytes).is_err() {
                            return reject(507);
                        }
                    }
                    None => {
                        return writer
                            .finish()
                            .map(|value| Json(value).into_response())
                            .unwrap_or_else(|_| reject(409));
                    }
                }
            }
            reject(400)
        });
        use tokio_stream::StreamExt;
        let mut stream = body.into_data_stream();
        loop {
            match tokio::time::timeout(Duration::from_secs(30), stream.next()).await {
                Ok(Some(Ok(bytes))) => {
                    let mut remaining = &bytes[..];
                    while !remaining.is_empty() {
                        let count = remaining.len().min(WRITE_SIZE - buffer.len());
                        buffer.extend_from_slice(&remaining[..count]);
                        remaining = &remaining[count..];
                        if buffer.len() == WRITE_SIZE {
                            if tx.send(Some(buffer)).await.is_err() {
                                return pending.await.unwrap_or_else(|_| reject(500));
                            }
                            buffer = Vec::with_capacity(WRITE_SIZE);
                        }
                    }
                }
                Ok(None) => {
                    if !buffer.is_empty() && tx.send(Some(buffer)).await.is_err() {
                        break;
                    }
                    if !server.authenticated(bearer)
                        || server.bind_client(bearer, client).is_none()
                        || extension && !authorized()
                    {
                        return reject(403);
                    }
                    let _ = tx.send(None).await;
                    break;
                }
                _ => return reject(400),
            }
        }
        let response = pending.await.unwrap_or_else(|_| reject(500));
        if extension && !authorized() {
            return reject(403);
        }
        return response;
    }
    let stream = path == "/api/agent/events";
    let client_path = path == "/api/views/client";
    if !(client_path && parts.method == "DELETE"
        || matches!(parts.method.as_str(), "GET" | "POST")
        || parts.method == "PUT" && path.starts_with("/api/sync/blobs/"))
    {
        return reject(405);
    }
    if parts.method == "POST"
        && !client_path
        && !sync
        && !field("content-type")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    {
        return reject(415);
    }
    let login = path == "/api/auth/login";
    let recheck = path == "/api/auth/extensions";
    let change = native && path == "/api/auth/password";
    let docs = (path == "/api/docs" || path.starts_with("/api/docs/")) && parts.method == "GET";

    let browser = server.authenticated(bearer);
    if !sync && !login && !docs && !browser && (stream || !same(&cfg.bearer, bearer)) {
        return reject(401);
    }
    if docs {
        let (media, content, compressed): (&str, &[u8], bool) = match path {
            "/api/docs" | "/api/docs/" => (
                "text/html; charset=utf-8",
                include_bytes!("docs.html"),
                false,
            ),
            "/api/docs/bootstrap.js" => (
                "text/javascript; charset=utf-8",
                include_bytes!("docs/bootstrap.js"),
                false,
            ),
            "/api/docs/swagger-ui-bundle.js" => (
                "text/javascript",
                include_bytes!("docs/swagger-ui-bundle.js.gz"),
                true,
            ),
            "/api/docs/swagger-ui.css" => {
                ("text/css", include_bytes!("docs/swagger-ui.css.gz"), true)
            }
            _ => return reject(404),
        };
        let mut output=Response::builder().header(header::CONTENT_TYPE,media).header(header::REFERRER_POLICY,"no-referrer").header(header::CACHE_CONTROL,"no-store").header(header::CONTENT_SECURITY_POLICY,"default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'");
        if compressed {
            output = output.header(header::CONTENT_ENCODING, "gzip")
        }
        return output.body(Body::from(content)).unwrap();
    }
    if path == "/api/events" && headers.contains_key("last-event-id") {
        return reject(409);
    }
    let mobile = match field("x-reeflat-view-mode") {
        "desktop" => false,
        "mobile" => true,
        _ => {
            field("sec-ch-ua-mobile") == "?1"
                || field("user-agent").to_ascii_lowercase().contains("mobile")
        }
    };
    let client_key = field(crate::clients::HEADER);
    if client_path {
        if !browser
            || !mobile && field("x-reeflat-view-mode") != "desktop"
            || parts.uri.query().is_some()
            || !matches!(to_bytes(body,0).await,Ok(bytes) if bytes.is_empty())
        {
            return reject(403);
        }
        return match parts.method.as_str() {
            "POST" => {
                let host = cfg.host.as_ref().unwrap();
                let Ok(seed) = host.appearance_seed() else {
                    return reject(503);
                };
                let mut response = server.client(bearer, mobile);
                for (name, value) in [
                    ("x-reeflat-context", host.context()),
                    (
                        "x-reeflat-safe",
                        if seed["safe"] == false { "0" } else { "1" },
                    ),
                    (
                        "x-reeflat-safe-mode",
                        if seed["safeMode"] == false { "0" } else { "1" },
                    ),
                    ("x-reeflat-theme", seed["theme"].as_str().unwrap_or("")),
                ] {
                    if let Ok(header) = value.parse() {
                        response.headers_mut().insert(name, header);
                    }
                }
                response
            }
            "DELETE" => {
                server.retire(bearer, Some(client_key));
                reject(204)
            }
            _ => reject(405),
        };
    }
    let Some(slot) = server.acquire(path).await else {
        return busy("1");
    };
    let limit = if change {
        20000
    } else if login || recheck {
        6400
    } else if path == "/api/sync/reachability" {
        4096
    } else if stream || path == "/api/events" {
        16384
    } else if sync {
        reeflat_core::workspace::sync::WIRE_LIMIT
    } else {
        wire::FRAME
    };
    let raw = match tokio::time::timeout(Duration::from_secs(30), to_bytes(body, limit)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) if stream => return runs::invalid(),
        Ok(Err(_)) => return reject(413),
        Err(_) => return reject(408),
    };
    if sync {
        let host = cfg.host.clone();
        let standalone = cfg.hub.clone();
        let auth = field("authorization").to_owned();
        let method = parts.method;
        let uri = parts.uri;
        return tokio::task::spawn_blocking(move || {
            let ms = reeflat_contract::now_ms() as i64;
            let target = uri.path_and_query().unwrap().as_str();
            let response = if let Some(host) = host {
                if method != "POST"
                    || !matches!(
                        target,
                        "/api/sync/sealed"
                            | "/api/sync/header"
                            | "/api/sync/transfer"
                            | "/api/sync/reachability"
                    )
                    || !auth.is_empty()
                {
                    return reject(426);
                }
                let response = if target == "/api/sync/header" {
                    host.sealed_header(&raw)
                } else if target == "/api/sync/reachability" {
                    host.sealed_reachability(&raw)
                } else if target == "/api/sync/transfer" {
                    host.receive_space(&raw)
                } else {
                    host.sealed_request(&raw, ms)
                };
                match response {
                    Ok(reply) => reply,
                    Err(reeflat_core::workspace::sync::VERSION) => return reject(426),
                    Err(_) => return reject(403),
                }
            } else if let Some(hub) = standalone {
                hub.serve(method.as_str(), target, &auth, &raw, transport_allowed, ms)
            } else {
                return reject(401);
            };
            let body = if let Some(stream) = response.stream {
                let (tx, rx) = mpsc::channel(2);
                tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    let mut out = Chunks(tx);
                    if stream(&mut out).is_err() {
                        let _ = out
                            .0
                            .blocking_send(Err(io::ErrorKind::UnexpectedEof.into()));
                    }
                });
                Body::from_stream(ReceiverStream::new(rx))
            } else {
                Body::from(response.body)
            };
            Response::builder()
                .status(response.status)
                .header(header::CONTENT_TYPE, response.media)
                .body(body)
                .unwrap()
        })
        .await
        .unwrap_or_else(|_| reject(500));
    }
    if stream {
        if parts.method != "POST" {
            return reject(405);
        }
        return runs::start(server.clone(), bearer.to_owned(), &raw, slot).await;
    }
    let input = if parts.method == "GET" {
        Value::Null
    } else {
        match wire::decode_value(&raw) {
            Ok(body) => body,
            Err(_) => return reject(400),
        }
    };
    let ip = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.ip())
        .unwrap_or(std::net::Ipv4Addr::LOCALHOST.into());
    if change {
        if parts.method != "POST"
            || !browser
            || field("origin") != origin
            || parts.uri.query().is_some()
        {
            return reject(403);
        }
        return server
            .authenticate(ip, &input, None, origin, Some(bearer))
            .await;
    }
    if login {
        return if parts.method == "POST"
            && (native && field("origin") == origin && parts.uri.query().is_none()
                || !cfg.password.is_empty())
        {
            server.authenticate(ip, &input, None, origin, None).await
        } else {
            reject(404)
        };
    }
    if recheck {
        if !browser
            || parts.method != "POST"
            || !native && cfg.password.is_empty()
            || parts.uri.query().is_some()
            || field("origin") != origin
            || field("x-reeflat-context") != cfg.host.as_ref().unwrap().context()
            || server.bind_client(bearer, client_key).is_none()
        {
            return reject(403);
        }
        return server
            .authenticate(ip, &input, Some((bearer, client_key)), origin, None)
            .await;
    }
    if browser && path == "/api/auth/logout" && parts.method == "POST" {
        server.sessions.lock().unwrap().remove(bearer);
        server.retire(bearer, None);
        return reject(204);
    }
    let api = cfg.host.as_ref().unwrap().api();
    let query = url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect::<BTreeMap<_, _>>();
    let mut ctx = server.stop.child();
    let transport = if path.starts_with("/mcp") {
        "mcp"
    } else if path == "/api/catalog" {
        query.get("transport").map_or("http", String::as_str)
    } else {
        "http"
    };
    if !matches!(transport, "http" | "mcp") {
        return reject(400);
    }
    ctx.transport = transport.into();
    ctx.browser_session = browser && matches!(path, "/api/broker" | "/api/events");
    ctx.secure_browser = ctx.browser_session
        && access::secure_browser(native, proxy.as_ref(), origin, field("origin"));
    let mut active = None;
    if !client_key.is_empty() {
        if !browser || path != "/api/broker" {
            return reject(403);
        }
        let Some((id, mobile)) = server.bind_client(bearer, client_key) else {
            return reject(410);
        };
        active = Some(crate::clients::Active(
            server.clone(),
            client_key.into(),
            id.clone(),
        ));
        ctx.view_client = Some(id);
        ctx.browser_desktop = !mobile;
        let ticket = field("x-reeflat-extension-ticket");
        if ticket.len() == 64
            && field("origin") == origin
            && field("x-reeflat-context") == cfg.host.as_ref().unwrap().context()
        {
            let owner = bearer.to_owned();
            let key = client_key.to_owned();
            let token = ticket.to_owned();
            let service = server.clone();
            ctx.extension_admin = Some(Arc::new(move |ctx| {
                if service.extension_access(&owner, &key, ctx.view_client.as_deref(), &token) {
                    Ok(())
                } else {
                    Err(reeflat_contract::broker::Failure::Storage("forbidden"))
                }
            }));
        }
        if matches!(
            input["operationId"].as_str(),
            Some("platform.settings.shared.read" | "platform.settings.shared.change")
        ) && field("x-reeflat-context") != cfg.host.as_ref().unwrap().context()
        {
            return reject(409);
        }
    }
    let scope = path.strip_prefix("/mcp/plugins/").unwrap_or_default();
    let Ok(scope) = percent_encoding::percent_decode_str(scope).decode_utf8() else {
        return reject(400);
    };
    if path.starts_with("/mcp/plugins/") && !reeflat_contract::schema::plugin_key(&scope) {
        return reject(404);
    }
    if path == "/api/events" && parts.method == "POST" {
        return events(api, ctx, input, slot);
    }
    let origin = origin.to_owned();
    let route = path.to_owned();
    let scope = scope.into_owned();
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let _active = active;
        let public = Public {
            api: &api,
            ctx: &ctx,
            scope: &scope,
        };
        let result = match (parts.method.as_str(), route.as_str()) {
            ("GET", "/api/catalog") => {
                public.catalog(query.get("plugin").map_or("", String::as_str))
            }
            ("GET", "/api/openapi.json") => document(&public.operations(), &origin),
            ("POST", "/mcp") => public.mcp(&input),
            ("POST", _) if !scope.is_empty() => public.mcp(&input),
            ("POST", _) if route.starts_with("/api/operations/") => {
                let Ok(operation) =
                    percent_encoding::percent_decode_str(&route["/api/operations/".len()..])
                        .decode_utf8()
                else {
                    return reject(400);
                };
                public.invoke(&operation, &input)
            }
            ("POST", "/api/broker") if browser => {
                if input.get("transport").is_some() {
                    return reject(400);
                }
                json!(api.handle_frame(&ctx, &raw))
            }
            _ => return reject(404),
        };
        ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response()
    })
    .await
    .unwrap_or_else(|_| reject(500))
}
struct Download {
    owner: String,
    client: String,
    created: Instant,
    ticket: String,
    filename: String,
    difference: bool,
}
struct Chunks(mpsc::Sender<io::Result<Bytes>>);
impl Write for Chunks {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(65536);
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(&bytes[..n])))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn events(
    api: reeflat_contract::broker::Broker,
    ctx: Context,
    input: Value,
    slot: OwnedSemaphorePermit,
) -> Response {
    let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(2);
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let mut receipt = call(&api, &ctx, "platform.events.subscribe", &input);
        let id = receipt["result"]["subscriptionId"].clone();
        while !ctx.cancelled() && !tx.is_closed() {
            let result = &receipt["result"];
            if receipt["ok"] != true {
                let _ = tx.blocking_send(Ok(Bytes::from(format!(
                    "event: error\ndata: {receipt}\n\n"
                ))));
                break;
            }
            if tx
                .blocking_send(Ok(Bytes::from(format!(
                    "event: {}\ndata: {result}\n\n",
                    result["kind"].as_str().unwrap_or("message")
                ))))
                .is_err()
            {
                break;
            }
            receipt = call(
                &api,
                &ctx,
                "platform.events.next",
                &json!({"subscriptionId":id,"afterSequence":result["sequence"],"waitMs":1000}),
            )
        }
        if !id.is_null() {
            let mut close = Context::default();
            close.transport = ctx.transport;
            call(
                &api,
                &close,
                "platform.events.close",
                &json!({"subscriptionId":id}),
            );
        }
    });
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(ReceiverStream::new(rx)),
    )
        .into_response()
}
