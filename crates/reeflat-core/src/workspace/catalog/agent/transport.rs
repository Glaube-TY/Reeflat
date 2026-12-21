use super::*;
use http_body_util::{BodyExt, Full};
use hyper::{
    Uri,
    body::{Bytes, Incoming},
    header::HeaderValue,
};
use hyper_util::{
    client::{
        legacy::{
            Client,
            connect::{
                Connect, HttpConnector,
                proxy::{SocksV5, Tunnel},
            },
        },
        proxy::matcher::Matcher,
    },
    rt::TokioExecutor,
};
use protocol::Request;
use std::cell::Cell;
use std::net::{IpAddr, TcpStream};
use tokio::runtime::Runtime;
const NETWORK: Error = Error("model_connection_failed");
const TOTAL: Error = Error("model_request_timeout");
const FIRST: Error = Error("model_first_response_timeout");
const IDLE: Error = Error("model_stream_idle");
#[expect(deprecated)]
fn tls() -> Result<rustls::ClientConfig> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| NETWORK)?
    .with_root_certificates(roots)
    .with_no_client_auth())
}
fn direct_tls(host: &str, port: u16, ips: &[IpAddr]) -> Result<bool> {
    let config = Arc::new(tls()?);
    probe_tls(host, port, ips, config)
}

