use crate::{Space, storage};
use reeflat_contract::{
    Fault, GenerationPointer, Hlc, SpaceManifest, canonical_json, now_ms, ordered_id, sha256,
};
use rusqlite::{Connection, ErrorCode, MAIN_DB, OpenFlags, params};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const META: &str = "
CREATE TABLE generations(id TEXT PRIMARY KEY, created_ms INTEGER NOT NULL, reason TEXT NOT NULL) STRICT;
CREATE TABLE settings(scope TEXT NOT NULL, key TEXT NOT NULL, value_json TEXT NOT NULL, PRIMARY KEY(scope,key)) STRICT;";
const SYNC: &str = "
CREATE TABLE changes(op_id TEXT PRIMARY KEY, hlc TEXT NOT NULL) STRICT;
CREATE TABLE outbox(op_id TEXT PRIMARY KEY REFERENCES changes) STRICT;
CREATE TABLE cursors(node_id TEXT PRIMARY KEY, hlc TEXT NOT NULL) STRICT;
CREATE TABLE checkpoints(peer TEXT PRIMARY KEY, watermark TEXT NOT NULL) STRICT;";
const LOCAL: &str = "
CREATE TABLE cache(key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT;
CREATE TABLE jobs(id TEXT PRIMARY KEY, status TEXT NOT NULL) STRICT;
CREATE TABLE audit(at_ms INTEGER NOT NULL, event TEXT NOT NULL, generation TEXT NOT NULL) STRICT;";

pub(crate) struct Stores {
    pub meta: Connection,
    pub records: Connection,
    pub sync: Connection,
    pub local: Connection,
}

fn files(pointer: &GenerationPointer) -> [&str; 4] {
    [&pointer.meta, &pointer.data, &pointer.sync, &pointer.local]
}

pub fn valid_generation_id(id: &str) -> bool {
    reeflat_contract::identity::valid_id(id)
        || id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn validate(manifest: &SpaceManifest) -> Result<(), Fault> {
    let mut seen = BTreeSet::new();
    if !valid_generation_id(&manifest.space_id) {
        return Err(Fault::Integrity);
    }
    for generation in std::iter::once(&manifest.active).chain(&manifest.history) {
        let mut names = BTreeSet::new();
        if !valid_generation_id(&generation.id) || !seen.insert(&generation.id) {
            return Err(Fault::Integrity);
        }
        for name in files(generation) {
            if !name.strip_suffix(".db").is_some_and(|stem| {
                !stem.is_empty()
                    && stem
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            }) || !names.insert(name)
            {
                return Err(Fault::Integrity);
            }
        }
    }
    Ok(())
}

pub(crate) fn sync_directory(path: &Path) -> Result<(), Fault> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(storage)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn atomic_json(path: &Path, value: &serde_json::Value) -> Result<(), Fault> {
    let staging = path.with_extension(ordered_id()?);
    let mut file = File::create_new(&staging).map_err(storage)?;
    file.write_all(&canonical_json(value)?).map_err(storage)?;
    file.sync_all().map_err(storage)?;
    drop(file);
    fs::rename(staging, path).map_err(storage)?;
    sync_directory(path.parent().ok_or(Fault::Invalid)?)
}

fn publish(root: &Path, manifest: &SpaceManifest) -> Result<(), Fault> {
    validate(manifest)?;
    atomic_json(&root.join("manifest.json"), &json!(manifest))
}

fn sqlite(error: rusqlite::Error) -> Fault {
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Fault::Corrupt,
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Fault::Busy,
        _ => Fault::Storage,
    }
}

fn configure(connection: &Connection) -> Result<(), Fault> {
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(sqlite)?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON;PRAGMA synchronous=FULL;PRAGMA trusted_schema=OFF;")
        .map_err(sqlite)?;
    let mode: String = connection
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(sqlite)?;
    if mode != "wal" {
        return Err(Fault::Storage);
    }
    Ok(())
}

fn schema_hash(connection: &Connection) -> Result<String, Fault> {
    let sql: Option<String> = connection
        .query_row(
            "SELECT group_concat(sql, char(10) ORDER BY type,name)
         FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    let sql = sql.ok_or(Fault::Corrupt)?;
    sha256(sql.as_bytes())
}

fn checked_file(path: &Path) -> Result<(), Fault> {
    let info = fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            Fault::Corrupt
        } else {
            Fault::Storage
        }
    })?;
    if info.is_symlink() {
        return Err(Fault::Integrity);
    }
    if !info.is_file() || info.len() < 512 {
        return Err(Fault::Corrupt);
    }
    Ok(())
}

