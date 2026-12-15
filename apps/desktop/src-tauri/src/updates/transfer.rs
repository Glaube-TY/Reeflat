use super::{asset_url, Host, Pending, Url};
use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use reqwest::{redirect::Policy, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    error::Error as _,
    fs::{self, File, OpenOptions},
    future::Future,
    io::{self, Read, Seek, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

#[derive(Default)]
pub(super) struct Control(Mutex<Option<(String, Arc<Notify>)>>);

impl Control {
    pub(super) fn start(&self, task: &str) -> Arc<Notify> {
        let stop = Arc::new(Notify::new());
        *self.0.lock().unwrap() = Some((task.to_owned(), stop.clone()));
        stop
    }

    pub(super) fn cancel(&self, task: &str) -> bool {
        let mut active = self.0.lock().unwrap();
        if let Some((_, stop)) = active.take_if(|(id, _)| id == task) {
            stop.notify_one();
            return true;
        }
        false
    }

    pub(super) fn finish(&self) -> bool {
        self.0.lock().unwrap().take().is_some()
    }
}

#[derive(Debug, PartialEq)]
enum Failure {
    Network,
    Rejected,
    Storage,
    Cancelled,
}
use Failure::*;

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::StorageFull {
            Storage
        } else {
            Rejected
        }
    }
}

impl From<reqwest::Error> for Failure {
    fn from(error: reqwest::Error) -> Self {
        if error.is_redirect() || error.is_builder() {
            return Rejected;
        }
        if error.is_timeout() {
            return Network;
        }
        let mut cause = error.source();
        while let Some(reason) = cause {
            if let Some(io) = reason.downcast_ref::<io::Error>() {
                if matches!(
                    io.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::HostUnreachable
                        | io::ErrorKind::NetworkUnreachable
                ) || matches!(io.raw_os_error(), Some(11001 | 11002))
                {
                    return Network;
                }
            }
            if reason
                .downcast_ref::<hyper::Error>()
                .is_some_and(|e| e.is_incomplete_message())
            {
                return Network;
            }
            cause = reason.source();
        }
        Rejected
    }
}

fn directory(profile: &Path) -> io::Result<(PathBuf, File)> {
    let path = profile.join("updates");
    if !path.try_exists()? {
        fs::create_dir(&path)?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let metadata = lock.metadata()?;
    if !metadata.is_dir()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || crate::checked_directory(&path)? != path
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((path, lock))
}

pub(crate) fn cleanup(profile: &Path) {
    if !profile.join("updates").exists() {
        return;
    }
    let Ok((path, _directory)) = directory(profile) else {
        return;
    };
    let Ok(files) = fs::read_dir(path) else {
        return;
    };
    for entry in files.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| {
            s.strip_suffix(".part")
                .or_else(|| s.strip_suffix(".verified.exe"))
        }) else {
            continue;
        };
        if Uuid::try_parse(id).is_ok()
            && entry.metadata().is_ok_and(|m| {
                m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn free_space(path: &Path) -> io::Result<u64> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    if unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn budget(size: u64, cache: u64, installation: u64) -> Result<(), Failure> {
    const RESERVE: u64 = 64 * 1024 * 1024;
    if cache < 2 * size + RESERVE || installation < size + RESERVE {
        Err(Storage)
    } else {
        Ok(())
    }
}

struct Artifact {
    handed_off: bool,
    path: PathBuf,
    _directory: File,
}
impl Drop for Artifact {
    fn drop(&mut self) {
        if !self.handed_off {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) struct Candidate {
    file: File,
    artifact: Artifact,
}

struct Integrity<'a> {
    size: usize,
    digest: &'a str,
    signature: &'a str,
    version: &'a str,
    key: &'a str,
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut digest = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(digest, "{byte:02x}").unwrap()
    }
    digest
}

fn decode(encoded: &str) -> Result<String, Failure> {
    String::from_utf8(STANDARD.decode(encoded).map_err(|_| Rejected)?).map_err(|_| Rejected)
}

impl Integrity<'_> {
    fn verify(&self, mut file: &File) -> Result<(), Failure> {
        let info = file.metadata()?;
        if !info.is_file()
            || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.len() != self.size as u64
        {
            return Err(Rejected);
        }
        let key = PublicKey::decode(&decode(self.key)?).map_err(|_| Rejected)?;
        let signature = Signature::decode(&decode(self.signature)?).map_err(|_| Rejected)?;
        let mut verifier = key.verify_stream(&signature).map_err(|_| Rejected)?;
        file.rewind()?;
        let mut buffer = [0; 65536];
        let mut hash = Sha256::new();
        loop {
            let len = file.read(&mut buffer)?;
            if len == 0 {
                break;
            }
            hash.update(&buffer[..len]);
            verifier.update(&buffer[..len]);
        }
        if hex(&hash.finalize()) != self.digest {
            return Err(Rejected);
        }
        verifier.finalize().map_err(|_| Rejected)?;
        let mut versions = signature
            .trusted_comment()
            .split('\t')
            .filter_map(|field| field.strip_prefix("version:"));
        if versions.next() != Some(self.version) || versions.next().is_some() {
            return Err(Rejected);
        }
        Ok(())
    }
}

fn public_key() -> &'static str {
    static CONFIG: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(include_str!("../../tauri.conf.json")).expect("updater configuration")
    })["plugins"]["updater"]["pubkey"]
        .as_str()
        .unwrap_or_default()
}