fn probe_tls(
    host: &str,
    port: u16,
    ips: &[IpAddr],
    config: Arc<rustls::ClientConfig>,
) -> Result<bool> {
    let stop = Instant::now() + Duration::from_millis(1800);
    for ip in ips {
        let remaining = stop.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Ok(mut stream) = TcpStream::connect_timeout(&(*ip, port).into(), remaining) else {
            continue;
        };
        let left = stop.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        stream.set_read_timeout(Some(left)).map_err(|_| NETWORK)?;
        stream.set_write_timeout(Some(left)).map_err(|_| NETWORK)?;
        let mut client = rustls::ClientConnection::new(
            config.clone(),
            host.to_owned().try_into().map_err(|_| NETWORK)?,
        )
        .map_err(|_| NETWORK)?;
        match client.complete_io(&mut stream) {
            Ok(_) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => return Err(NETWORK),
            Err(_) => continue,
        }
    }
    Ok(false)
}
fn route(h: &Host, model: &Provider, url: &str) -> Result<Option<Uri>> {
    let mode = if model.proxy_mode == "inherit" || model.proxy_mode.is_empty() {
        ApplicationSettings::open(&h.options.settings)?.network_proxy(None)?
    } else {
        model.proxy_mode.clone()
    };
    if mode == "direct" || !url.starts_with("https://") {
        return Ok(None);
    }
    let host = model.host();
    let name = host.trim_end_matches('.');
    const RETIRED_SERVICE_HOST_SHA256: &str =
        "2d77f0e6eb4b3856244a7754d133cb49efa045df5c097191dc89f802a8a4cf86";
    if name == "api.reeflat.cn"
        || reeflat_contract::sha256(name.as_bytes()).map_err(|_| NETWORK)?
            == RETIRED_SERVICE_HOST_SHA256
        || [".local", ".localhost", ".internal", ".home.arpa"]
            .iter()
            .any(|end| name.ends_with(end))
        || !name.contains('.') && !name.starts_with('[')
    {
        return Ok(None);
    }
    let addresses =
        capabilities::provider_addresses(name, Instant::now() + Duration::from_millis(350))
            .unwrap_or_default();
    if !addresses.iter().all(capabilities::provider_public) {
        return Ok(None);
    }
    if mode == "manual" {
        return Ok(Some(model.proxy_url.parse().map_err(|_| NETWORK)?));
    }
    require(mode == "auto", NETWORK)?;
    let origin = url::Url::parse(url).map_err(|_| NETWORK)?;
    if direct_tls(
        name.trim_matches(['[', ']']),
        origin.port().unwrap_or(443),
        &addresses,
    )? {
        return Ok(None);
    }
    let proxy = if let Some(platform) = &h.options.platform {
        platform
            .provider_proxy(url)?
            .map(|raw| raw.parse().map_err(|_| NETWORK))
            .transpose()?
    } else {
        Matcher::from_env()
            .intercept(&url.parse().map_err(|_| NETWORK)?)
            .map(|proxy| proxy.uri().clone())
    };
    require(proxy.is_some(), NETWORK)?;
    Ok(proxy)
}
struct Budget {
    first: Duration,
    idle: Duration,
    total: Duration,
}
impl Budget {
    fn new(seconds: u64) -> Self {
        Self {
            first: Duration::from_secs(seconds.max(60)),
            idle: Duration::from_secs(seconds),
            total: Duration::from_secs(seconds.saturating_mul(4).clamp(120, 600)),
        }
    }
}
struct Clock<'a> {
    ctx: &'a Context,
    closed: &'a AtomicBool,
    deadline: Cell<(Instant, Error)>,
    idle: Option<Duration>,
}
impl Clock<'_> {
    fn progress(&self) {
        if let Some(idle) = self.idle {
            self.deadline.set((Instant::now() + idle, IDLE));
        }
    }
    async fn wait<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let (end, timeout) = self.deadline.get();
        tokio::pin!(work);
        loop {
            require(
                !self.ctx.cancelled() && !self.closed.load(Ordering::Acquire),
                DENIED,
            )?;
            let remaining = end.saturating_duration_since(Instant::now());
            require(!remaining.is_zero(), timeout)?;
            tokio::select! {
                result=&mut work=>return result,
                _=tokio::time::sleep(remaining.min(Duration::from_millis(40)))=>{}
            }
        }
    }
}
struct Body<'a> {
    clock: &'a Clock<'a>,
    runtime: &'a Runtime,
    body: Incoming,
    chunk: Bytes,
    failure: Option<Error>,
}
impl Read for Body<'_> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        while self.chunk.is_empty() {
            let frame = self.runtime.block_on(
                self.clock
                    .wait(async { self.body.frame().await.transpose().map_err(|_| NETWORK) }),
            );
            match frame {
                Ok(Some(frame)) => self.chunk = frame.into_data().unwrap_or_default(),
                Ok(None) => return Ok(0),
                Err(error) => {
                    self.failure = Some(error);
                    return Err(std::io::ErrorKind::ConnectionAborted.into());
                }
            }
        }
        let size = output.len().min(self.chunk.len());
        output[..size].copy_from_slice(&self.chunk.split_to(size));
        Ok(size)
    }
}
async fn exchange(
    connector: impl Connect + Clone + Send + Sync + 'static,
    outbound: hyper::Request<Full<Bytes>>,
) -> Result<hyper::Response<Incoming>> {
    Client::builder(TokioExecutor::new())
        .pool_max_idle_per_host(0)
        .retry_canceled_requests(false)
        .build(connector)
        .request(outbound)
        .await
        .map_err(|_| NETWORK)
}
async fn connect(
    proxy: Option<Uri>,
    outbound: hyper::Request<Full<Bytes>>,
) -> Result<hyper::Response<Incoming>> {
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls()?)
        .https_or_http()
        .enable_http1()
        .build();
    let Some(proxy) = proxy else {
        return exchange(https, outbound).await;
    };
    let secure = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls()?)
        .https_only()
        .enable_http1();
    match proxy.scheme_str() {
        Some("http" | "https") => {
            exchange(secure.wrap_connector(Tunnel::new(proxy, https)), outbound).await
        }
        Some("socks5" | "socks5h") => {
            let mut tcp = HttpConnector::new();
            tcp.enforce_http(false);
            let authority = proxy.authority().ok_or(NETWORK)?;
            let endpoint = if proxy.port_u16().is_none() {
                format!("http://{authority}:1080")
                    .parse()
                    .map_err(|_| NETWORK)?
            } else {
                proxy
            };
            exchange(secure.wrap_connector(SocksV5::new(endpoint, tcp)), outbound).await
        }
        _ => Err(NETWORK),
    }
}
pub(super) fn request(
    h: &Host,
    ctx: &Context,
    model: &Provider,
    key: &str,
    request: Option<Request>,
) -> Result<Value> {
    exchange_model(h, ctx, model, key, request, |_, _| {})
}
pub(super) fn exchange_model(
    h: &Host,
    ctx: &Context,
    model: &Provider,
    key: &str,
    request: Option<Request>,
    mut notify: impl FnMut(&str, usize) + Send,
) -> Result<Value> {
    ctx.check_current().map_err(|_| DENIED)?;
    let path = request.as_ref().map_or("/models", |r| r.path);
    let streaming = request.as_ref().is_some_and(|r| r.body["stream"] == true);
    #[cfg(test)]
    if let Some(body) = *h.providers.fixed_response.lock().unwrap() {
        require(
            path == "/responses"
                && streaming
                && model.host() == "api.openai.com"
                && request
                    .as_ref()
                    .is_some_and(|r| r.body["store"] == false && r.body["input"].is_array()),
            INVALID,
        )?;
        return read(
            path,
            200,
            "text/event-stream",
            true,
            body.as_bytes(),
            &mut notify,
        );
    }
    let url = format!("{}{path}", model.base_url);
    require((5..=600).contains(&model.timeout_seconds), MODEL)?;
    let budget = Budget::new(model.timeout_seconds);
    let clock = Clock {
        ctx,
        closed: &h.closed,
        deadline: Cell::new(if streaming {
            (Instant::now() + budget.first, FIRST)
        } else {
            (Instant::now() + budget.total, TOTAL)
        }),
        idle: streaming.then_some(budget.idle),
    };
    let proxy = route(h, model, &url).map_err(|_| {
        if path == "/models" {
            UNAVAILABLE
        } else {
            NETWORK
        }
    })?;
    let mut builder = hyper::Request::builder()
        .uri(url)
        .method(if request.is_some() { "POST" } else { "GET" })
        .header(
            "Accept",
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
        );
    if !key.is_empty() {
        let mut header =
            HeaderValue::from_bytes(format!("Bearer {key}").as_bytes()).map_err(|_| NETWORK)?;
        header.set_sensitive(true);
        builder = builder.header("Authorization", header);
    }
    let body = if let Some(r) = request {
        builder = builder.header("Content-Type", "application/json");
        serde_json::to_vec(&r.body)?
    } else {
        vec![]
    };
    let outbound = builder
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| NETWORK)?;
    ctx.check_current().map_err(|_| DENIED)?;
    let reply = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| NETWORK)?;
                let result = runtime
                    .block_on(clock.wait(connect(proxy, outbound)))
                    .and_then(|response| {
                        let status = response.status().as_u16();
                        let content = response
                            .headers()
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        let mut body = Body {
                            clock: &clock,
                            runtime: &runtime,
                            body: response.into_body(),
                            chunk: Bytes::new(),
                            failure: None,
                        };
                        let result = read(
                            path,
                            status,
                            &content,
                            streaming,
                            &mut body,
                            &mut |delta, tokens| {
                                clock.progress();
                                notify(delta, tokens)
                            },
                        );
                        match body.failure {
                            Some(NETWORK) if streaming => Err(protocol::INTERRUPTED),
                            Some(error) => Err(error),
                            None => result,
                        }
                    });
                runtime.shutdown_background();
                result
            })
            .map_err(|_| NETWORK)?
            .join()
            .map_err(|_| NETWORK)?
    });
    ctx.check_current().map_err(|_| DENIED)?;
    require(!h.closed.load(Ordering::Acquire), DENIED)?;
    if path == "/models" {
        reply.map_err(|e| if e == DENIED { DENIED } else { UNAVAILABLE })
    } else {
        reply
    }
}
pub(super) fn read(
    path: &str,
    status: u16,
    content: &str,
    streaming: bool,
    body: impl Read,
    progress: &mut dyn FnMut(&str, usize),
) -> Result<Value> {
    let directory = path == "/models";
    if directory && status != 200 {
        return Err(if matches!(status, 401 | 403) {
            DENIED
        } else {
            UNAVAILABLE
        });
    }
    if !directory && status != 200 {
        let value = if matches!(status, 400 | 422) {
            serde_json::from_reader(body.take(65536)).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        return Err(protocol::status(status, &value));
    }
    if streaming {
        require(
            !content.starts_with("application/json"),
            protocol::INVALID_REPLY,
        )?;
        return protocol::stream(path, std::io::BufReader::new(body), progress);
    }
    let mut raw = Vec::new();
    let limit = if directory { 1 << 20 } else { 4 << 20 };
    body.take(limit + 1)
        .read_to_end(&mut raw)
        .map_err(|_| NETWORK)?;
    if directory {
        require(raw.len() <= limit as usize, UNAVAILABLE)?;
        return serde_json::from_slice(&raw).map_err(|_| UNAVAILABLE);
    }
    protocol::parse_json(path, &raw)
}

#[test]
fn direct_tls_retries_disconnect_but_stops_on_invalid_certificate() -> Result<()> {
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
    let first = TcpListener::bind((Ipv6Addr::LOCALHOST, 0))?;
    let port = first.local_addr()?.port();
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let ips = [first.local_addr()?.ip(), second.local_addr()?.ip()];
    let host = "provider.invalid";
    let leaf = rcgen::generate_simple_self_signed(vec![host.into()]).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(leaf.cert.der().clone()).unwrap();
    #[expect(deprecated)]
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let trusted = rustls::ClientConfig::builder_with_provider(crypto.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut server = rustls::ServerConfig::builder_with_provider(crypto)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(leaf.signing_key.serialize_der()).into(),
        )
        .unwrap();
    server.send_tls13_tickets = 0;
    let server = Arc::new(server);
    let peer = std::thread::spawn(move || -> Result<()> {
        let accept = |listener: &TcpListener| -> Result<TcpStream> {
            listener.set_nonblocking(true)?;
            let end = Instant::now() + Duration::from_secs(4);
            loop {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_nonblocking(false)?;
                        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
                        return Ok(socket);
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end =>
                    {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => return Err(NETWORK),
                }
            }
        };
        drop(accept(&first)?);
        for _ in 0..2 {
            let mut socket = accept(&second)?;
            let mut connection = rustls::ServerConnection::new(server.clone()).unwrap();
            let _ = connection.complete_io(&mut socket);
        }
        assert!(matches!(first.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
        Ok(())
    });
    assert!(probe_tls(host, port, &ips, Arc::new(trusted))?);
    assert_eq!(direct_tls(host, port, &[ips[1], ips[0]]), Err(NETWORK));
    peer.join().unwrap()?;
    Ok(())
}

#[test]
fn provider_time_budgets_and_deadlines() -> Result<()> {
    for (timeout, first, total) in [(5, 60, 120), (45, 60, 180), (600, 600, 600)] {
        let budget = Budget::new(timeout);
        assert_eq!(
            (
                budget.first.as_secs(),
                budget.idle.as_secs(),
                budget.total.as_secs()
            ),
            (first, timeout, total)
        );
    }
    let ctx = Context::default();
    let closed = AtomicBool::new(false);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let short = Duration::from_millis(10);
    for error in [TOTAL, FIRST, IDLE] {
        let clock = Clock {
            ctx: &ctx,
            closed: &closed,
            deadline: Cell::new((
                Instant::now() + short,
                if error == TOTAL { TOTAL } else { FIRST },
            )),
            idle: Some(short),
        };
        if error == IDLE {
            clock.progress()
        }
        assert_eq!(
            runtime.block_on(clock.wait(std::future::pending::<Result<()>>())),
            Err(error)
        );
    }
    Ok(())
}

#[test]
fn local_tunnel_does_not_forward_supplier_credentials_or_retry() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    let peer = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    peer.set_nonblocking(true)?;
    let proxy = format!("http://{}", peer.local_addr()?).parse().unwrap();
    let secret = id()?;
    let mut credential = HeaderValue::from_str(&format!("Bearer {secret}")).unwrap();
    credential.set_sensitive(true);
    let request = hyper::Request::builder()
        .uri("https://provider.invalid/v1/models")
        .header("Authorization", credential)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let service = std::thread::spawn(move || -> Result<std::net::TcpListener> {
        let stop = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match peer.accept() {
                Ok((socket, _)) => break socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < stop => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => return Err(NETWORK),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(&socket);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        assert!(line.starts_with("CONNECT provider.invalid:443 "));
        loop {
            line.clear();
            assert!(reader.read_line(&mut line)? > 0);
            if line == "\r\n" {
                break;
            }
            assert!(
                !line.contains(&secret) && !line.to_ascii_lowercase().starts_with("authorization:")
            );
        }
        write!(
            socket,
            "HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n"
        )?;
        drop(socket);
        Ok(peer)
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    assert!(
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(6), connect(Some(proxy), request)).await
            })
            .unwrap()
            .is_err()
    );
    let listener = service.join().unwrap()?;
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    Ok(())
}

#[test]
fn proxy_selection_excludes_local_and_inherits_direct() -> Result<()> {
    let (_parent, host) = super::tests::fixture("windows")?;
    ApplicationSettings::open(&host.options.settings)?.network_proxy(Some("direct"))?;
    let manual = "http://127.0.0.1:8080";
    for mode in ["inherit", "direct", "auto", "manual"] {
        for url in [
            "https://[::1]",
            "https://127.0.0.1",
            "https://example.local",
            "http://127.0.0.1",
        ] {
            let provider: Provider =
                parse(json!({"baseUrl":url,"proxyMode":mode,"proxyUrl":manual}))?;
            assert!(route(&host, &provider, url)?.is_none());
        }
    }
    for mode in ["inherit", "direct", "manual"] {
        let url = "https://1.1.1.1";
        let provider: Provider = parse(json!({"baseUrl":url,"proxyMode":mode,"proxyUrl":manual}))?;
        let proxy = route(&host, &provider, url)?;
        assert_eq!(
            proxy,
            if mode == "manual" {
                Some(manual.parse().unwrap())
            } else {
                None
            }
        );
    }
    host.close();
    Ok(())
}
