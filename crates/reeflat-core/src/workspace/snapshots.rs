use super::*;
use reeflat_contract::broker::{Context, UpdateGate as Admission};
pub(super) const SNAPSHOTS: &str = "database/snapshots/stream-2";
const PIN: &str = "database/snapshots/stream-2/pre-update.pin.seal";
const SCOPE: &str = "reeflat-pre-update-pin:2";
const PERIOD: Duration = Duration::from_secs(900);
#[derive(Default)]
pub(super) struct Rotation {
    pub writes: u64,
    pub saved: u64,
    stamp: u128,
    failure: i64,
    release: String,
    proven: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub id: String,
    pub kind: String,
    pub created_at: i64,
    pub space_id: String,
    pub device_id: String,
    pub generation: String,
    pub sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdatePin {
    snapshot_id: String,
    space_id: String,
    device_id: String,
    generation: String,
    created_at: i64,
    sha256: String,
    saved_at: String,
    journal_state: String,
    target_version: String,
    pinned_at: i64,
}
impl Stores {
    pub(super) fn changed(&mut self) {
        self.rotation.writes += 1;
        self.rotation.stamp = elapsed().as_nanos().max(self.rotation.stamp + 1)
    }
    fn archive(&self, key: &str, ext: &str) -> PathBuf {
        self.path.join(SNAPSHOTS).join(format!("{key}.{ext}"))
    }
    fn pin_record(&self) -> Result<Option<UpdatePin>> {
        let path = self.path.join(PIN);
        if !present(&path)? {
            return Ok(None);
        }
        let p: UpdatePin = wire::decode(&self.secrets.unprotect(SCOPE, &read(&path, 8192)?)?)
            .map_err(|_| GROUP)?;
        require(
            is_id(&p.snapshot_id)
                && p.space_id == self.g.space_id
                && p.device_id == self.g.device_id
                && p.generation == self.g.generation
                && p.pinned_at > 0
                && backup::release(&p.target_version).is_ok(),
            GROUP,
        )?;
        Ok(Some(p))
    }
    fn record(&self, key: &str) -> Result<Snapshot> {
        require(is_id(key), DENIED)?;
        let seal = read(&self.archive(key, "seal"), 8192)?;
        let s: Snapshot = wire::decode(
            &self
                .secrets
                .unprotect(&format!("reeflat-snapshot:{key}"), &seal)?,
        )
        .map_err(|_| GROUP)?;
        require(
            s.id == key
                && s.space_id == self.g.space_id
                && s.device_id == self.g.device_id
                && s.generation == self.g.generation
                && s.kind == "hot"
                && s.created_at > 0,
            GROUP,
        )?;

        Ok(s)
    }
    fn list(&mut self) -> Result<Vec<Snapshot>> {
        let dir = self.path.join(SNAPSHOTS);
        let mut list = vec![];
        if present(&dir)? {
            for path in entries(&dir)? {
                if let Some(key) = path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.strip_suffix(".seal"))
                    .filter(|s| is_id(s))
                {
                    match self.record(key) {
                        Ok(s) => list.push(s),
                        Err(_) => {
                            if self.rotation.failure == 0 {
                                self.rotation.failure = now()
                            }
                        }
                    }
                }
            }
        }
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(list)
    }

    fn trim_verified(&self, newest: &str, pinned: &str, verified: Vec<Snapshot>) -> Result<()> {
        let mut count = usize::from(!newest.is_empty());
        for s in verified {
            if s.id == newest || s.id == pinned {
                continue;
            }
            count += 1;
            if count > 3 {
                for ext in ["seal", "zip"] {
                    fs::remove_file(self.archive(&s.id, ext))?
                }
            }
        }
        Pin::new(&self.path.join(SNAPSHOTS))?.sync()
    }
    fn capture_key(&self) -> Result<String> {
        require(
            !present(
                &self
                    .path
                    .join("files/.platform/transfers/space-join.pending"),
            )?,
            CONFLICT,
        )?;
        id()
    }

