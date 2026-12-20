use reeflat_contract::broker::Context;
use reeflat_core::{
    account::KeyHistory,
    workspace::{Intent, Root, sync::SyncHub},
};
use reeflat_sync::{Gateway, VolumeKey};
use std::{
    env,
    io::{Read, Write},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};
use tower_http::services::ServeDir;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
static STOP: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn terminate(_: i32) {
    STOP.store(true, Ordering::Release)
}
use reeflat_sync::Secure;
fn read_secret(name: &str) -> Result<String> {
    let path = PathBuf::from(env::var(name)?);
    if !path.is_absolute() || !path.symlink_metadata()?.is_file() || path.metadata()?.len() > 4096 {
        return Err("invalid_secret".into());
    }
    let value = std::fs::read_to_string(path)?.trim_end().to_owned();
    if value.len() < 32 {
        return Err("invalid_secret".into());
    }
    Ok(value)
}
fn mode(args: &[String]) -> Result<(bool, bool)> {
    match args {
        [name] if name == "--workbench" || name == "--hub" => Ok((name == "--workbench", false)),
        [name, create] if create == "--create" && (name == "--workbench" || name == "--hub") => {
            Ok((name == "--workbench", true))
        }
        _ => Err("explicit --workbench or --hub required".into()),
    }
}
fn health_address() -> Result<SocketAddr> {
    #[cfg(test)]
    if let Ok(address) = env::var("TEST_HEALTH") {
        return Ok(address.parse()?);
    }
    Ok("127.0.0.1:8080".parse()?)
}
fn healthcheck() -> Result<()> {
    let mut stream =
        std::net::TcpStream::connect_timeout(&health_address()?, Duration::from_secs(3))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut response = String::new();
    stream.take(4096).read_to_string(&mut response)?;
    if !response.contains("200 OK") || !response.contains("\"healthy\"") {
        return Err("unhealthy".into());
    }
    Ok(())
}
fn directory(name: &str, default: &str) -> Result<PathBuf> {
    let folder = PathBuf::from(env::var(name).unwrap_or_else(|_| default.to_owned()));
    if !folder.is_absolute() || folder.parent().is_none() {
        return Err("invalid_directory".into());
    }
    Ok(folder)
}
async fn shutdown(context: Context) {
    while !STOP.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(200)).await
    }
    context.cancel();
}
#[tokio::main]
async fn main() -> Result<()> {
    serve(env::args().skip(1).collect()).await
}
async fn serve(args: Vec<String>) -> Result<()> {
    if args == ["--healthcheck"] {
        return healthcheck();
    }
    let (workbench, create) = mode(&args)?;
    if !workbench && env::var_os("REEFLAT_SPACE").is_some() {
        return Err("hub refuses workspace".into());
    }
    let root_dir = if workbench {
        directory("REEFLAT_SPACE", "/data/root")?
    } else {
        directory("REEFLAT_HUB_STORE", "/data/hub")?
    };
    let bind: SocketAddr = env::var("REEFLAT_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8787".into())
        .parse()?;
    let origin = env::var("REEFLAT_ORIGIN")?;
    let parsed = url::Url::parse(&origin)?;
    if parsed.scheme() != "https"
        || parsed.origin().ascii_serialization() != origin
        || !parsed.username().is_empty()
    {
        return Err("https origin required".into());
    }
    let proxy = env::var("REEFLAT_REVERSE_PROXY").as_deref() == Ok("1");
    if proxy && !bind.ip().is_loopback() {
        return Err("proxy listener must be loopback".into());
    }
    let hub_enabled = !workbench || env::var("REEFLAT_HUB").as_deref() != Ok("0");
    let mut certs = Vec::new();
    let pin = if !proxy || hub_enabled {
        certs = CertificateDer::pem_file_iter(env::var("REEFLAT_TLS_CERT")?)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let hostname = match parsed.host().ok_or("missing_host")? {
            url::Host::Ipv6(ip) => ip.to_string(),
            host => host.to_string(),
        };
        reeflat_core::workspace::sync::endpoint_pin(certs.first().ok_or("missing_leaf")?, &hostname)
            .map_err(|_| "invalid_leaf_or_san")?
    } else {
        String::new()
    };
    let tls = if proxy {
        None
    } else {
        let key = PrivateKeyDer::from_pem_file(env::var("REEFLAT_TLS_KEY")?)?;
        #[expect(deprecated)]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        Some(TlsAcceptor::from(Arc::new(
            ServerConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(certs, key)?,
        )))
    };
    let key = VolumeKey::read(&directory("REEFLAT_SECRET_FILE", "/run/secrets/volume")?)
        .map_err(|e| e.0)?;
    let api_enabled = workbench && env::var("REEFLAT_API").as_deref() != Ok("0");

    let (bearer, password) = if api_enabled {
        (
            read_secret("REEFLAT_TOKEN_FILE")?,
            read_secret("REEFLAT_PASSWORD_FILE")?,
        )
    } else {
        Default::default()
    };
    let keys = if !workbench {
        let mut keys = KeyHistory::default();
        let ring =
            reeflat_contract::wire::decode(&std::fs::read(env::var("REEFLAT_ACCOUNT_KEYS")?)?)?;
        keys.rotate(ring)?;
        Some((
            env::var("REEFLAT_EPOCH")?,
            env::var("REEFLAT_ACCOUNT")?,
            keys,
        ))
    } else {
        None
    };
    let socket = TcpListener::bind(bind).await?;
    let health_bind = health_address()?;
    let health = TcpListener::bind(health_bind).await?;
    let expected = env::var("REEFLAT_SPACE_ID").ok();
    let device;
    let intent = match (create, expected.as_deref()) {
        (true, Some(space)) => {
            if !workbench
                || !hub_enabled
                || !reeflat_contract::identity::is_id(space)
                || root_dir.try_exists()? && root_dir.read_dir()?.next().is_some()
            {
                return Err("empty_workbench_required".into());
            }
            device = reeflat_contract::ordered_id().map_err(|_| "device_id")?;
            Intent::Join {
                space,
                device: &device,
            }
        }
        (true, None) => Intent::Create,
        (false, _) => Intent::Resume { expected: "" },
    };
    let root = Arc::new(Root::open(&root_dir, intent, Arc::new(key)).map_err(|e| e.0)?);
    if expected.is_some_and(|space| root.generation().space_id != space) {
        return Err("space_mismatch".into());
    }
    if hub_enabled {
        root.check_hosted_pin(&pin).map_err(|e| e.0)?;
    }
    let hub = keys
        .map(|(epoch, account, keys)| {
            SyncHub::with_server_key(
                root.clone(),
                epoch,
                account,
                reeflat_contract::account::ISSUER.to_string(),
                keys,
                pin.clone(),
            )
            .map(Arc::new)
        })
        .transpose()
        .map_err(|e| e.0)?;
    let host = if workbench {
        let settings = directory("REEFLAT_SETTINGS", "/data/installation")?;
        std::fs::create_dir_all(&settings)?;
        let host = reeflat_sync::open_host(root.clone(), &settings, "docker", "browser-desktop")
            .map_err(|e| e.0)?;
        if hub_enabled {
            host.configure_hosted_hub(pin).map_err(|e| e.0)?;
            if host.sync_access().is_ok() {
                host.activate_hosted_hub().map_err(|e| e.0)?;
            }
        }
        host.start_replication().map_err(|e| e.0)?;
        Some(host)
    } else {
        None
    };
    let stop = Context::default();
    let mut routes = Gateway {
        host: host.clone(),
        hub,
        bearer,
        password,
        origin,
        api_enabled,
        hub_enabled,
    }
    .routes(stop.clone());
    if api_enabled {
        let assets = directory("REEFLAT_WEB", "/web")?.canonicalize()?;
        if !assets.join("index.html").is_file()
            || root_dir.starts_with(&assets)
            || assets.starts_with(&root_dir)
        {
            return Err("invalid_web_assets".into());
        }
        routes = routes
            .route(
                "/",
                axum::routing::get_service(tower_http::services::ServeFile::new(
                    assets.join("index.html"),
                ))
                .layer::<_, std::convert::Infallible>(
                    axum::middleware::map_response(
                        |mut response: axum::response::Response| async move {
                            response.headers_mut().insert(
                                axum::http::header::CACHE_CONTROL,
                                axum::http::HeaderValue::from_static("no-store"),
                            );
                            response
                        },
                    ),
                ),
            )
            .nest_service("/assets", ServeDir::new(assets.join("assets")));
        for file in std::fs::read_dir(assets)? {
            let entry = file?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() && (name.starts_with("browser.") || name == "facades") {
                routes = routes.nest_service(&format!("/{name}"), ServeDir::new(entry.path()));
            } else if entry.file_type()?.is_file()
                && name != "index.html"
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            {
                routes = routes.route_service(
                    &format!("/{name}"),
                    tower_http::services::ServeFile::new(entry.path()),
                );
            }
        }
    }
    #[cfg(unix)]
    unsafe {
        for signal in [libc::SIGTERM, libc::SIGINT] {
            libc::signal(signal, terminate as *const () as libc::sighandler_t);
        }
    }
    let probe = tokio::spawn(async move {
        let _ = axum::serve(
            health,
            axum::Router::new().route(
                "/health",
                axum::routing::get(|| async { r#"{"status":"healthy"}"# }),
            ),
        )
        .await;
    });
    let result = if let Some(config) = tls {
        axum::serve(Secure(socket, config), routes)
            .with_graceful_shutdown(shutdown(stop))
            .await
    } else {
        axum::serve(socket, routes)
            .with_graceful_shutdown(shutdown(stop))
            .await
    };
    probe.abort();
    if let Some(host) = host {
        host.close()
    }
    result?;
    Ok(())
}
#[cfg(test)]
mod modes;
#[test]
fn explicit_volume_modes() {
    for (name, workbench) in [("--hub", false), ("--workbench", true)] {
        assert_eq!(mode(&[name.into()]).unwrap(), (workbench, false));
        assert_eq!(
            mode(&[name.into(), "--create".into()]).unwrap(),
            (workbench, true)
        );
    }
    for invalid in [
        vec![],
        vec!["--api".into()],
        vec!["--hub".into(), "--workbench".into()],
    ] {
        assert!(mode(&invalid).is_err())
    }
}