impl Pending {
    fn integrity(&self) -> Integrity<'_> {
        Integrity {
            size: self.size,
            digest: &self.sha256,
            version: &self.update.version,
            signature: &self.update.signature,
            key: public_key(),
        }
    }
}

impl Candidate {
    pub(super) fn verify(&self, update: &Pending) -> bool {
        update.integrity().verify(&self.file).is_ok()
    }

    pub(super) fn install(&mut self, arguments: &[std::ffi::OsString]) -> Result<(), &'static str> {
        std::process::Command::new(&self.artifact.path)
            .args(arguments)
            .spawn()
            .map_err(|_| "update_shutdown_failed")?;
        self.artifact.handed_off = true;
        Ok(())
    }
}

pub(super) fn installer_args(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Vec<std::ffi::OsString>, &'static str> {
    let launch = crate::Launch::read(arguments).map_err(|_| "update_unavailable")?;
    let mut args: Vec<std::ffi::OsString> = vec!["/P".into(), "/UPDATE".into(), "/R".into()];
    if launch.workspace.is_some() || launch.choose || launch.trace {
        args.push("/ARGS".into());
    }
    if let Some(path) = launch.workspace {
        let value = path.to_str().ok_or("update_unavailable")?;
        if value.chars().any(|c| c.is_control() || c == '"') || value.encode_utf16().count() > 700 {
            return Err("update_unavailable");
        }
        args.push("--workspace".into());
        args.push(path.into_os_string());
    }
    if launch.choose {
        args.push("--choose-workspace".into());
    }
    if launch.trace {
        args.push("--trace-lifecycle".into());
    }
    Ok(args)
}

#[test]
fn only_forward_verified_arguments() {
    let args = |words: &[&str]| installer_args(words.iter().map(std::ffi::OsString::from));
    assert_eq!(args(&["-Embedding"]).unwrap(), ["/P", "/UPDATE", "/R"]);
    let directory = r"C:\Work Files\中文\";
    assert_eq!(
        args(&["--workspace", directory, "--trace-lifecycle"]).unwrap(),
        [
            "/P",
            "/UPDATE",
            "/R",
            "/ARGS",
            "--workspace",
            directory,
            "--trace-lifecycle"
        ]
    );
    assert_eq!(
        args(&["--choose-workspace"]).unwrap().last().unwrap(),
        "--choose-workspace"
    );
    for invalid in ["relative", "C:\\a\n", "C:\\a\0", "C:\\a\" /D=bad"] {
        assert!(args(&["--workspace", invalid]).is_err());
    }
    assert!(args(&["/S"]).is_err());
    assert!(args(&["--workspace"]).is_err());
}

fn client_builder() -> reqwest::ClientBuilder {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder().no_proxy().redirect(redirect())
}