    fn seal_snapshot(&self, record: Snapshot) -> Result<Snapshot> {
        let key = &record.id;
        let seal = self
            .secrets
            .protect(&format!("reeflat-snapshot:{key}"), &encode(&record)?)?;
        write_new(&self.archive(key, "seal"), &seal)?;
        require(record == self.record(key)?, BAD)?;
        Ok(record)
    }
}
fn verified_snapshots(path: &Path, mut previous: Vec<Snapshot>) -> Vec<Snapshot> {
    previous.retain(|s| {
        let file = path.join(SNAPSHOTS).join(format!("{}.zip", s.id));
        recovery::hash_file(&file).is_ok_and(|(_, hash)| hash == s.sha256)
    });
    previous
}
fn database_stamp(cut: &backup::Cut) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for role in ROLES {
        for suffix in ["", "-wal"] {
            let path = cut
                .g
                .directory(&cut.path)
                .join(format!("{role}.sqlite{suffix}"));
            if present(&path)? {
                let (bytes, sum) = recovery::hash_file(&path)?;
                hash.update(&encode(&(role, suffix, bytes, sum))?);
            }
        }
    }
    Ok(attachments::hex_digest(hash))
}
fn content_stamp(cut: &backup::Cut) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    cut.members.visit(true, |name, size, _| {
        let (bytes, sha256) = recovery::hash_file(&cut.path.join(name))?;
        require(bytes == size, CHANGED)?;
        hash.update(&encode(&Member {
            path: name.into(),
            bytes,
            sha256,
        })?);
        Ok(())
    })?;
    Ok(attachments::hex_digest(hash))
}
fn verify_archive(
    archive: &Path,
    key: String,
    m: BackupMetadata,
    g: &Generation,
    secrets: &dyn SecretProtector,
) -> Result<Snapshot> {
    let record = Snapshot {
        id: key,
        kind: "hot".into(),
        created_at: m.created_at,
        space_id: m.data_space_id,
        device_id: g.device_id.clone(),
        generation: g.generation.clone(),
        sha256: recovery::hash_file(archive)?.1,
    };
    #[cfg(target_os = "android")]
    let stage = Staging::new(archive.parent().ok_or(UNSAFE)?)?;
    #[cfg(not(target_os = "android"))]
    let stage = Staging::new(&std::env::temp_dir())?;
    backup::unpack(open_file(archive)?, &stage.path, Some(&record), secrets)?;
    require(record.sha256 == recovery::hash_file(archive)?.1, BAD)?;
    Ok(record)
}
fn rotate(inner: &Mutex<Stores>, after_cut: impl FnOnce()) -> Result<()> {
    let (key, archive, secrets, previous) = {
        let mut stores = inner.lock().unwrap();
        if stores.rotation.writes == stores.rotation.saved {
            return Ok(());
        }
        stores.check()?;
        let key = stores.capture_key()?;
        let archive = stores.archive(&key, "zip");
        (key, archive, stores.secrets.clone(), stores.list()?)
    };
    let cut = backup::Cut::capture(inner)?;
    let g = cut.g.clone();
    let writes = cut.writes;
    let (snapshot, mut stores, previous) =
        cut.archive()
            .write(&archive, true, after_cut, |staged, metadata, _| {
                let snapshot = verify_archive(staged, key, metadata, &g, secrets.as_ref())?;
                let previous = if previous.len() > 2 {
                    verified_snapshots(&cut.path, previous)
                } else {
                    vec![]
                };
                let current = inner.lock().unwrap();
                require(current.g == g, CHANGED)?;
                current.check()?;
                Ok((snapshot, current, previous))
            })?;
    let mut pin = stores.pin_record()?;
    let snapshot = stores.seal_snapshot(snapshot)?;
    if pin.as_ref().is_some_and(|p| {
        p.snapshot_id == stores.rotation.release && snapshot.created_at > p.pinned_at
    }) {
        fs::remove_file(stores.path.join(PIN))?;
        pin = None;
    }
    stores.trim_verified(
        &snapshot.id,
        pin.as_ref().map_or("", |p| &p.snapshot_id),
        previous,
    )?;
    stores.rotation.saved = writes;
    Ok(())
}
#[test]
fn snapshot_cut_preserves_cross_store_boundary_without_blocking_writes() -> Result<()> {
    let (_parent, secrets, root) = super::tests::create()?;
    rotate(&root.inner, || {
        let mut live = root.inner.try_lock().expect("released after cut");
        for db in &live.db {
            db.pragma_update(None, "user_version", 2).unwrap();
        }
        live.changed();
    })?;
    let snapshot = root.snapshots()?.0.remove(0);
    let restored = root.restore_snapshot(&snapshot.id, snapshot.created_at)?;
    let g = Generation::decode(
        &read(&restored.join("reeflat.json"), 4096)?,
        secrets.as_ref(),
    )?;
    for db in database::connections(&g.directory(&restored), false)? {
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            1
        );
    }
    let live = root.inner.lock().unwrap();
    assert_eq!(live.rotation.writes, live.rotation.saved + 1);
    Ok(())
}
fn trace(stage: &str, started: std::time::Instant) {
    if cfg!(debug_assertions) && std::env::var_os("REEFLAT_SERVICE_TRACE").is_some() {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            json!({"event":"snapshot","stage":stage,"elapsedUs":started.elapsed().as_micros()})
        );
    }
}
fn tick(gate: &UpdateGate, inner: &Mutex<Stores>, writer: &Mutex<()>) -> Result<()> {
    let Some((_, _guard)) = gate.enter(&Context::default(), false) else {
        return Ok(());
    };
    let _writer = writer.lock().unwrap();
    let started = std::time::Instant::now();
    let result = rotate(inner, || {
        trace("cut", started);
    });
    trace("complete", started);
    inner.lock().unwrap().rotation.failure = if result.is_err() { now() } else { 0 };
    result
}
impl Root {
    pub(super) fn start(stores: Stores) -> Result<Self> {
        let cursor_key =
            ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
                .map_err(|_| BAD)?;
        let inner = Arc::new(Mutex::new(stores));
        let gate = UpdateGate::default();
        let (stop, receiver) = std::sync::mpsc::channel();
        let snapshot_writer = Arc::new(Mutex::new(()));
        let writer = snapshot_writer.clone();
        let state = inner.clone();
        let admission = gate.clone();
        let worker = std::thread::Builder::new().spawn(move || {
            while matches!(
                receiver.recv_timeout(PERIOD),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let _ = tick(&admission, &state, &writer);
            }
        })?;
        Ok(Self {
            file_cache: Arc::default(),
            aggregate_pages: Mutex::default(),
            record_index: Mutex::default(),
            cursor_key,
            inner,
            gate,
            stop,
            listeners: Mutex::default(),
            history_consumer: Mutex::default(),
            sparse_writer: Mutex::default(),
            sparse_cache: Mutex::default(),
            retention_start: Mutex::new(std::time::Instant::now()),
            writes: WriteTurns::default(),
            worker: Some(worker),
            snapshot_writer,
        })
    }
    pub fn rotate_snapshots(&self) -> Result<()> {
        tick(&self.gate, &self.inner, &self.snapshot_writer)
    }
    pub fn snapshots(&self) -> Result<(Vec<Snapshot>, i64, String)> {
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let pinned = stores
            .pin_record()?
            .map_or(String::new(), |p| p.snapshot_id);
        Ok((stores.list()?, stores.rotation.failure, pinned))
    }
    pub fn restore_snapshot(&self, key: &str, created: i64) -> Result<PathBuf> {
        let _writer = self.snapshot_writer.lock().unwrap();
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let s = stores.record(key).map_err(|_| CONFLICT)?;
        require(s.created_at == created, CONFLICT)?;
        let target = stores
            .path
            .parent()
            .ok_or(UNSAFE)?
            .join(format!("reeflat-restored-{}", id()?));
        let source = stores.archive(key, "zip");
        let secrets = stores.secrets.clone();
        drop(stores);
        backup::restore(&source, &target, secrets.as_ref(), Some(&s), None)?;
        Ok(target)
    }
    pub fn ensure_pre_update(&self, target: &str) -> Result<Snapshot> {
        require(backup::release(target).is_ok(), DENIED)?;
        let _writer = self.snapshot_writer.lock().unwrap();
        let cut = backup::Cut::capture(&self.inner)?;
        let (old, stamp, key, archive, secrets) = {
            let stores = self.inner.lock().unwrap();
            require(
                stores.g == cut.g && stores.rotation.writes == cut.writes,
                CHANGED,
            )?;
            let old = stores
                .pin_record()?
                .filter(|p| {
                    p.snapshot_id == stores.rotation.proven
                        && p.saved_at == stores.rotation.stamp.to_string()
                        && stores.rotation.writes == stores.rotation.saved
                })
                .and_then(|p| {
                    stores
                        .record(&p.snapshot_id)
                        .ok()
                        .filter(|s| s.created_at == p.created_at && s.sha256 == p.sha256)
                });
            let key = stores.capture_key()?;
            let archive = stores.archive(&key, "zip");
            (
                old,
                stores.rotation.stamp,
                key,
                archive,
                stores.secrets.clone(),
            )
        };
        let database = database_stamp(&cut)?;
        let fingerprint = |content: String| -> Result<String> {
            Ok(digest(encode(&(&database, content, stamp, cut.writes))?))
        };
        let previous = self.inner.lock().unwrap().list()?;
        let previous = if previous.len() > 3 || old.is_some() {
            verified_snapshots(&cut.path, previous)
        } else {
            vec![]
        };
        let mut reuse = None;
        if let Some(s) = old {
            if previous.contains(&s) {
                let mark = fingerprint(content_stamp(&cut)?)?;
                cut.members.verify(&cut.path)?;
                if self
                    .inner
                    .lock()
                    .unwrap()
                    .pin_record()?
                    .is_some_and(|p| p.journal_state == mark)
                {
                    reuse = Some((s, mark));
                }
            }
        }
        let (s, before) = if let Some(pair) = reuse {
            pair
        } else {
            cut.archive().write(
                &archive,
                true,
                || {},
                |stage, m, content| {
                    let snapshot = verify_archive(stage, key, m, &cut.g, secrets.as_ref())?;
                    cut.members.verify(&cut.path)?;
                    let live = self.inner.lock().unwrap();
                    live.check()?;
                    require(live.g == cut.g && live.rotation.stamp == stamp, CHANGED)?;
                    Ok((snapshot, fingerprint(content)?))
                },
            )?
        };
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        require(stores.g == cut.g && stores.rotation.stamp == stamp, CHANGED)?;
        if s.id != stores.rotation.proven {
            stores.seal_snapshot(s.clone())?;
        }
        let pin = UpdatePin {
            snapshot_id: s.id.clone(),
            space_id: s.space_id.clone(),
            device_id: s.device_id.clone(),
            generation: s.generation.clone(),
            created_at: s.created_at,
            sha256: s.sha256.clone(),
            saved_at: stores.rotation.stamp.to_string(),
            journal_state: before,
            target_version: target.into(),
            pinned_at: now(),
        };
        let seal = stores.secrets.protect(SCOPE, &encode(&pin)?)?;
        replace(&stores.path.join(PIN), &seal)?;
        require(
            stores.pin_record()?.is_some_and(|p| p.snapshot_id == s.id),
            GROUP,
        )?;
        stores.rotation.proven = s.id.clone();
        stores.rotation.release.clear();
        stores.rotation.saved = stores.rotation.writes;
        stores.trim_verified("", &s.id, previous)?;
        Ok(s)
    }
    pub fn release_pre_update(&self, stable: bool, safe_mode: bool) -> Result<()> {
        let _writer = self.snapshot_writer.lock().unwrap();
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        if !stable || safe_mode {
            stores.rotation.release.clear();
            return Err(DENIED);
        }
        let Some(p) = stores.pin_record()? else {
            return Ok(());
        };
        require(p.target_version == APP_VERSION, CONFLICT)?;
        let previous = stores.list()?;
        let path = stores.path.clone();
        let generation = stores.g.clone();
        drop(stores);
        let verified = verified_snapshots(&path, previous);
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        require(
            stores.g == generation
                && stores
                    .pin_record()?
                    .is_some_and(|v| v.snapshot_id == p.snapshot_id),
            CHANGED,
        )?;
        if verified
            .iter()
            .any(|s| s.id != p.snapshot_id && s.created_at > p.pinned_at)
        {
            fs::remove_file(stores.path.join(PIN))?;
            return stores.trim_verified("", "", verified);
        }
        stores.rotation.release = p.snapshot_id;
        Err(CONFLICT)
    }
}

#[cfg(windows)]
pub(super) fn available(path: &Path) -> Result<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            name: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let name = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut bytes = 0;
    require(
        unsafe {
            GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut bytes,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } != 0,
        UNSAFE,
    )?;
    Ok((u64::from(name[0]), bytes))
}
#[cfg(unix)]
pub(super) fn available(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| UNSAFE)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    require(
        unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } == 0,
        UNSAFE,
    )?;
    let stat = unsafe { stat.assume_init() };
    Ok((path.metadata()?.dev(), stat.f_bavail * stat.f_frsize))
}
