use super::*;
use reeflat_contract::broker::{Context, UpdateGate as Admission};
const SNAPSHOTS: &str = "database/snapshots";
const PIN: &str = "database/snapshots/pre-update.pin.seal";
const SCOPE: &str = "reeflat-pre-update-pin";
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
    fn record(&self, key: &str, verify: bool) -> Result<Snapshot> {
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
        if verify {
            require(
                s.sha256 == recovery::hash_file(&self.archive(key, "zip"))?.1,
                BAD,
            )?
        }
        Ok(s)
    }
    fn list(&mut self, verify: bool) -> Result<Vec<Snapshot>> {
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
                    match self.record(key, verify) {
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
    fn trim(&mut self, newest: &str, pinned: &str) -> Result<()> {
        let mut count = usize::from(!newest.is_empty());
        for s in self.list(true)? {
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
    fn capture(&self) -> Result<Snapshot> {
        require(
            !present(
                &self
                    .path
                    .join("files/.platform/transfers/space-join.pending"),
            )?,
            CONFLICT,
        )?;
        let key = id()?;
        let archive = self.archive(&key, "zip");
        let m = self.backup(&archive, true)?;
        let record = Snapshot {
            id: key.clone(),
            kind: "hot".into(),
            created_at: m.created_at,
            space_id: m.data_space_id,
            device_id: self.g.device_id.clone(),
            generation: self.g.generation.clone(),
            sha256: recovery::hash_file(&archive)?.1,
        };
        let stage = Staging::new(&std::env::temp_dir())?;
        backup::unpack(
            open_file(&archive)?,
            &stage.path,
            Some(&record),
            self.secrets.as_ref(),
        )?;
        let seal = self
            .secrets
            .protect(&format!("reeflat-snapshot:{key}"), &encode(&record)?)?;
        write_new(&self.archive(&key, "seal"), &seal)?;
        require(record == self.record(&key, true)?, BAD)?;
        Ok(record)
    }
    fn rotate(&mut self) -> Result<()> {
        if self.rotation.writes == self.rotation.saved {
            return Ok(());
        }
        let mut pin = self.pin_record()?;
        let snapshot = self.capture()?;
        if pin.as_ref().is_some_and(|p| {
            p.snapshot_id == self.rotation.release && snapshot.created_at > p.pinned_at
        }) {
            fs::remove_file(self.path.join(PIN))?;
            pin = None;
        }
        self.trim(&snapshot.id, pin.as_ref().map_or("", |p| &p.snapshot_id))?;
        self.rotation.saved = self.rotation.writes;
        Ok(())
    }
    fn watermark(&self) -> Result<(String, u64)> {
        let mut names = self.sources()?;
        for role in ROLES {
            let db = format!("{GENERATIONS}/{}/{role}.sqlite", self.g.generation);
            let wal = format!("{db}-wal");
            names.push(db);
            if present(&self.path.join(&wal))? {
                names.push(wal)
            }
        }
        let mut stamps = vec![];
        let mut total = 0;
        for name in names {
            let path = self.path.join(&name);
            let (size, hash) = recovery::hash_file(&path)?;
            total += size + 4096 + 2 * name.len() as u64;
            stamps.push((name, size, hash, path.metadata()?.modified()?))
        }
        Ok((
            digest(encode(&(
                stamps,
                self.rotation.writes,
                self.rotation.stamp,
            ))?),
            total,
        ))
    }
}
fn tick(gate: &UpdateGate, inner: &Mutex<Stores>) -> Result<()> {
    let Some((_, _guard)) = gate.enter(&Context::default(), false) else {
        return Ok(());
    };
    let mut stores = inner.lock().unwrap();
    let result = stores.rotate();
    stores.rotation.failure = if result.is_err() { now() } else { 0 };
    result
}
impl Root {
    pub(super) fn start(stores: Stores) -> Result<Self> {
        let inner = Arc::new(Mutex::new(stores));
        let gate = UpdateGate::default();
        let (stop, receiver) = std::sync::mpsc::channel();
        let state = inner.clone();
        let admission = gate.clone();
        let worker = std::thread::Builder::new().spawn(move || {
            while matches!(
                receiver.recv_timeout(PERIOD),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let _ = tick(&admission, &state);
            }
        })?;
        Ok(Self {
            inner,
            gate,
            stop,
            listeners: Mutex::default(),
            history_consumer: Mutex::default(),
            worker: Some(worker),
        })
    }
    pub fn rotate_snapshots(&self) -> Result<()> {
        tick(&self.gate, &self.inner)
    }
    pub fn snapshots(&self) -> Result<(Vec<Snapshot>, i64, String)> {
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let pinned = stores
            .pin_record()?
            .map_or(String::new(), |p| p.snapshot_id);
        Ok((stores.list(false)?, stores.rotation.failure, pinned))
    }
    pub fn restore_snapshot(&self, key: &str, created: i64) -> Result<PathBuf> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let s = stores.record(key, true).map_err(|_| CONFLICT)?;
        require(s.created_at == created, CONFLICT)?;
        let target = stores
            .path
            .parent()
            .ok_or(UNSAFE)?
            .join(format!("reeflat-restored-{}", id()?));
        backup::restore(
            &stores.archive(key, "zip"),
            &target,
            stores.secrets.as_ref(),
            Some(&s),
            None,
        )?;
        Ok(target)
    }
    pub fn ensure_pre_update(&self, target: &str) -> Result<Snapshot> {
        require(backup::release(target).is_ok(), DENIED)?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let (before, size) = stores.watermark()?;
        let old = stores.pin_record()?;
        let reuse = old
            .filter(|p| {
                p.snapshot_id == stores.rotation.proven
                    && p.journal_state == before
                    && p.saved_at == stores.rotation.stamp.to_string()
                    && stores.rotation.writes == stores.rotation.saved
            })
            .and_then(|p| {
                stores
                    .record(&p.snapshot_id, true)
                    .ok()
                    .filter(|s| s.created_at == p.created_at && s.sha256 == p.sha256)
            });
        let s = if let Some(record) = reuse {
            record
        } else {
            snapshot_budget(&stores.path, size)?;
            stores.capture()?
        };
        require(before == stores.watermark()?.0, CONFLICT)?;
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
        stores.trim("", &s.id)?;
        Ok(s)
    }
    pub fn release_pre_update(&self, stable: bool, safe_mode: bool) -> Result<()> {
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
        if stores
            .list(true)?
            .iter()
            .any(|s| s.id != p.snapshot_id && s.created_at > p.pinned_at)
        {
            fs::remove_file(stores.path.join(PIN))?;
            return stores.trim("", "");
        }
        stores.rotation.release = p.snapshot_id;
        Err(CONFLICT)
    }
}
fn snapshot_budget(root: &Path, size: u64) -> Result<()> {
    let scratch = std::env::temp_dir();
    let (a, b) = (available(root)?, available(&scratch)?);
    let required = 2 * size + (64 << 20);
    require(
        a.1.min(b.1) >= if a.0 == b.0 { required * 2 } else { required },
        Error("insufficient_storage"),
    )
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