fn redirect() -> Policy {
    Policy::custom(|attempt| {
        let target = attempt.url();
        if attempt.previous().len() < 4
            && attempt.previous().first().and_then(Url::host_str) == Some("github.com")
            && target.scheme() == "https"
            && target.host_str() == Some("release-assets.githubusercontent.com")
            && target.port().is_none()
            && target.username().is_empty()
            && target.password().is_none()
            && target.fragment().is_none()
        {
            attempt.follow()
        } else {
            attempt.error("untrusted update redirect")
        }
    })
}

async fn request(host: &Host, update: &Pending, source: &str) -> Result<Response, Failure> {
    let asset = asset_url(source, &update.update.version);
    let route=host.index.invoke("platform.application.network-proxy.download",
        json!({"asset":asset.as_str(),"preferProxy":source==update.source && update.prefer_proxy})).await;
    if route["ok"] != true {
        return Err(if route["code"] == "unavailable" {
            Network
        } else {
            Rejected
        });
    }
    let proxy = route["result"].as_str().ok_or(Rejected)?;
    let mut client = client_builder()
        .https_only(true)
        .user_agent(concat!("Reeflat/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300));
    if !proxy.is_empty() {
        client = client.proxy(reqwest::Proxy::all(proxy)?)
    }
    Ok(client
        .build()?
        .get(asset)
        .header("Accept", "application/octet-stream")
        .send()
        .await?)
}

fn admit_response(response: &Response, size: usize) -> Result<(), Failure> {
    match response.status().as_u16() {
        404 | 410 | 500..=599 => Err(Network),
        200 if response.content_length().is_none_or(|n| n == size as u64) => Ok(()),
        _ => Err(Rejected),
    }
}

struct Transfer<'a> {
    profile: &'a Path,
    task: Uuid,
    expected: Integrity<'a>,
}

impl Transfer<'_> {
    async fn receive(
        &self,
        mut response: Response,
        mut progress: impl FnMut(usize),
    ) -> Result<(Artifact, File), Failure> {
        admit_response(&response, self.expected.size)?;
        let (directory, lock) = directory(self.profile)?;
        let path = directory.join(format!("{}.part", self.task));
        let artifact;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)?;
        artifact = Artifact {
            handed_off: false,
            path,
            _directory: lock,
        };
        let mut hash = Sha256::new();
        let mut count = 0;
        let mut last = 0;
        let mut tick = Instant::now();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > self.expected.size - count {
                return Err(Rejected);
            }
            file.write_all(&chunk)?;
            hash.update(&chunk);
            count += chunk.len();
            if last == 0
                || count - last >= 262144
                || tick.elapsed() >= Duration::from_millis(180)
                || count == self.expected.size
            {
                progress(count);
                last = count;
                tick = Instant::now();
            }
            tokio::task::yield_now().await;
        }
        file.sync_all()?;
        if count != self.expected.size || hex(&hash.finalize()) != self.expected.digest {
            return Err(Rejected);
        }
        Ok((artifact, file))
    }

    async fn run<F: Future<Output = Result<Response, Failure>>>(
        &self,
        control: &Control,
        stop: &Notify,
        mut fetch: impl FnMut(bool) -> F,
        mut publish: impl FnMut(bool, Option<usize>),
    ) -> Result<Candidate, Failure> {
        let download = async {
            let (directory, _lock) = directory(self.profile)?;
            let executable = std::env::current_exe()?;
            budget(
                self.expected.size as u64,
                free_space(&directory)?,
                free_space(executable.parent().ok_or(Rejected)?)?,
            )?;
            for fallback in [false, true] {
                if fallback {
                    tokio::task::yield_now().await;
                    publish(true, Some(0))
                }
                let result = match fetch(fallback).await {
                    Ok(response) => {
                        self.receive(response, |count| publish(fallback, Some(count)))
                            .await
                    }
                    Err(failure) => Err(failure),
                };
                match result {
                    Err(Network) if !fallback => continue,
                    Ok((artifact, file)) => return Ok((artifact, file, fallback)),
                    Err(failure) => return Err(failure),
                }
            }
            Err(Network)
        };
        let result = tokio::select! {
            biased;
            _=stop.notified()=>Err(Cancelled),
            result=download=>result,
        };
        if !control.finish() {
            if let Ok((_artifact, file, _)) = result {
                drop(file);
            }
            return Err(Cancelled);
        }
        let (mut artifact, file, fallback) = result?;
        publish(fallback, None);
        self.expected.verify(&file)?;
        drop(file);
        let target = artifact.path.with_extension("verified.exe");
        if target.try_exists()? {
            return Err(Rejected);
        }
        fs::rename(&artifact.path, &target)?;
        artifact.path = target;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&artifact.path)?;
        self.expected.verify(&file)?;
        Ok(Candidate {
            file,
            artifact: artifact,
        })
    }
}

