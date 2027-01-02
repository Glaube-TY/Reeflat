use super::*;
pub(super) fn upgrade(server: &Server, origin: &str, request: Request) -> Response {
    let cfg = &server.config;
    if server.access.native.is_some()
        && !request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .is_some_and(|peer| matches!(peer.ip(),std::net::IpAddr::V4(ip) if ip.is_private()))
    {
        return reject(403);
    }
    let Some(ip) = cache_address(origin, &request) else {
        return reject(403);
    };
    let Some(host) = cfg
        .host
        .as_ref()
        .filter(|host| (cfg.hub_enabled || host.hub_candidate()) && host.provides_bucket_cache())
        .cloned()
    else {
        return reject(404);
    };
    upgrade_cache(
        request,
        &server.cache_streams,
        &server.stop,
        move |socket| {
            if host.provides_bucket_cache() {
                let _ = host.serve_bucket_stream(socket, ip);
            }
        },
    )
}
const CACHE_PROTOCOL: &str = "reeflat-cache-v1";
const CACHE_IDLE: Duration = Duration::from_secs(3);

fn cache_address(origin: &str, request: &Request) -> Option<std::net::Ipv4Addr> {
    use axum::{body::HttpBody, http::Version};
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))?;
    let headers = request.headers();
    if request.method() != "POST"
        || request.version() != Version::HTTP_11
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
        || request.uri().query().is_some()
        || headers.len() != 4
        || headers.get(header::HOST)? != authority
        || headers.get(header::CONTENT_LENGTH)? != "0"
        || !headers
            .get(header::CONNECTION)?
            .as_bytes()
            .eq_ignore_ascii_case(b"Upgrade")
        || headers.get(header::UPGRADE)? != CACHE_PROTOCOL
        || !request.body().is_end_stream()
    {
        return None;
    }
    let ip = match authority.parse::<std::net::SocketAddrV4>() {
        Ok(socket) if socket.port() != 0 => *socket.ip(),
        _ => authority.parse().ok()?,
    };
    ip.is_private().then_some(ip)
}

struct CacheSocket {
    stream: hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>,
    stop: Context,
    deadline: Instant,
}
fn cache_io<T>(
    stop: &Context,
    deadline: Instant,
    operation: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    let now = Instant::now();
    if stop.cancelled() {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    if now >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    tokio::runtime::Handle::current().block_on(async {
        tokio::time::timeout_at(deadline.min(now + CACHE_IDLE).into(), operation)
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    })
}
impl io::Read for CacheSocket {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        cache_io(
            &self.stop,
            self.deadline,
            tokio::io::AsyncReadExt::read(&mut self.stream, bytes),
        )
    }
}
impl Write for CacheSocket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        cache_io(
            &self.stop,
            self.deadline,
            tokio::io::AsyncWriteExt::write(&mut self.stream, bytes),
        )
    }
    fn flush(&mut self) -> io::Result<()> {
        cache_io(
            &self.stop,
            self.deadline,
            tokio::io::AsyncWriteExt::flush(&mut self.stream),
        )
    }
}

fn upgrade_cache(
    request: Request,
    slots: &Arc<Semaphore>,
    stop: &Context,
    serve: impl FnOnce(CacheSocket) + Send + 'static,
) -> Response {
    let Ok(permit) = slots.clone().try_acquire_owned() else {
        return busy("1");
    };
    if request
        .extensions()
        .get::<hyper::upgrade::OnUpgrade>()
        .is_none()
    {
        return reject(400);
    }
    let upgrade = hyper::upgrade::on(request);
    let stop = stop.clone();
    let deadline = Instant::now() + Duration::from_secs(35);
    tokio::spawn(async move {
        let Ok(Ok(connection)) = tokio::time::timeout(CACHE_IDLE, upgrade).await else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if !stop.cancelled() && Instant::now() < deadline {
                serve(CacheSocket {
                    stream: hyper_util::rt::TokioIo::new(connection),
                    stop,
                    deadline,
                });
            }
        })
        .await;
    });
    (
        StatusCode::SWITCHING_PROTOCOLS,
        [
            (header::CONNECTION, "Upgrade"),
            (header::UPGRADE, CACHE_PROTOCOL),
        ],
    )
        .into_response()
}

#[tokio::test]
async fn cache_upgrade_keeps_buffered_bytes_and_limits_each_stream() {
    use std::io::Read;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let slots = Arc::new(Semaphore::new(2));
    let held = slots.clone().acquire_many_owned(2).await.unwrap();
    let stop = Context::default();
    assert_eq!(
        upgrade_cache(
            Request::new(Body::empty()),
            &slots,
            &stop,
            |_| unreachable!()
        )
        .status(),
        429
    );
    drop(held);
    let (mut client, server) = tokio::io::duplex(4096);
    let provider = slots.clone();
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completed = finished.clone();
    let private = std::net::Ipv4Addr::new(10, 0, 0, 7);
    let service =
        hyper::service::service_fn(move |incoming: hyper::Request<hyper::body::Incoming>| {
            let request = incoming.map(Body::new);
            assert_eq!(
                cache_address(&format!("http://{private}:8787"), &request),
                Some(private)
            );
            let completion = completed.clone();
            let response = upgrade_cache(request, &provider, &stop, move |mut socket| {
                let mut challenge = [0; 4];
                socket.read_exact(&mut challenge).unwrap();
                assert_eq!(&challenge, b"ping");
                socket.write_all(b"pong").unwrap();
                socket.flush().unwrap();
                socket.deadline = Instant::now();
                assert_eq!(
                    socket.read(&mut challenge).unwrap_err().kind(),
                    io::ErrorKind::TimedOut
                );
                socket.stop.cancel();
                assert_eq!(
                    socket.write(b"x").unwrap_err().kind(),
                    io::ErrorKind::ConnectionAborted
                );
                completion.store(true, std::sync::atomic::Ordering::Release);
            });
            async move { Ok::<_, std::convert::Infallible>(response) }
        });
    let task = tokio::spawn(
        hyper::server::conn::http1::Builder::new()
            .serve_connection(hyper_util::rt::TokioIo::new(server), service)
            .with_upgrades(),
    );
    let request = format!(
        "POST /api/sync/cache HTTP/1.1\r\nHost: {private}:8787\r\nConnection: Upgrade\r\nUpgrade: reeflat-cache-v1\r\nContent-Length: 0\r\n\r\nping"
    );
    client.write_all(request.as_bytes()).await.unwrap();
    let mut reply = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut reply))
        .await
        .unwrap()
        .unwrap();
    task.await.unwrap().unwrap();
    let response = String::from_utf8(reply).unwrap().to_ascii_lowercase();
    assert!(response.starts_with("http/1.1 101 "));
    assert!(response.contains("\r\nconnection: upgrade\r\n"));
    assert!(response.contains("\r\nupgrade: reeflat-cache-v1\r\n"));
    assert!(response.ends_with("\r\n\r\npong"));
    let _both = tokio::time::timeout(CACHE_IDLE, slots.acquire_many(2))
        .await
        .unwrap()
        .unwrap();
    assert!(finished.load(std::sync::atomic::Ordering::Acquire));
}
