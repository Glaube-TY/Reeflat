use super::*;
use reeflat_sync::{NativePassword, Origins};
use std::{
    fs::{self, File},
    net::Ipv4Addr,
    path::Path,
};
mod claim;
#[cfg(any(test, target_os = "linux"))]
mod proxy;
#[cfg(target_os = "linux")]
pub(super) use proxy::Proxy;
#[cfg(target_os = "linux")]
mod system;
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Native {
    store: PathBuf,
    config: PathBuf,
    home: PathBuf,
    web: PathBuf,
    pub bind: SocketAddr,
    pub origins: Origins,
    pub hub_address: String,
}

fn sync(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut out = File::create_new(path)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    Ok(())
}
fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let pending = path.with_extension("pending");
    save(&pending, bytes)?;
    fs::rename(pending, path)?;
    sync(path.parent().ok_or("directory")?)
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "random")?;
    Ok(bytes)
}
fn nonce<const N: usize>() -> Result<String> {
    Ok(random::<N>()?.iter().map(|b| format!("{b:02x}")).collect())
}
fn text(path: PathBuf) -> Result<String> {
    if !path.symlink_metadata()?.is_file() || path.metadata()?.len() > 256 {
        return Err("state".into());
    }
    Ok(fs::read_to_string(path)?)
}
impl Native {
    fn prepare(&self) -> Result<()> {
        let dirs = [&self.store, &self.config, &self.home];
        if dirs.iter().all(|path|matches!(path.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)){
            if env::var("TRIM_OLD_APPVER").is_ok_and(|v|!v.is_empty()){return Err("recovery".into())}
            for path in dirs {
                fs::create_dir(path)?;
                sync(path.parent().unwrap())?;
            }
            save(&self.home.join("state"),b"new")?;
            sync(&self.home)?;
        }
        self.claimed()?;
        Ok(())
    }
    fn claimed(&self) -> Result<bool> {
        for dir in [&self.store, &self.home, &self.config] {
            if !dir.symlink_metadata()?.is_dir() {
                return Err("missing".into());
            }
        }
        match text(self.home.join("state"))?.as_str() {
            "new"
                if self.store.read_dir()?.next().is_none()
                    && self.config.read_dir()?.next().is_none() =>
            {
                Ok(false)
            }
            "paired" => {
                self.password()?;
                let number = text(self.home.join("accepted"))?;
                if number.len() != 12 || !number.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("confirmation".into());
                }
                let token = text(self.config.join("api"))?;
                if token.len() != 64 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err("api".into());
                }
                let volume = self.volume()?;
                if !volume
                    .settings
                    .join("volume.receipt")
                    .symlink_metadata()?
                    .is_file()
                    || !volume
                        .path
                        .join(".reeflat-volume")
                        .symlink_metadata()?
                        .is_file()
                {
                    return Err("receipt".into());
                }
                volume.open(Action::Init)?;
                Ok(true)
            }
            _ => Err("recovery".into()),
        }
    }
    fn initialize(&self, password: &str, number: &str) -> Result<()> {
        if !NativePassword::strong(password) || self.claimed()? {
            return Err("refused".into());
        }
        replace(&self.home.join("state"), b"initializing")?;
        save(&self.config.join("volume"), &random::<32>()?)?;
        save(&self.config.join("api"), nonce::<32>()?.as_bytes())?;
        NativePassword::create(&self.config.join("password"), password)?;
        sync(&self.config)?;
        self.volume()?.open(Action::Init)?;
        sync(&self.store)?;
        save(&self.home.join("accepted"), number.as_bytes())?;
        replace(&self.home.join("state"), b"paired")
    }
    pub fn password(&self) -> Result<NativePassword> {
        Ok(NativePassword::open(&self.config.join("password"))?)
    }
    pub fn volume(&self) -> Result<Arc<Volume>> {
        Ok(Arc::new(Volume {
            path: self.store.join("root"),
            settings: self.config.join("installation"),
            key: Arc::new(VolumeKey::read(&self.config.join("volume")).map_err(|e| e.0)?),
            expected: None,
            workbench: true,
        }))
    }
    pub fn web(&self) -> PathBuf {
        self.web.clone()
    }
    fn addresses(port: u16, mut local: Vec<Ipv4Addr>) -> Result<(Origins, String)> {
        if port < 1024 {
            return Err("port".into());
        }
        local.retain(Ipv4Addr::is_private);
        local.sort_unstable();
        local.dedup();
        let mut values = local
            .iter()
            .map(|ip| format!("http://{ip}:{port}"))
            .collect::<Vec<_>>();
        let primary = values.first().ok_or("lan")?.clone();
        values.push(format!("http://127.0.0.1:{port}"));
        Ok((Origins::new(&values)?, primary))
    }
}
#[cfg(target_os = "linux")]
pub(super) async fn run(mode: &str) -> Result<()> {
    unsafe {
        libc::umask(0o077);
    }
    let paths = Native::read(mode != "--fnos-confirm")?;
    match mode {
        "--fnos-prepare" => paths.install().await,
        "--fnos-confirm" => {
            let lock = File::options()
                .write(true)
                .open(paths.home.join("service.lock"))?;
            if !matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
                return Err("inactive".into());
            }
            paths.configure().await
        }
        "--fnos" => {
            unsafe {
                libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t);
            }
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(paths.home.join("service.lock"))?;
            lock.try_lock()?;
            if !paths.claimed()? {
                verify_web(&paths.web)?;
                claim::listen(paths.clone()).await?;
            }
            while !STOP.load(Ordering::Acquire) {
                serve_generation(true, Action::Serve, Some(&paths)).await?;
            }
            Ok(())
        }
        _ => Err("mode".into()),
    }
}
pub(super) async fn password_page() -> axum::response::Response {
    claim::page().await
}
