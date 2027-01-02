use super::*;

fn external(origin: &str) -> Result<Origins> {
    let url = url::Url::parse(origin)?;
    let host = url.domain().ok_or("domain")?;
    if origin.len() > 256
        || url.scheme() != "https"
        || !host.contains('.')
        || host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || v == b'-')
        })
    {
        return Err("origin".into());
    }
    Ok(Origins::new(&[origin.to_owned()])?)
}

#[cfg(target_os = "linux")]
pub(crate) use local::Proxy;

#[cfg(target_os = "linux")]
mod local {
    use super::*;
    use axum::{Router, extract::Request, middleware::Next, response::IntoResponse};
    use reeflat_sync::NativeAccess;
    use std::{
        os::linux::net::SocketAddrExt,
        os::unix::net::{SocketAddr as LocalAddr, UnixListener as Listener, UnixStream as Stream},
        sync::Mutex,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{UnixListener, UnixStream},
        time::timeout,
    };

    const LOOPBACK: &str = "127.0.0.1:48478";
    const CHECK: &str = "/.well-known/reeflat-proxy";

    fn control_address() -> Result<LocalAddr> {
        Ok(LocalAddr::from_abstract_name(format!(
            "reeflat.route.{}",
            unsafe { libc::geteuid() }
        ))?)
    }
    fn check_owner(socket: &UnixStream) -> Result<()> {
        if socket.peer_cred()?.uid() != unsafe { libc::geteuid() } {
            return Err("uid".into());
        }
        Ok(())
    }
    fn selection(mode: &str, field: &str) -> Result<String> {
        match mode {
            "lan" => Ok(String::new()),
            "proxy" => {
                let origin = env::var(field)?;
                external(&origin)?;
                Ok(origin)
            }
            _ => Err("mode".into()),
        }
    }
    type Challenge = Arc<Mutex<Option<(Origins, String)>>>;
    struct Endpoint {
        challenge: Challenge,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Endpoint {
        fn drop(&mut self) {
            self.task.abort()
        }
    }
    impl Endpoint {
        async fn open(routes: Router) -> Result<Self> {
            let listener = TcpListener::bind(LOOPBACK).await?;
            let challenge: Challenge = Arc::default();
            let probe = challenge.clone();
            let routes = routes.layer(axum::middleware::from_fn(
                move |request: Request, next: Next| {
                    let probe = probe.clone();
                    async move {
                        if request.uri() == CHECK {
                            if let Some((origins, answer)) = probe.lock().unwrap().as_ref()
                                && request.method() == "GET"
                                && origins.accepts_proxy(request.headers())
                            {
                                return (
                                    [(axum::http::header::CACHE_CONTROL, "no-store")],
                                    answer.clone(),
                                )
                                    .into_response();
                            }
                            return axum::http::StatusCode::NOT_FOUND.into_response();
                        }
                        next.run(request).await
                    }
                },
            ));
            let task = tokio::spawn(async move {
                let _ = axum::serve(
                    listener,
                    routes.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await;
            });
            Ok(Self { challenge, task })
        }
        async fn verify(&self, origin: &str) -> Result<Origins> {
            let origins = external(origin)?;
            let url = url::Url::parse(origin)?;
            let mapping = format!(
                "{}:{}:127.0.0.1",
                url.domain().unwrap(),
                url.port_or_known_default().unwrap()
            );
            let address = format!("{origin}{CHECK}");
            let answer = nonce::<32>()?;
            *self.challenge.lock().unwrap() = Some((origins.clone(), answer.clone()));
            let response = tokio::task::spawn_blocking(move || {
                std::process::Command::new("/usr/bin/curl")
                    .args([
                        "-q",
                        "-fsS",
                        "--noproxy",
                        "*",
                        "--max-time",
                        "5",
                        "--max-filesize",
                        "64",
                        "--resolve",
                        &mapping,
                        "--write-out",
                        "%{http_code}",
                        &address,
                    ])
                    .output()
            })
            .await;
            self.challenge.lock().unwrap().take();
            let output = response??;
            if !output.status.success() || output.stdout != format!("{answer}200").as_bytes() {
                return Err("proxy".into());
            }
            Ok(origins)
        }
    }

