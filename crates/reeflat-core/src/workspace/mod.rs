use base64::{Engine, engine::general_purpose::STANDARD};
use reeflat_contract::{APP_VERSION, SPARSE_FORMAT, identity::is_id, ordered_id, wire};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
mod attachments;
mod paths;
pub use attachments::{AttachmentReader, AttachmentWriter, attachment_length};
use paths::*;
mod application;
mod backup;
pub mod catalog;
mod database;
mod file_cache;
mod local_history;
mod position;
mod preferences;
pub mod records;
mod recovery;
mod retention;
mod revisions;
mod service;
mod snapshots;
pub mod sync;
pub use preferences::*;
pub use recovery::prepare_previous_index;
mod gate;
pub use application::*;
pub use backup::*;
pub use gate::*;
pub use service::*;
pub use snapshots::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);
pub type Result<T> = std::result::Result<T, Error>;
const BAD: Error = Error("incompatible_root");
const GROUP: Error = Error("workspace_group_unproven");
const LOST: Error = Error("workspace_identity_lost");
const UNSAFE: Error = Error("unsafe_path");
const IN_USE: Error = Error("root_in_use");
const CHANGED: Error = Error("external_change");
const CONFLICT: Error = Error("conflict");
const DENIED: Error = Error("forbidden");
const INVALID: Error = Error("invalid_argument");
const UNSUPPORTED: Error = Error("unsupported_format");
const CONFIRM: Error = Error("directory_confirmation_required");
const UNKNOWN: Error = Error("unknown");
const FORMAT: &str = "reeflat-workspace";
const PURPOSE: &str = "reeflat-workspace-generation:1";
const FLOOR: &str = "database/format-workspace-2";
const LOCAL_STORAGE: &[u8] = b"Reeflat device-local storage; excluded from synchronization.\n";
const GENERATIONS: &str = "database/generations";
const ROLES: [&str; 4] = ["core", "state", "index", "runtime"];
const RECOVERY: &str = "files/.platform/recovery/offline-snapshot";
const REQUIRED_DIRS: [&str; 7] = [
    "database",
    "plugins",
    "themes",
    "files",
    "files/.platform",
    "files/.platform/recovery",
    "files/.platform/transfers",
];
impl Error {
    pub fn workspace_code(self) -> &'static str {
        match self {
            BAD => "workspace_incomplete",
            CHANGED => "workspace_changed",
            GROUP
            | LOST
            | UNSAFE
            | IN_USE
            | UNSUPPORTED
            | CONFIRM
            | Error(
                "workspace_name_conflict" | "insufficient_storage" | "workspace_upgrade_failed",
            ) => self.0,
            _ => "workspace_unavailable",
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::StorageFull => Error("insufficient_storage"),
            std::io::ErrorKind::NotFound => BAD,
            _ => UNKNOWN,
        }
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Error("insufficient_storage"),
            Some(rusqlite::ErrorCode::DatabaseBusy) => IN_USE,
            _ => BAD,
        }
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        BAD
    }
}
fn require(ok: bool, err: Error) -> Result<()> {
    if ok { Ok(()) } else { Err(err) }
}
fn id() -> Result<String> {
    ordered_id().map_err(|_| UNKNOWN)
}
fn digest(bytes: impl AsRef<[u8]>) -> String {
    let bytes = bytes.as_ref();
    if bytes.len() < 65536 {
        return reeflat_contract::sha256(bytes).unwrap();
    }
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    context.update(bytes);
    attachments::hex_digest(context)
}
fn note_revisions(info: &mut Value, bytes: &[u8]) {
    if info["fileExtension"] != "md" {
        return;
    }
    let Ok(source) = std::str::from_utf8(bytes) else {
        return;
    };
    note_text_revisions(info, source);
}
fn note_text_revisions(info: &mut Value, source: &str) {
    #[cfg(test)]
    file_cache::measure(|work| work.note_parses += 1);
    let Some(front) = source.trim_start_matches('\u{feff}').strip_prefix("---\n") else {
        return;
    };
    let Some((metadata, body)) = front.split_once("\n---\n") else {
        return;
    };
    let meaningful = metadata
        .lines()
        .filter(|line| !line.trim_start().starts_with("\"updated\":"))
        .collect::<Vec<_>>()
        .join("\n");
    info["metadataRevision"] = json!(digest(meaningful));
    info["bodyRevision"] = json!(digest(body));
}