fn inspect(path: &Path, space_id: &str, generation: &str, role: &str) -> Result<(), Fault> {
    checked_file(path)?;
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sqlite)?;
    connection
        .execute_batch("PRAGMA trusted_schema=OFF;")
        .map_err(sqlite)?;
    let result: String = connection
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(sqlite)?;
    if result != "ok" {
        return Err(Fault::Corrupt);
    }
    let signature = schema_hash(&connection)?;
    let matches: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM identity
         WHERE space_id=?1 AND generation=?2 AND role=?3 AND schema_hash=?4)",
            params![space_id, generation, role, signature],
            |row| row.get(0),
        )
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::Unknown) => Fault::Corrupt,
            _ => sqlite(error),
        })?;
    if !matches
        || connection
            .prepare("PRAGMA foreign_key_check")
            .map_err(sqlite)?
            .exists([])
            .map_err(sqlite)?
    {
        return Err(Fault::Corrupt);
    }
    Ok(())
}

fn generation_dir(root: &Path, pointer: &GenerationPointer) -> PathBuf {
    root.join("generations").join(&pointer.id)
}

fn require_directory(path: &Path) -> Result<(), Fault> {
    let attributes = fs::symlink_metadata(path).map_err(storage)?;
    if attributes.is_symlink() || !attributes.is_dir() {
        return Err(Fault::Integrity);
    }
    Ok(())
}

impl Stores {
    fn load(root: &Path, space_id: &str, pointer: &GenerationPointer) -> Result<Self, Fault> {
        let folder = generation_dir(root, pointer);
        if !folder.try_exists().map_err(storage)? {
            return Err(Fault::Corrupt);
        }
        require_directory(&folder)?;
        let roles = ["meta", "data", "sync", "local"];
        for (name, role) in files(pointer).into_iter().zip(roles) {
            inspect(&folder.join(name), space_id, &pointer.id, role)?;
        }
        let open = |name: &str| {
            let connection =
                Connection::open_with_flags(folder.join(name), OpenFlags::SQLITE_OPEN_READ_WRITE)
                    .map_err(sqlite)?;
            configure(&connection)?;
            Ok::<_, Fault>(connection)
        };
        Ok(Self {
            meta: open(&pointer.meta)?,
            records: open(&pointer.data)?,
            sync: open(&pointer.sync)?,
            local: open(&pointer.local)?,
        })
    }

    fn create(
        root: &Path,
        space_id: &str,
        source: Option<&Self>,
        reason: &str,
    ) -> Result<(GenerationPointer, Self), Fault> {
        let pointer = GenerationPointer {
            id: ordered_id()?,
            meta: "meta.db".into(),
            data: "data.db".into(),
            sync: "sync.db".into(),
            local: "local.db".into(),
        };
        let folder = generation_dir(root, &pointer);
        fs::create_dir(&folder).map_err(storage)?;
        let schemas = [
            ("meta", META),
            ("data", crate::sparse::SCHEMA),
            ("sync", SYNC),
            ("local", LOCAL),
        ];
        let originals =
            source.map(|prior| [&prior.meta, &prior.records, &prior.sync, &prior.local]);
        let node = ordered_id()?;
        for (index, (name, (role, schema))) in files(&pointer).into_iter().zip(schemas).enumerate()
        {
            let path = folder.join(name);
            if let Some(originals) = originals {
                originals[index]
                    .backup(MAIN_DB, &path, None)
                    .map_err(sqlite)?;
            }
            let connection = Connection::open(path).map_err(sqlite)?;
            configure(&connection)?;
            if source.is_none() {
                connection.execute_batch("CREATE TABLE identity(space_id TEXT NOT NULL,generation TEXT NOT NULL,role TEXT PRIMARY KEY,node_id TEXT NOT NULL,schema_hash TEXT NOT NULL) STRICT;").map_err(sqlite)?;
                connection.execute_batch(schema).map_err(sqlite)?;
                connection
                    .execute(
                        "INSERT INTO identity VALUES(?1,?2,?3,?4,?5)",
                        params![space_id, pointer.id, role, node, schema_hash(&connection)?],
                    )
                    .map_err(sqlite)?;
            } else {
                connection
                    .execute("UPDATE identity SET generation=?1", [&pointer.id])
                    .map_err(sqlite)?;
            }
        }
        sync_directory(&folder)?;
        sync_directory(&root.join("generations"))?;
        let stores = Self::load(root, space_id, &pointer)?;
        stores
            .meta
            .execute(
                "INSERT INTO generations VALUES(?1,?2,?3)",
                params![pointer.id, now_ms(), reason],
            )
            .map_err(storage)?;
        Ok((pointer, stores))
    }
}

