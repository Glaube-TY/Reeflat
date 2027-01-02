use super::*;
use argon2::{Algorithm, Argon2, Params, Version};
use std::{
    fs::{self, File},
    net::IpAddr,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Origins(BTreeMap<String, String>);

impl Origins {
    pub fn new(values: &[String]) -> Result<Self, &'static str> {
        let mut allowed = BTreeMap::new();
        for value in values {
            let parsed = url::Url::parse(value).map_err(|_| "origin")?;
            let (_, authority) = value.split_once("://").ok_or("origin")?;
            if !matches!(parsed.scheme(), "http" | "https")
                || value != &parsed.origin().ascii_serialization()
                || parsed.port() == Some(0)
                || authority.contains(['*', '@', '%'])
                || parsed
                    .host_str()
                    .is_none_or(|host| host.ends_with('.') || host.contains(".."))
                || allowed
                    .insert(authority.to_owned(), value.clone())
                    .is_some()
            {
                return Err("origin");
            }
        }
        if allowed.is_empty() {
            return Err("origin");
        }
        Ok(Self(allowed))
    }
    pub fn select(&self, headers: &axum::http::HeaderMap) -> Option<&str> {
        if headers.get_all("host").iter().count() != 1
            || headers.get_all("origin").iter().count() > 1
        {
            return None;
        }
        let origin = self.0.get(headers.get("host")?.to_str().ok()?)?;
        if let Some(requested) = headers.get("origin") {
            if requested.to_str().ok()? != origin {
                return None;
            }
        }
        Some(origin)
    }
    pub fn accepts_direct(&self, headers: &axum::http::HeaderMap) -> bool {
        self.select(headers).is_some() && !forwarded(headers)
    }
}
pub(super) fn forwarded(headers: &axum::http::HeaderMap) -> bool {
    headers
        .keys()
        .any(|k| k == "forwarded" || k.as_str().starts_with("x-forwarded-"))
}

const FORMAT: &[u8; 8] = b"RFARGON1";
pub struct NativePassword {
    path: PathBuf,
    record: [u8; 56],
}
impl NativePassword {
    pub fn strong(value: &str) -> bool {
        let chars = value.chars().collect::<Vec<_>>();
        (12..=1024).contains(&chars.len())
            && value.len() <= 1024
            && value.trim() == value
            && !value.chars().any(char::is_control)
            && chars
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                >= 5
            && !(1..=chars.len() / 2).any(|n| chars[n..] == chars[..chars.len() - n])
            && ![
                "123456789012",
                "abcdefghijkl",
                "password1234",
                "qwertyuiop12",
                "1234567890ab",
            ]
            .contains(&value.to_ascii_lowercase().as_str())
    }
    fn derive(password: &str, salt: &[u8]) -> io::Result<[u8; 32]> {
        let mut output = [0; 32];
        Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(19456, 2, 1, Some(32)).unwrap(),
        )
        .hash_password_into(password.as_bytes(), salt, &mut output)
        .map_err(|_| io::Error::other("derive"))?;
        Ok(output)
    }
    fn generate(path: PathBuf, password: &str) -> io::Result<Self> {
        if !Self::strong(password) {
            return Err(io::Error::other("password"));
        }
        let mut record = [0; 56];
        record[..8].copy_from_slice(FORMAT);
        getrandom::fill(&mut record[8..24]).map_err(|_| io::Error::other("random"))?;
        let digest = Self::derive(password, &record[8..24])?;
        record[24..].copy_from_slice(&digest);
        Ok(Self { path, record })
    }
    pub fn create(path: &Path, password: &str) -> io::Result<()> {
        let mut file = File::create_new(path)?;
        file.write_all(&Self::generate(path.to_owned(), password)?.record)?;
        file.sync_all()
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.symlink_metadata()?.is_file() || path.metadata()?.len() != 56 {
            return Err(io::Error::other("record"));
        }
        let mut record = [0; 56];
        io::Read::read_exact(&mut File::open(path)?, &mut record)?;
        if &record[..8] != FORMAT {
            return Err(io::Error::other("format"));
        }
        Ok(Self {
            path: path.into(),
            record,
        })
    }
    fn verify(&self, password: &str) -> bool {
        Self::derive(password, &self.record[8..24]).is_ok_and(|output| {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &self.record[24..]);
            hmac::verify(&key, &output, hmac::sign(&key, &self.record[24..]).as_ref()).is_ok()
        })
    }
    fn replace(&self, next: &str) -> io::Result<Self> {
        let updated = Self::generate(self.path.clone(), next)?;
        let pending = self.path.with_extension("pending");
        let mut file = File::create_new(&pending)?;
        file.write_all(&updated.record)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, &self.path)?;
        Ok(updated)
    }
}
#[derive(Default)]
pub struct Attempts(BTreeMap<IpAddr, (Instant, u8)>);
impl Attempts {
    pub fn admit(&mut self, ip: IpAddr) -> bool {
        self.0
            .retain(|_, (start, _)| start.elapsed() < Duration::from_secs(60));
        if self.0.len() >= 512 && !self.0.contains_key(&ip) {
            return false;
        }
        let entry = self.0.entry(ip).or_insert((Instant::now(), 0));
        if entry.1 >= 8 {
            return false;
        }
        entry.1 += 1;
        true
    }
}
pub(super) struct Access {
    pub(super) origins: Option<Origins>,
    pub(super) native: Option<tokio::sync::RwLock<Arc<NativePassword>>>,
    pub(super) revoked: tokio::sync::watch::Sender<u64>,
    pool: Arc<Semaphore>,
}
impl Access {
    pub(super) fn new(origins: Option<Origins>, native: Option<NativePassword>) -> Self {
        Self {
            origins,
            native: native.map(|v| tokio::sync::RwLock::new(Arc::new(v))),
            revoked: tokio::sync::watch::channel(0).0,
            pool: Arc::new(Semaphore::new(2)),
        }
    }
    async fn check(
        &self,
        credential: Arc<NativePassword>,
        password: String,
    ) -> Result<bool, StatusCode> {
        let slot = self
            .pool
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            credential.verify(&password)
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }
}
impl Server {
    pub(super) async fn authenticate(
        self: &Arc<Self>,
        ip: IpAddr,
        body: &Value,
        client: Option<(&str, &str)>,
        origin: &str,
        change: Option<&str>,
    ) -> Response {
        if !self.attempts.lock().unwrap().admit(ip) {
            return busy("60");
        }
        let password = body["password"].as_str().unwrap_or_default();
        if body.as_object().map(|v| v.len()) != Some(if change.is_some() { 3 } else { 1 })
            || password.is_empty()
            || password.len() > 1024
        {
            return reject(400);
        }
        let Some(lock) = &self.access.native else {
            if change.is_some() {
                return reject(404);
            }
            return if same(&self.config.password, password) {
                self.issue(client, origin)
            } else {
                reject(401)
            };
        };
        if let Some(owner) = change {
            let next = body["next"].as_str().unwrap_or_default();
            if next == password || !NativePassword::strong(next) || body["confirm"] != next {
                return reject(400);
            }
            let service = self.clone();
            let (password, next, owner) = (password.to_owned(), next.to_owned(), owner.to_owned());
            return tokio::spawn(async move {
                let mut record = service.access.native.as_ref().unwrap().write().await;
                if !service.authenticated(&owner) {
                    return reject(401);
                }
                let previous = record.clone();
                let Ok(slot) = service.access.pool.clone().try_acquire_owned() else {
                    return busy("1");
                };
                let result = tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    if !previous.verify(&password) {
                        return Ok(None);
                    }
                    previous.replace(&next).map(Some)
                })
                .await;
                match result {
                    Ok(Ok(Some(saved))) => {
                        *record = Arc::new(saved);
                        let owners = std::mem::take(&mut *service.sessions.lock().unwrap());
                        service.access.revoked.send_modify(|v| *v += 1);
                        service.downloads.lock().unwrap().clear();
                        for key in owners.keys() {
                            service.retire(key, None)
                        }
                        #[cfg(unix)]
                        if File::open(record.path.parent().unwrap())
                            .and_then(|dir| dir.sync_all())
                            .is_err()
                        {
                            return reject(503);
                        }
                        reject(204)
                    }
                    Ok(Ok(None)) => reject(401),
                    _ => reject(503),
                }
            })
            .await
            .unwrap_or_else(|_| reject(503));
        }
        let record = lock.read().await;
        match self.access.check(record.clone(), password.into()).await {
            Ok(true) if client.is_none_or(|(owner, _)| self.authenticated(owner)) => {
                self.issue(client, origin)
            }
            Ok(_) => reject(401),
            Err(code) => reject(code.as_u16()),
        }
    }
}