pub(super) async fn download(
    host: &Host,
    update: &Pending,
    state: &mut Value,
    stop: &Notify,
) -> Result<Candidate, &'static str> {
    let task = Uuid::parse_str(state["taskId"].as_str().unwrap()).unwrap();
    let transfer = Transfer {
        profile: &host.installation.profile,
        task,
        expected: update.integrity(),
    };
    let alternate = if update.source == "github" {
        "r2"
    } else {
        "github"
    };
    transfer
        .run(
            &host.updates.control,
            stop,
            |fallback| {
                request(
                    host,
                    update,
                    if fallback { alternate } else { &update.source },
                )
            },
            |fallback, count| {
                let source = if fallback { alternate } else { &update.source };
                state["offer"]["source"] = json!(source);
                if let Some(received) = count {
                    state["progress"] = json!({"receivedBytes":received,"totalBytes":update.size});
                } else {
                    state["phase"] = json!("verifying");
                    state["progress"] = Value::Null;
                }
                host.updates.publish(host, state.clone());
            },
        )
        .await
        .map_err(|failure| match failure {
            Storage => "insufficient_storage",
            Cancelled => "cancelled",
            _ => "update_download_failed",
        })
}

#[cfg(test)]
pub(super) fn vector(key: &str, update: &tauri_plugin_updater::Update) -> bool {
    let path = std::env::temp_dir().join(Uuid::new_v4().to_string());
    fs::write(&path, b"test").unwrap();
    let expected = Integrity {
        size: 4,
        key,
        version: &update.version,
        signature: &update.signature,
        digest: &hex(&Sha256::digest(b"test")),
    };
    let valid = expected.verify(&File::open(&path).unwrap()).is_ok();
    fs::remove_file(path).unwrap();
    valid
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    const SIZE: usize = 4 * 1024 * 1024;
    const KEY:&str="dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKUldReE1qTTBOVFkzT0hoWHhmSUtUK2swTEllaG9HZjJOaGtYelQ0bU1ycitOc0IzYkRIZFVwNVI=";
    const SIGNATURE:&str="dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKUlVReE1qTTBOVFkzT0NERjJJK2lFeDlRK3pXR0l1R1hXVmlKVTYxRzNtVjVTVE90MmUvWlRqTlIrT2ZlZGlHVzg3aU94Y3dVU2Rvcy8vNHNVZThTRWh2Ykx1amFvb0wvaXcwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxMDAJZmlsZTpzYW1wbGUJdmVyc2lvbjoyLjAuMApuSXN3RGxVcHkwdWFHQ1NyRGR0V0hnRVR4Q1cvOHEzTk5SOEtUanN5NUNjd05CQ1ZQcUQycmtHYlNKZDV4V3JaRUh3VGpyS0F6cldBSnRHdWJWVnBCUT09";

    fn fixture() -> PathBuf {
        let profile = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&profile).unwrap();
        crate::checked_directory(&profile).unwrap()
    }

    fn transfer(profile: &Path) -> Transfer<'_> {
        Transfer {
            profile,
            task: Uuid::new_v4(),
            expected: Integrity {
                size: SIZE,
                key: KEY,
                signature: SIGNATURE,
                version: "2.0.0",
                digest: "153736a5d0e1b75502e9ae6d82d19bf2372ed15e3a500cc02838d036cc953cf3",
            },
        }
    }

    async fn serve(mode: &'static str) -> Result<Response, Failure> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        thread::spawn(move || -> io::Result<()> {
            let (mut socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(4)))?;
            let mut request = [0; 2048];
            let _ = socket.read(&mut request)?;
            if mode == "redirect" {
                return socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://example.invalid/package\r\nContent-Length: 0\r\n\r\n");
            }
            if mode == "unavailable" {
                return socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
            let length = if mode == "length" { SIZE - 1 } else { SIZE };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )?;
            for _ in 0..64 {
                socket.write_all(&[if mode == "corrupt" { 0 } else { 42 }; 65536])?;
                if mode == "cut" {
                    break;
                }
                if mode == "slow" {
                    thread::sleep(Duration::from_secs(2))
                }
            }
            Ok(())
        });
        Ok(client_builder()
            .build()?
            .get(format!("http://{address}/package"))
            .send()
            .await?)
    }

    #[tokio::test]
    async fn cancel_without_waiting_for_read_then_retry_and_lock() {
        let profile = fixture();
        let updates = super::super::Updates::default();
        let _pending = updates.pending.lock().await;
        let control = &updates.control;
        let first = transfer(&profile);
        let id = first.task.to_string();
        let stop = control.start(&id);
        assert!(!control.cancel("stale"));
        let offer = json!({"version":"2.0.0","notes":"fixture"});
        updates.advance(json!({"taskId":id,"offer":offer,"phase":"downloading"}));
        let received = Notify::new();
        let download = first.run(
            control,
            &stop,
            |alternate| {
                assert!(!alternate);
                serve("slow")
            },
            |_, _| received.notify_one(),
        );
        let cancel = async {
            received.notified().await;
            assert_eq!(updates.snapshot()["offer"], offer);
            assert!(control.cancel(&id))
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(download, cancel)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(Cancelled)));
        assert_eq!(fs::read_dir(profile.join("updates")).unwrap().count(), 0);
        let next = transfer(&profile);
        let mut progress = Vec::new();
        let task = next.task.to_string();
        let stop = control.start(&task);
        assert!(!control.cancel(&id));
        let candidate = next
            .run(
                control,
                &stop,
                |_| serve("ok"),
                |_, count| progress.push(count),
            )
            .await
            .unwrap();
        assert_eq!(progress.last(), Some(&None));
        assert_eq!(progress[progress.len() - 2], Some(SIZE));
        assert!((3..=24).contains(&progress.len()));
        assert!(!control.cancel(&task));
        let path = candidate.artifact.path.clone();
        assert_eq!(fs::metadata(&path).unwrap().len(), SIZE as u64);
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        cleanup(&profile);
        assert!(path.exists());
        drop(candidate);
        assert!(!path.exists());
        fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn fresh_fallback_only_on_network_loss() {
        let profile = fixture();
        for mode in [
            "unavailable",
            "cut",
            "length",
            "corrupt",
            "signature",
            "version",
            "redirect",
        ] {
            let mut job = transfer(&profile);
            if mode == "signature" {
                job.expected.signature = "invalid"
            }
            if mode == "version" {
                job.expected.version = "2.0.1"
            }
            let control = Control::default();
            let stop = control.start(&job.task.to_string());
            let mut attempts = 0;
            let mut reset = false;
            let result = job
                .run(
                    &control,
                    &stop,
                    |alternate| {
                        attempts += 1;
                        serve(if alternate { "ok" } else { mode })
                    },
                    |alternate, count| {
                        if alternate && count == Some(0) {
                            reset = true
                        }
                    },
                )
                .await;
            let recover = matches!(mode, "unavailable" | "cut");
            assert_eq!(
                result.is_ok(),
                recover,
                "{mode}: {:?}",
                result.as_ref().err()
            );
            assert_eq!(attempts, if recover { 2 } else { 1 }, "{mode}");
            assert_eq!(reset, recover);
            drop(result);
            assert_eq!(
                fs::read_dir(profile.join("updates")).unwrap().count(),
                0,
                "{mode}"
            );
        }
        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn budget_and_orphans() {
        assert_eq!(budget(4, 0, u64::MAX), Err(Storage));
        assert_eq!(budget(4, u64::MAX, 64 * 1024 * 1024), Err(Storage));
        let profile = fixture();
        let (path, _lock) = directory(&profile).unwrap();
        fs::write(path.join(format!("{}.part", Uuid::new_v4())), b"x").unwrap();
        fs::write(path.join(format!("{}.verified.exe", Uuid::new_v4())), b"x").unwrap();
        fs::write(path.join("keep.exe"), b"x").unwrap();
        cleanup(&profile);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
        drop(_lock);
        fs::remove_dir_all(profile).unwrap();
    }
}