fn quarantine(root: &Path, pointer: &GenerationPointer) -> Result<(), Fault> {
    let archive = root.join("quarantine");
    fs::create_dir_all(&archive).map_err(storage)?;
    require_directory(&archive)?;
    let source = generation_dir(root, pointer);
    let target = archive.join(&pointer.id);
    if source.try_exists().map_err(storage)? {
        require_directory(&source)?;
        if target.try_exists().map_err(storage)? {
            return Err(Fault::Integrity);
        }
        fs::rename(source, &target).map_err(storage)?;
        sync_directory(&archive)?;
        sync_directory(&root.join("generations"))?;
    } else if !target.try_exists().map_err(storage)? {
        fs::create_dir(&target).map_err(storage)?;
    }
    require_directory(&target)?;
    let report = target.join("evidence.json");
    if !report.try_exists().map_err(storage)? {
        let mut hashes = std::collections::BTreeMap::new();
        for name in files(pointer) {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let filename = format!("{name}{suffix}");
                let path = target.join(&filename);
                if path.try_exists().map_err(storage)? {
                    if !fs::symlink_metadata(&path).map_err(storage)?.is_file() {
                        return Err(Fault::Integrity);
                    }
                    hashes.insert(filename, Some(sha256(File::open(path).map_err(storage)?)?));
                } else if suffix.is_empty() {
                    hashes.insert(filename, None);
                }
            }
        }
        atomic_json(
            &report,
            &json!({"generation":pointer,"at_ms":now_ms(),"event":"quarantine","sha256":hashes}),
        )?;
    }
    Ok(())
}

impl Space {
    pub fn open(root: &Path) -> Result<Self, Fault> {
        Self::open_inner(root, false)
    }
    pub fn rebuild(root: &Path) -> Result<Self, Fault> {
        Self::open_inner(root, true)
    }