#[test]
fn origins_are_pairs_not_independent_sets() {
    for invalid in [
        "null",
        "http://*",
        "https://a/",
        "http://b?q",
        "https://a#f",
        "http://u@server",
        "http://a:0",
        "http://010.1",
        "http://a:80",
        "ftp://host",
    ] {
        assert!(Origins::new(&[invalid.into()]).is_err(), "{invalid}")
    }
    let origins = Origins::new(&["http://lan:8081".into(), "https://external".into()]).unwrap();
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("host", "lan:8081".parse().unwrap());
    for invalid in ["null", "https://external", "http://lan:8082"] {
        headers.insert("origin", invalid.parse().unwrap());
        assert!(!origins.accepts_direct(&headers))
    }
    headers.insert("origin", "http://lan:8081".parse().unwrap());
    assert!(origins.accepts_direct(&headers));
    for key in ["forwarded", "x-forwarded-proto", "origin", "host"] {
        let mut copy = headers.clone();
        copy.append(key, "http://lan:8081".parse().unwrap());
        assert!(!origins.accepts_direct(&copy))
    }
}
#[test]
fn salted_records_and_attempt_budget() {
    for bad in [
        "abcdefabcdef",
        "123456789012",
        "ab12",
        " abcdef123456",
        "试试试试试试试试试试试试",
    ] {
        assert!(!NativePassword::strong(bad))
    }
    let mut limiter = Attempts::default();
    for i in 0..9 {
        assert_eq!(limiter.admit([10, 0, 0, 1].into()), i < 8)
    }
    assert!(limiter.admit([10, 0, 0, 2].into()));
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("auth");
    let phrase = "青山落日听潮归来有风相伴";
    NativePassword::create(&path, phrase).unwrap();
    let first = NativePassword::open(&path).unwrap();
    assert!(first.verify(phrase));
    let second = first.replace(phrase).unwrap();
    assert_ne!(first.record, second.record);
    assert!(!second.verify("wrong"));
    fs::write(&path, b"invalid").unwrap();
    assert!(NativePassword::open(&path).is_err());
}