    impl Native {
        pub(in crate::native) async fn install(&self) -> Result<()> {
            if self.home.symlink_metadata().is_ok() || self.config.exists() || self.store.exists() {
                self.saved_origin()?;
                return self.prepare();
            }
            let origin = selection(&env::var("wizard_access")?, "wizard_https")?;
            if !origin.is_empty() {
                let endpoint = Endpoint::open(Router::new()).await?;
                endpoint.verify(&origin).await?;
            }
            self.prepare()?;
            self.save_origin(&origin)
        }
        fn saved_origin(&self) -> Result<String> {
            let path = self.home.join("proxy");
            match path.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                _ => {
                    let origin = text(path)?;
                    if !origin.is_empty() {
                        external(&origin)?;
                    }
                    Ok(origin)
                }
            }
        }
        fn save_origin(&self, origin: &str) -> Result<()> {
            replace(&self.home.join("proxy"), origin.as_bytes())
        }
        pub(in crate::native) async fn configure(&self) -> Result<()> {
            let mode = env::var("wizard_route").unwrap_or_else(|_| "keep".into());
            if mode == "keep" {
                return self.confirm(&env::var("wizard_number").unwrap_or_default());
            }
            let origin = selection(&mode, "wizard_domain")?;
            let stream = Stream::connect_addr(&control_address()?)?;
            stream.set_nonblocking(true)?;
            let mut stream = UnixStream::from_std(stream)?;
            check_owner(&stream)?;
            stream.write_all(origin.as_bytes()).await?;
            stream.shutdown().await?;
            if timeout(Duration::from_secs(10), stream.read_u8()).await?? != 1 {
                return Err("settings".into());
            }
            Ok(())
        }
    }
    pub(crate) struct Proxy {
        control: UnixListener,
        paths: Native,
        access: NativeAccess,
        routes: Router,
        active: String,
        endpoint: Option<Endpoint>,
    }
    impl Proxy {
        pub(crate) async fn open(
            paths: &Native,
            access: NativeAccess,
            routes: Router,
        ) -> Result<Self> {
            let listener = Listener::bind_addr(&control_address()?)?;
            listener.set_nonblocking(true)?;
            let active = paths.saved_origin()?;
            let routes = access.router(routes, true);
            let endpoint = if active.is_empty() {
                None
            } else {
                let endpoint = Endpoint::open(routes.clone()).await?;
                let origin = external(&active)?;
                access
                    .configure(Some(origin), || Ok::<_, std::io::Error>(()))
                    .await?;
                Some(endpoint)
            };
            Ok(Self {
                control: UnixListener::from_std(listener)?,
                paths: paths.clone(),
                access,
                routes,
                active,
                endpoint,
            })
        }
        async fn apply(&mut self, stream: &mut UnixStream) -> Result<()> {
            check_owner(stream)?;
            let mut origin = String::new();
            timeout(
                Duration::from_secs(2),
                stream.take(257).read_to_string(&mut origin),
            )
            .await??;
            if self.active == origin {
                return Ok(());
            }
            let mut candidate = None;
            let allowed = if origin.is_empty() {
                None
            } else {
                external(&origin)?;
                let endpoint = match &self.endpoint {
                    Some(current) => current,
                    None => candidate.insert(Endpoint::open(self.routes.clone()).await?),
                };
                Some(endpoint.verify(&origin).await?)
            };
            self.access
                .configure(allowed, || self.paths.save_origin(&origin))
                .await?;
            if origin.is_empty() {
                self.endpoint = None
            } else if candidate.is_some() {
                self.endpoint = candidate
            }
            self.active = origin;
            Ok(())
        }
        pub(crate) async fn listen(&mut self) {
            while let Ok((mut stream, _)) = self.control.accept().await {
                let changed = self.apply(&mut stream).await.is_ok();
                let _ = stream.write_u8(u8::from(changed)).await;
            }
        }
    }
}
#[test]
fn only_canonical_external_domains() {
    for value in [
        "http://notes.example.org",
        "https://127.0.0.1",
        "https://notes.example.org/",
        "https://*.example.org",
        "https://foo@notes.example.org",
        "https://notes.example.org:0",
        "https://bad_host.example.org",
        "https://notes.example.org:443",
        "https://notes.example.org/app/id",
        "https://notes.example.org?query",
    ] {
        assert!(external(value).is_err(), "{value}");
    }
    assert!(external("https://notes.example.org:8443").is_ok());
}