    fn open_inner(root: &Path, rebuild: bool) -> Result<Self, Fault> {
        let separate_stores = ["reeflat.json", "database", ".kernel.lock"]
            .iter()
            .any(|entry| root.join(entry).symlink_metadata().is_ok());
        if root
            .ancestors()
            .skip(1)
            .any(|parent| parent.join("reeflat.json").symlink_metadata().is_ok())
            || root.join(".reeflat-creating").symlink_metadata().is_ok()
            || separate_stores
                && (rebuild
                    || !["manifest.json", "space.lock"].iter().all(|entry| {
                        root.join(entry)
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file())
                    }))
        {
            return Err(Fault::RecoveryRequired);
        }
        fs::create_dir_all(root).map_err(storage)?;
        let root = root.canonicalize().map_err(storage)?;
        let lease = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("space.lock"))
            .map_err(storage)?;
        lease.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => Fault::Busy,
            _ => Fault::Storage,
        })?;
        let path = root.join("manifest.json");
        let generations = root.join("generations");
        let initial = !path.try_exists().map_err(storage)?;
        let (manifest, stores, changed) = if initial {
            if rebuild
                || separate_stores
                || generations.try_exists().map_err(storage)?
                || root.join("quarantine").try_exists().map_err(storage)?
            {
                return Err(Fault::RecoveryRequired);
            }
            fs::create_dir(&generations).map_err(storage)?;
            let space_id = ordered_id()?;
            let (active, stores) = Stores::create(&root, &space_id, None, "initialize")?;
            (
                SpaceManifest {
                    space_id,
                    active,
                    history: vec![],
                },
                stores,
                true,
            )
        } else {
            require_directory(&generations)?;
            if !fs::symlink_metadata(&path).map_err(storage)?.is_file() {
                return Err(Fault::Integrity);
            }
            let mut manifest: SpaceManifest =
                serde_json::from_slice(&fs::read(path).map_err(storage)?)
                    .map_err(|_| Fault::Integrity)?;
            validate(&manifest)?;
            let mut rejected = vec![];
            let mut healthy = None;
            for pointer in std::iter::once(&manifest.active).chain(&manifest.history) {
                match Stores::load(&root, &manifest.space_id, pointer) {
                    Ok(stores) => {
                        healthy = Some(stores);
                        break;
                    }
                    Err(Fault::Corrupt) if separate_stores => return Err(Fault::RecoveryRequired),
                    Err(Fault::Corrupt) => {
                        quarantine(&root, pointer)?;
                        rejected.push(pointer.id.clone());
                    }
                    Err(other) => return Err(other),
                }
            }
            if rejected.is_empty() {
                if rebuild {
                    return Err(Fault::Conflict);
                }
                (manifest, healthy.ok_or(Fault::RecoveryRequired)?, false)
            } else {
                if healthy.is_none() && !rebuild {
                    return Err(Fault::RecoveryRequired);
                }
                let event = if healthy.is_some() {
                    "restore"
                } else {
                    "rebuild"
                };
                let (active, stores) =
                    Stores::create(&root, &manifest.space_id, healthy.as_ref(), event)?;
                for id in &rejected {
                    stores
                        .local
                        .execute(
                            "INSERT INTO audit VALUES(?1,?2,?3)",
                            params![now_ms(), event, id],
                        )
                        .map_err(storage)?;
                }
                manifest
                    .history
                    .retain(|pointer| !rejected.contains(&pointer.id));
                manifest.active = active;
                (manifest, stores, true)
            }
        };
        let node = stores
            .meta
            .query_row("SELECT node_id FROM identity", [], |row| row.get(0))
            .map_err(storage)?;
        let mut space = Self {
            root,
            manifest,
            stores,
            clock: Hlc::new(node),
            _lease: lease,
            object_lock: Default::default(),
        };
        space.resume_log()?;
        if initial {
            space.import_workbench()?;
        }
        if changed {
            publish(&space.root, &space.manifest)?;
        }
        Ok(space)
    }

    pub fn manifest(&self) -> &SpaceManifest {
        &self.manifest
    }

    pub fn checkpoint(&mut self) -> Result<(), Fault> {
        self.publish_candidate("checkpoint", |_| Ok(()))
    }

    pub(crate) fn publish_candidate(
        &mut self,
        reason: &str,
        prepare: impl FnOnce(&mut Self) -> Result<(), Fault>,
    ) -> Result<(), Fault> {
        self.flush_changes()?;
        let (active, stores) = Stores::create(
            &self.root,
            &self.manifest.space_id,
            Some(&self.stores),
            reason,
        )?;
        let mut next = self.manifest.clone();
        next.history.insert(0, next.active);
        next.active = active;
        let mut candidate = Self {
            root: self.root.clone(),
            manifest: next,
            stores,
            clock: self.clock.clone(),
            _lease: self._lease.try_clone().map_err(storage)?,
            object_lock: self.object_lock.clone(),
        };
        prepare(&mut candidate)?;
        candidate.stores = Stores::load(
            &self.root,
            &candidate.manifest.space_id,
            &candidate.manifest.active,
        )?;
        if let Err(error) = publish(&self.root, &candidate.manifest) {
            if fs::read(self.root.join("manifest.json")).ok().as_deref()
                == Some(canonical_json(&json!(candidate.manifest))?.as_slice())
            {
                *self = candidate;
            }
            return Err(error);
        }
        *self = candidate;
        Ok(())
    }
}
