mod native;
mod volume;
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
use tower_http::services::ServeDir;
use volume::{Action, Volume};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
static STOP: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn terminate(_: i32) {
    STOP.store(true, Ordering::Release)
}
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
fn mode(args: &[String]) -> Result<(bool, Action)> {
    let [name, rest @ ..] = args else {
        return Err("mode".into());
    };
    let action = match rest {
        [] => Action::Serve,
        [flag] if flag == "--init" => Action::Init,
        [flag] if flag == "--bind-existing" => Action::Bind,
        _ => return Err("action".into()),
    };
    match name.as_str() {
        "--workbench" => Ok((true, action)),
        "--hub" => Ok((false, action)),
        _ => Err("mode".into()),
    }
}
fn address() -> Result<SocketAddr> {
    Ok(env::var("REEFLAT_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8787".into())
        .parse()?)
}
fn healthcheck() -> Result<()> {
    let mut target = address()?;
    if target.ip().is_unspecified() {
        target.set_ip(if target.is_ipv4() { "127.0.0.1" } else { "::1" }.parse()?);
    }
    let timeout = Duration::from_secs(3);
    let mut stream = std::net::TcpStream::connect_timeout(&target, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    stream.take(4096).read_to_string(&mut response)?;
    if !response.starts_with("HTTP/1.1 200 OK\r\n")
        || !response.ends_with("\r\n\r\n{\"status\":\"healthy\"}")
    {
        return Err("unhealthy".into());
    }
    Ok(())
}
struct Asset {
    path: PathBuf,
    size: u64,
    modified: std::time::SystemTime,
}
impl Asset {
    fn read(path: PathBuf) -> Result<Self> {
        let info = path.symlink_metadata()?;
        if !info.is_file() {
            return Err("web".into());
        }
        Ok(Self {
            path,
            size: info.len(),
            modified: info.modified()?,
        })
    }
    fn unchanged(&self) -> bool {
        Self::read(self.path.clone())
            .is_ok_and(|file| file.size == self.size && file.modified == self.modified)
    }
}
fn verify_web(folder: &std::path::Path) -> Result<Vec<Asset>> {
    let inventory = folder.with_file_name("inventory.json");
    let files: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(&inventory)?)?;
    if !files.contains_key("index.html") {
        return Err("index".into());
    }
    let mut assets = vec![Asset::read(inventory)?];
    for (name, digest) in files {
        let path = folder.join(name);
        if !path.canonicalize()?.starts_with(folder) {
            return Err("web".into());
        }
        let asset = Asset::read(path)?;
        if asset.size == 0 || reeflat_contract::sha256(std::fs::File::open(&asset.path)?)? != digest
        {
            return Err("asset".into());
        }
        assets.push(asset);
    }
    Ok(assets)
}
fn directory(name: &str, default: &str) -> Result<PathBuf> {
    let folder = PathBuf::from(env::var(name).unwrap_or_else(|_| default.to_owned()));
    if !folder.is_absolute()
        || folder.parent().is_none()
        || folder
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err("invalid_directory".into());
    }
    Ok(folder)
}
async fn shutdown(context: Context, root: Arc<Root>, opened: String) {
    while !STOP.load(Ordering::Acquire) && root.generation().device_id == opened {
        tokio::time::sleep(Duration::from_millis(200)).await
    }
    context.cancel();
}
#[tokio::main]
async fn main() {
    if serve(env::args().skip(1).collect()).await.is_err() {
        eprintln!(
            "服务未就绪。请检查启动参数、来源地址、静态资源、卷挂载、权限与密钥。仅全新空卷可用 --workbench --init 或 --hub --init。已有数据请停机核对配对收据，成对恢复数据卷、配置卷及原密钥。"
        );
        std::process::exit(1)
    }
}
async fn serve(args: Vec<String>) -> Result<()> {
    #[cfg(target_os = "linux")]
    if let [mode] = args.as_slice()
        && mode.starts_with("--fnos")
    {
        return native::run(mode).await;
    }
    if args == ["--healthcheck"] {
        return healthcheck();
    }
    let (workbench, action) = mode(&args)?;
    loop {
        serve_generation(workbench, action, None).await?;
        if action != Action::Serve || STOP.load(Ordering::Acquire) || !workbench {
            return Ok(());
        }
    }
}
async fn serve_generation(
    workbench: bool,
    action: Action,
    native: Option<&native::Native>,
) -> Result<()> {
    if !workbench && env::var_os("REEFLAT_SPACE").is_some() {
        return Err("hub refuses workspace".into());
    }
    let (volume, bind, origin, hub_enabled, api_enabled, bearer, password, keys) =
        if let Some(native) = native {
            (
                native.volume()?,
                native.bind,
                native.hub_address.clone(),
                true,
                true,
                String::new(),
                String::new(),
                None,
            )
        } else {
            let root_dir = if workbench {
                directory("REEFLAT_SPACE", "/data/root")?
            } else {
                directory("REEFLAT_HUB_STORE", "/data/hub")?
            };
            let bind = address()?;
            let origin = env::var("REEFLAT_ORIGIN")?;
            reeflat_sync::Origins::new(std::slice::from_ref(&origin))?;
            let parsed = url::Url::parse(&origin)?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.origin().ascii_serialization() != origin
                || !parsed.username().is_empty()
            {
                return Err("http or https origin required".into());
            }
            let hub_enabled = !workbench || env::var("REEFLAT_HUB").as_deref() != Ok("0");
            let secret = directory("REEFLAT_SECRET_FILE", "/run/secrets/volume")?;
            let key = VolumeKey::read(&secret).map_err(|e| e.0)?;
            let api_enabled = workbench && env::var("REEFLAT_API").as_deref() != Ok("0");

            let (bearer, password) = if api_enabled {
                let token = read_secret("REEFLAT_TOKEN_FILE")?;
                let password = read_secret("REEFLAT_PASSWORD_FILE")?;
                let mut bytes = std::fs::read(secret)?;
                let reused =
                    token == password || token.as_bytes() == bytes || password.as_bytes() == bytes;
                bytes.fill(0);
                if reused {
                    return Err("independent secrets required".into());
                }
                (token, password)
            } else {
                Default::default()
            };
            let keys = if !workbench {
                let mut keys = KeyHistory::default();
                let ring = reeflat_contract::wire::decode(&std::fs::read(env::var(
                    "REEFLAT_ACCOUNT_KEYS",
                )?)?)?;
                keys.rotate(ring)?;
                Some((
                    env::var("REEFLAT_EPOCH")?,
                    env::var("REEFLAT_ACCOUNT")?,
                    keys,
                ))
            } else {
                None
            };
            let volume = Arc::new(Volume {
                path: root_dir,
                settings: directory("REEFLAT_SETTINGS", "/data/installation")?,
                key: Arc::new(key),
                expected: env::var("REEFLAT_SPACE_ID").ok(),
                workbench,
            });
            (
                volume,
                bind,
                origin,
                hub_enabled,
                api_enabled,
                bearer,
                password,
                keys,
            )
        };
    let mut inventory = Vec::new();
    let web = if api_enabled {
        let assets = match native {
            Some(target) => target.web(),
            None => directory("REEFLAT_WEB", "/web")?,
        }
        .canonicalize()?;
        for folder in [&volume.path, &volume.settings] {
            if folder.starts_with(&assets) || assets.starts_with(folder) {
                return Err("invalid_web_assets".into());
            }
        }
        inventory = verify_web(&assets).inspect_err(|_| eprintln!("请重新拉取完整工作台镜像。"))?;
        Some(assets)
    } else {
        None
    };
    let Some(root) = volume
        .open(action)
        .inspect_err(|_| eprintln!("无法核验卷配对。请检查数据卷、配置卷与原始 32 字节密钥。"))?
    else {
        return Ok(());
    };
    let socket = TcpListener::bind(bind).await?;
    let pin = if hub_enabled {
        root.hosted_server_key().map_err(|e| e.0)?
    } else {
        String::new()
    };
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
        let host =
            reeflat_sync::open_host(root.clone(), &volume.settings, "docker", "browser-desktop")
                .map_err(|e| e.0)?;
        if hub_enabled {
            host.configure_hosted_hub(pin).map_err(|e| e.0)?;
            host.set_hub_address(origin.clone());
        }
        host.start_replication().map_err(|e| e.0)?;
        Some(host)
    } else {
        None
    };
    let stop = Context::default();
    let gateway = Gateway {
        host: host.clone(),
        hub,
        bearer,
        password,
        origin,
        api_enabled,
        hub_enabled,
    };
    let (mut routes, access) = match native {
        Some(target) => {
            let (routes, access) =
                gateway.native(stop.clone(), target.origins.clone(), target.password()?);
            (
                routes.route("/password", axum::routing::get(native::password_page)),
                Some(access),
            )
        }
        None => (gateway.routes(stop.clone()), None),
    };
    if let Some(assets) = web {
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
    let generation = root.generation();
    let opened = generation.device_id.clone();
    let space = generation.space_id.clone();
    let checks = Arc::new(tokio::sync::Semaphore::new(1));
    let readiness = {
        let active = root.clone();
        let paired = volume.clone();
        Arc::new(move || {
            !STOP.load(Ordering::Acquire)
                && active
                    .ready_generation()
                    .is_ok_and(|current| current == generation)
                && paired.paired(&generation.space_id).is_ok()
                && inventory.iter().all(Asset::unchanged)
        })
    };
    let routes = routes.route(
        "/health",
        axum::routing::get(move || {
            let check = readiness.clone();
            let permit = checks.clone().try_acquire_owned();
            async move {
                let Ok(permit) = permit else {
                    return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
                };
                if tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    check()
                })
                .await
                .unwrap_or(false)
                {
                    Ok(r#"{"status":"healthy"}"#)
                } else {
                    Err(axum::http::StatusCode::SERVICE_UNAVAILABLE)
                }
            }
        }),
    );
    #[cfg(target_os = "linux")]
    let mut proxy = match (native, &access) {
        (Some(target), Some(control)) => {
            Some(native::Proxy::open(target, control.clone(), routes.clone()).await?)
        }
        _ => None,
    };
    let routes = match access {
        Some(control) => control.router(routes, false),
        None => routes,
    };
    let stopping = shutdown(stop, root.clone(), opened);
    #[cfg(target_os = "linux")]
    let stopping = async move {
        if let Some(proxy) = &mut proxy {
            tokio::select! { _=stopping=>(), _=proxy.listen()=>() }
        } else {
            stopping.await
        }
    };
    let result = axum::serve(
        socket,
        routes.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stopping)
    .await;
    if let Some(host) = host {
        host.close()
    }
    result?;
    volume.transition(&space, &root)
}
#[cfg(test)]
mod modes;
#[test]
fn explicit_volume_modes() {
    for (name, workbench) in [("--hub", false), ("--workbench", true)] {
        assert_eq!(mode(&[name.into()]).unwrap(), (workbench, Action::Serve));
        assert_eq!(
            mode(&[name.into(), "--init".into()]).unwrap(),
            (workbench, Action::Init)
        );
    }
    for invalid in [
        vec![],
        vec!["--api".into()],
        vec!["--hub".into(), "--create".into()],
        vec!["--hub".into(), "--workbench".into()],
    ] {
        assert!(mode(&invalid).is_err())
    }
}