#[test]
fn note_parts_have_independent_revisions() {
    let parts = |title: &str, stamp: u8, body: &str| {
        let mut info = json!({"fileExtension":"md"});
        note_revisions(
            &mut info,
            format!("---\n\"title\": \"{title}\"\n\"updated\": {stamp}\n---\n{body}").as_bytes(),
        );
        info
    };
    let first = parts("Book", 1, "A");
    let renamed = parts("Index", 2, "A");
    let edited = parts("Index", 3, "B");
    assert_ne!(first["metadataRevision"], renamed["metadataRevision"]);
    assert_eq!(first["bodyRevision"], renamed["bodyRevision"]);
    assert_eq!(edited["metadataRevision"], renamed["metadataRevision"]);
    assert_ne!(edited["bodyRevision"], renamed["bodyRevision"]);
}

fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
#[cfg(test)]
mod tests;
fn elapsed() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}
fn now() -> i64 {
    elapsed().as_secs() as i64
}
fn utc() -> Result<String> {
    time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]Z"
        ))
        .map_err(|_| BAD)
}
fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    wire::to_json(v).map_err(|_| BAD)
}
fn canonical(v: &Value) -> Result<String> {
    String::from_utf8(wire::canonical(v).map_err(|_| BAD)?).map_err(|_| BAD)
}
pub trait SecretProtector: Send + Sync {
    fn kind(&self) -> &str;
    fn protect(&self, scope: &str, plain: &[u8]) -> Result<Vec<u8>>;
    fn unprotect(&self, scope: &str, sealed: &[u8]) -> Result<Vec<u8>>;
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Generation {
    pub required_features: Vec<String>,
    pub format: String,
    pub format_version: i64,
    pub created_at: String,
    pub generation: String,
    pub store_group_id: String,
    pub space_id: String,
    pub device_id: String,
    pub core_id: String,
    pub state_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub join_receipt: String,
}
#[derive(Serialize, Deserialize)]
struct Sealed {
    #[serde(flatten)]
    generation: Generation,
    #[serde(default)]
    seal: String,
}
pub fn validate_manifest(source: &[u8]) -> Result<()> {
    let fields = wire::decode_value(source).map_err(|_| BAD)?;
    require(!fields["format"].is_null(), BAD)?;
    require(fields["format"] == FORMAT, UNSUPPORTED)?;
    require(fields.get("formatVersion").is_some(), BAD)?;
    require(fields["formatVersion"].as_i64() == Some(2), UNSUPPORTED)?;
    if let Some(features) = fields.get("requiredFeatures") {
        require(
            features == &json!([]) || features == &json!([SPARSE_FORMAT]),
            UNSUPPORTED,
        )?
    }
    time::OffsetDateTime::parse(
        fields["createdAt"].as_str().ok_or(BAD)?,
        &time::format_description::well_known::Rfc3339,
    )
    .map_err(|_| BAD)?;
    require(
        fields["requiredFeatures"] == json!([SPARSE_FORMAT]),
        UNSUPPORTED,
    )
}
impl Generation {
    fn directory(&self, path: &Path) -> PathBuf {
        path.join(GENERATIONS).join(&self.generation)
    }
    fn validate(&self) -> Result<()> {
        let ids = [
            &self.generation,
            &self.store_group_id,
            &self.space_id,
            &self.device_id,
            &self.core_id,
            &self.state_id,
        ];
        require(
            ids.iter().all(|s| is_id(s)) && BTreeSet::from(ids).len() == 6,
            GROUP,
        )
    }
    pub fn sealed(&self, secrets: &dyn SecretProtector) -> Result<Vec<u8>> {
        self.validate()?;
        let seal = secrets
            .protect(PURPOSE, &encode(self)?)
            .map_err(|_| GROUP)?;
        require(!seal.is_empty(), GROUP)?;
        encode(&Sealed {
            generation: self.clone(),
            seal: STANDARD.encode(seal),
        })
    }
    pub fn decode(raw: &[u8], secrets: &dyn SecretProtector) -> Result<Self> {
        require(raw.len() <= 4096, BAD)?;
        validate_manifest(raw)?;
        let sealed: Sealed = serde_json::from_slice(raw)?;
        let g = sealed.generation;
        g.validate()?;
        require(!sealed.seal.is_empty(), GROUP)?;
        let plain = secrets
            .unprotect(PURPOSE, &STANDARD.decode(sealed.seal).map_err(|_| BAD)?)
            .map_err(|_| GROUP)?;
        require(plain == encode(&g)?, GROUP)?;
        Ok(g)
    }
}
pub enum Intent<'a> {
    Select {
        expected: &'a str,
        confirm: &'a dyn Fn(&str) -> bool,
    },
    Resume {
        expected: &'a str,
    },
    Create,
    Blank,
    Join {
        space: &'a str,
        device: &'a str,
    },
}
fn directory_snapshot(
    path: &Path,
    selected: bool,
    locked: bool,
) -> Result<Vec<(PathBuf, u64, SystemTime)>> {
    let mut result = vec![];
    for item in entries(path)? {
        let name = item
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(UNSAFE)?
            .to_lowercase();
        if locked && name == ".kernel.lock" {
            continue;
        }
        require(selected, BAD)?;
        require(
            !matches!(
                name.as_str(),
                "database"
                    | "files"
                    | "plugins"
                    | "themes"
                    | "icons"
                    | ".kernel.lock"
                    | "core.sqlite"
                    | "state.sqlite"
                    | "runtime.sqlite"
                    | "index.sqlite"
                    | "manifest.json"
                    | "space.lock"
                    | "generations"
            ) && !name.starts_with(".reeflat")
                && !name.starts_with("reeflat.json")
                && !name.contains(".sqlite-"),
            Error("workspace_name_conflict"),
        )?;
        present(&item)?;
        let meta = item.symlink_metadata()?;
        result.push((item, meta.len(), meta.modified()?))
    }
    Ok(result)
}
#[derive(Default)]
struct WriteTurns {
    next: std::sync::atomic::AtomicUsize,
    serving: Mutex<usize>,
    advanced: std::sync::Condvar,
}
struct AggregateTable {
    groups: Mutex<Connection>,
    summary: Value,
}
struct AggregatePage {
    owner: String,
    reader: String,
    scope: String,
    table: Arc<AggregateTable>,
}
pub struct Root {
    file_cache: Arc<Mutex<file_cache::Pool>>,
    aggregate_pages: Mutex<std::collections::VecDeque<AggregatePage>>,
    record_index: Mutex<()>,
    cursor_key: ring::hmac::Key,
    writes: WriteTurns,
    listeners: Mutex<Vec<std::sync::Weak<catalog::Host>>>,
    history_consumer: Mutex<()>,
    sparse_writer: Mutex<()>,
    sparse_cache: Mutex<records::SparseCache>,
    retention_start: Mutex<std::time::Instant>,
    inner: Arc<Mutex<Stores>>,
    pub gate: UpdateGate,
    stop: std::sync::mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    snapshot_writer: Arc<Mutex<()>>,
}
struct Stores {
    attachments: attachments::Grants,
    publication_configured: bool,
    maintenance_guard: Option<fn(&Self) -> Result<bool>>,
    retention_reader: Option<retention::Reader>,
    db: [Connection; 4],
    path: PathBuf,
    g: Generation,
    secrets: Arc<dyn SecretProtector>,
    offline: bool,
    pin: Pin,
    folder: Pin,
    _lease: File,
    _device: Box<dyn Send>,
    identities: Vec<Identity>,
    rotation: Rotation,
}
impl Stores {
    fn check(&self) -> Result<()> {
        self.pin.verify()?;
        self.folder.verify()?;
        require(
            Generation::decode(
                &read(&self.path.join("reeflat.json"), 4096)?,
                self.secrets.as_ref(),
            )? == self.g,
            GROUP,
        )?;
        let dir = self.g.directory(&self.path);
        for (role, identity) in ROLES.iter().zip(&self.identities) {
            require(
                file_id(&dir.join(format!("{role}.sqlite")))? == *identity,
                CHANGED,
            )?
        }
        Ok(())
    }
}
impl Root {
    fn record_writer(&self) -> std::sync::MutexGuard<'_, Stores> {
        let queue = &self.writes;
        let ticket = queue
            .next
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut serving = queue
            .advanced
            .wait_while(queue.serving.lock().unwrap(), |current| *current != ticket)
            .unwrap();
        let stores = self.inner.lock().unwrap();
        *serving = ticket.wrapping_add(1);
        drop(serving);
        queue.advanced.notify_all();
        stores
    }
    fn records_waiting(&self) -> bool {
        let Ok(serving) = self.writes.serving.try_lock() else {
            return true;
        };
        *serving != self.writes.next.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn open(
        path: &Path,
        intent: Intent<'_>,
        secrets: Arc<dyn SecretProtector>,
    ) -> Result<Self> {
        destination(path)?;
        let exists = present(path)?;
        require(!exists || !present(&path.join("manifest.json"))?, BAD)?;
        let selected = matches!(intent, Intent::Select { .. });
        let expected = match intent {
            Intent::Select { expected, .. } | Intent::Resume { expected } => expected,
            _ => "",
        };
        let manifest = path.join("reeflat.json");
        let has_manifest = present(&manifest)?;
        let database = present(&path.join("database"))?;
        let creating = matches!(intent, Intent::Create | Intent::Blank | Intent::Join { .. })
            || selected && !has_manifest && !database;
        require(expected.is_empty() || is_id(expected) && database, LOST)?;
        if creating {
            require(expected.is_empty() && !database && !has_manifest, LOST)?;
            if !exists {
                fs::create_dir(path)?;
                Pin::new(path.parent().ok_or(UNSAFE)?)?.sync()?
            }
        } else {
            require(exists && !entries(path)?.is_empty(), LOST)?
        }
        let pin = Pin::new(path)?;
        let lock_path = path.join(".kernel.lock");
        let (g, lease) = if creating {
            let g = Generation {
                required_features: vec![SPARSE_FORMAT.into()],
                format: FORMAT.into(),
                format_version: 2,
                created_at: utc()?,
                generation: id()?,
                store_group_id: id()?,
                core_id: id()?,
                state_id: id()?,
                space_id: if let Intent::Join { space, .. } = intent {
                    space.into()
                } else {
                    id()?
                },
                device_id: if let Intent::Join { device, .. } = intent {
                    device.into()
                } else {
                    id()?
                },
                join_receipt: String::new(),
            };
            g.validate()?;
            let before = directory_snapshot(path, selected, false)?;
            if !before.is_empty() {
                let Intent::Select { confirm, .. } = intent else {
                    return Err(BAD);
                };
                let started = std::time::Instant::now();
                require(
                    confirm("initialize") && started.elapsed() <= Duration::from_secs(120),
                    CONFIRM,
                )?;
                pin.verify()?;
                require(before == directory_snapshot(path, true, false)?, CHANGED)?
            }
            let lease = lock(&lock_path, true)?;
            require(before == directory_snapshot(path, selected, true)?, CHANGED)?;
            write_new(&path.join(".reeflat-creating"), FORMAT.as_bytes())?;
            for dir in REQUIRED_DIRS {
                fs::create_dir(path.join(dir))?
            }
            fs::create_dir(path.join(GENERATIONS))?;
            fs::create_dir(g.directory(path))?;
            database::initialize(
                path,
                &g,
                !matches!(intent, Intent::Blank | Intent::Join { .. }),
            )?;
            write_new(&manifest, &g.sealed(secrets.as_ref())?)?;
            write_new(&path.join(FLOOR), b"")?;
            fs::remove_file(path.join(".reeflat-creating"))?;
            pin.sync()?;
            (g, lease)
        } else {
            require(!present(&path.join(".reeflat-migration-fixture"))?, BAD)?;
            let original = if has_manifest {
                read(&manifest, 4096)?
            } else {
                require(selected, GROUP)?;
                recovery::recover_manifest(path, &intent, secrets.as_ref())?
            };
            let g = Generation::decode(&original, secrets.as_ref())?;
            recovery::layout(path, &g)?;
            require(expected.is_empty() || expected == g.space_id, LOST)?;
            if !present(&lock_path)? {
                recovery::inspect(path, &g, false)?;
            }
            (g, lock(&lock_path, false)?)
        };
        let folder = Pin::new(&g.directory(path))?;
        let device = device_lock(&digest(format!("{}\n{}", g.space_id, g.device_id)))?;
        retention::recover(path, &g, secrets.as_ref())?;
        recovery::inspect(path, &g, true)?;
        pin.verify()?;
        folder.verify()?;
        for dir in ["plugins", "themes"] {
            if !present(&path.join(dir))? {
                fs::create_dir(path.join(dir))?
            }
        }
        for dir in ["database", "files/.platform"] {
            let marker = path.join(dir).join(".nosync");
            let bytes = LOCAL_STORAGE;
            if present(&marker)? {
                require(read(&marker, 256)? == bytes, BAD)?
            } else {
                write_new(&marker, bytes)?
            }
        }
        let pending = recovery::snapshot_pending(path, &g, secrets.as_ref());
        database::upgrade_history(&g.directory(path), &g)?;
        recovery::state_admission(path, &g, secrets.as_ref())?;
        let clean = path.join(recovery::CLEAN);
        if present(&clean)? {
            open_file(&clean)?;
            fs::remove_file(clean)?
        }
        let dir = g.directory(path);
        let identities = ROLES
            .map(|role| file_id(&dir.join(format!("{role}.sqlite"))))
            .into_iter()
            .collect::<Result<_>>()?;
        let db = database::connections(&dir, false)?;
        let mut stores = Stores {
            attachments: Default::default(),
            publication_configured: true,
            maintenance_guard: None,
            retention_reader: None,
            db,
            path: path.into(),
            offline: present(&path.join(RECOVERY))?,
            g,
            secrets,
            pin,
            folder,
            _lease: lease,
            _device: device,
            identities,
            rotation: Rotation::default(),
        };
        stores.check()?;
        stores.settle_sparse_uploads()?;
        if pending {
            stores.changed()
        }
        Self::start(stores)
    }
    pub fn ready_generation(&self) -> Result<Generation> {
        let stores = self.inner.lock().map_err(|_| BAD)?;
        stores.check()?;
        require(!stores.offline, LOST)?;
        for connection in &stores.db {
            connection.query_row("SELECT rootpage FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
        }
        Ok(stores.g.clone())
    }
    pub fn generation(&self) -> Generation {
        self.inner.lock().unwrap().g.clone()
    }
    pub fn offline(&self) -> bool {
        self.inner.lock().unwrap().offline
    }
    #[cfg(test)]
    fn initial_workspace(&self) -> Result<(String, String, String)> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        Ok(stores.db[1].query_row("SELECT name,module_key,view_key FROM workspaces JOIN workspace_panels USING(workspace_id) ORDER BY position LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
        if let Ok(mut stores) = self.inner.lock() {
            let _ = stores.save_clean();
        }
    }
}
