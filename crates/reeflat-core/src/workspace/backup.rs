use super::*;
use std::io::{Seek, SeekFrom, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};
const META: &str = "backup_metadata.json";
const INDEX: &str = "backup_members.ndjson";
const LIMIT: u64 = 1 << 40;
const UPGRADE: Error = Error("upgrade_required");
const SERVER: &str = "files/.platform/server.key";
const INCOMING: &str = "files/.platform/attachment-staging/";
const OBJECTS: &str = "files/.platform/attachments/";
impl From<zip::result::ZipError> for Error {
    fn from(_: zip::result::ZipError) -> Self {
        BAD
    }
}
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackupMetadata {
    pub required_features: Vec<String>,
    pub format: String,
    pub schema: i32,
    pub min_app_version: String,
    pub scope: String,
    pub encryption: String,
    pub member_index: Member,
    pub backup_id: String,
    pub data_space_id: String,
    pub created_at: i64,
    pub files_count: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snapshot: bool,
}
fn managed(name: &str) -> bool {
    name == "reeflat.json"
        || matches!(
            name.split('/').next(),
            Some("database" | "files" | "plugins" | "themes" | "icons")
        )
}
fn valid(name: &str) -> bool {
    name.len() <= 4096
        && managed(name)
        && !name.eq_ignore_ascii_case(SERVER)
        && name.split('/').all(leaf)
}
pub(super) fn release(s: &str) -> Result<semver::Version> {
    let v = semver::Version::parse(s).map_err(|_| BAD)?;
    require(
        v.build.is_empty()
            && v.major.max(v.minor).max(v.patch) < 1_000_000_000
            && (v.pre.is_empty()
                || v.pre.as_str().strip_prefix("rc.").is_some_and(|n| {
                    n.parse::<u32>()
                        .is_ok_and(|x| (1..1_000_000_000).contains(&x))
                })),
        BAD,
    )?;
    Ok(v)
}
pub(super) fn limits(count: usize, meta: u64, index: u64) -> Result<()> {
    require(
        (1..=262144).contains(&count) && (1..=65536).contains(&meta) && index <= 64 << 20,
        BAD,
    )
}
pub(super) fn metadata(raw: &[u8], count: usize, index: u64) -> Result<BackupMetadata> {
    limits(count, raw.len() as u64, index)?;
    let value = wire::decode_value(raw).map_err(|_| BAD)?;
    let features = value.get("requiredFeatures").map(encode).transpose()?;
    reeflat_contract::foundation::check_features(
        "restore",
        features.as_deref(),
        &BTreeSet::from([SPARSE_FORMAT.into()]),
    )
    .map_err(|s| {
        if s == "unsupported_required_feature" {
            UPGRADE
        } else {
            BAD
        }
    })?;
    let m: BackupMetadata = serde_json::from_slice(raw)?;
    require(
        m.required_features == [SPARSE_FORMAT]
            && m.format == "reeflat-backup"
            && m.schema == 1
            && m.scope == "workspace-full"
            && m.encryption == "none"
            && m.created_at > 0
            && is_id(&m.backup_id)
            && is_id(&m.data_space_id)
            && m.files_count == count
            && m.member_index.path == INDEX
            && m.member_index.bytes == index
            && valid_digest(&m.member_index.sha256),
        BAD,
    )?;
    require(
        release(APP_VERSION)? >= release(&m.min_app_version)?,
        UPGRADE,
    )?;
    Ok(m)
}
fn transfer(mut input: impl Read, mut out: impl Write, limit: u64) -> Result<(u64, String)> {
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let mut total = 0;
    let mut buffer = [0; 32768];
    loop {
        let n = input.read(&mut buffer).map_err(|_| BAD)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        require(total <= limit, BAD)?;
        sum.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
    }
    Ok((total, attachments::hex_digest(sum)))
}
fn immutable_object(name: &str) -> bool {
    name.starts_with(OBJECTS)
        || name
            .strip_prefix("files/.platform/transfers/")
            .is_some_and(valid_digest)
        || name
            .strip_prefix("files/")
            .and_then(|path| path.split_once('/'))
            .and_then(|(_, path)| path.strip_prefix(".reeflat/versions/"))
            .is_some_and(is_id)
}
fn walk(root: &Path, dir: &str, names: &mut Vec<String>, large: &mut Vec<String>) -> Result<()> {
    let folder = root.join(dir);
    let pin = Pin::new(&folder)?;
    for entry in entries(&folder)? {
        let leaf_name = entry.file_name().and_then(|v| v.to_str()).ok_or(UNSAFE)?;
        if dir == "files/.platform"
            && leaf_name.strip_prefix(".reeflat-").is_some_and(is_id)
            && entry.is_dir()
        {
            continue;
        }
        if dir == "files/.platform/transfers"
            && (leaf_name.strip_prefix(".reeflat-").is_some_and(is_id)
                || [".incoming", ".verified", ".migration"]
                    .iter()
                    .any(|suffix| leaf_name.strip_suffix(suffix).is_some_and(valid_digest)))
        {
            continue;
        }
        let name = format!("{dir}/{leaf_name}");
        require(present(&entry)?, CHANGED)?;
        if entry.is_dir() {
            walk(root, &name, names, large)?;
            continue;
        }
        if name.eq_ignore_ascii_case(SERVER) {
            continue;
        }
        if (dir.starts_with("plugins") || dir.starts_with("themes"))
            && (matches!(
                leaf_name,
                "package.reefplugin" | "package.reeftheme" | "package.reeficon"
            ) || leaf_name.strip_prefix(".staging-").is_some_and(is_id))
        {
            continue;
        }
        require(valid(&name), UNSAFE)?;
        if name.starts_with(OBJECTS) || name.starts_with(INCOMING) {
            large.push(name)
        } else {
            names.push(name)
        }
    }
    pin.verify()
}
impl Stores {
    pub(super) fn sources(&self) -> Result<Vec<String>> {
        let mut names = vec![];
        let mut large = vec![];
        if present(&self.path.join("database/manifest.json"))? {
            names.push("database/manifest.json".into())
        }
        names.extend([FLOOR.into(), "reeflat.json".into()]);
        for dir in ["files", "plugins", "themes", "icons"] {
            if dir == "files" || present(&self.path.join(dir))? {
                walk(&self.path, dir, &mut names, &mut large)?
            }
        }
        names.extend(large);
        Ok(names)
    }
    pub(super) fn backup(&self, output: &Path, snapshot: bool) -> Result<BackupMetadata> {
        self.check()?;
        Archive {
            path: &self.path,
            g: &self.g,
            db: &self.db,
            members: self.sources()?,
        }
        .write(
            output,
            snapshot,
            || {},
            |_, metadata| {
                self.check()?;
                Ok(metadata)
            },
        )
    }
}
pub(super) struct Archive<'a> {
    pub path: &'a Path,
    pub g: &'a Generation,
    pub db: &'a [Connection; 4],
    pub members: Vec<String>,
}
impl Archive<'_> {
    pub(super) fn write<T>(
        self,
        output: &Path,
        snapshot: bool,
        release: impl FnOnce(),
        verify: impl FnOnce(&Path, BackupMetadata) -> Result<T>,
    ) -> Result<T> {
        let parent = output.parent().ok_or(UNSAFE)?;
        #[cfg(windows)]
        if !snapshot {
            let lower = output.to_string_lossy().replace('/', "\\").to_lowercase();
            let base = self
                .path
                .to_string_lossy()
                .replace('/', "\\")
                .to_lowercase();
            if let Some(relative) = lower.strip_prefix(&format!("{base}\\")) {
                require(!managed(&relative.replace('\\', "/")), UNSAFE)?
            }
        }
        require(
            output.is_absolute()
                && output
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(leaf),
            UNSAFE,
        )?;
        if snapshot {
            require(parent == self.path.join("database/snapshots"), UNSAFE)?
        } else if let Ok(name) = output.strip_prefix(self.path) {
            require(
                !managed(&name.to_string_lossy().replace('\\', "/").to_lowercase()),
                UNSAFE,
            )?
        }
        ensure_dir(parent)?;
        let pin = Pin::new(parent)?;
        require(!present(output)?, CONFLICT)?;
        let stage = Staging::new(parent)?;
        let archive = stage.path.join("backup.zip");
        let mut zip = ZipWriter::new(File::create_new(&archive)?);
        let mut index = vec![];
        let mut names = BTreeSet::new();
        let mut add = |name: String, path: &Path| -> Result<()> {
            require(valid(&name) && names.insert(name.to_lowercase()), UNSAFE)?;
            let mut file = open_file(path)?;
            let before = file.metadata()?;
            let method = if snapshot || immutable_object(&name) || name.starts_with(INCOMING) {
                CompressionMethod::Stored
            } else {
                CompressionMethod::Deflated
            };
            zip.start_file(
                &name,
                SimpleFileOptions::default()
                    .compression_method(method)
                    .large_file(before.len() >= u32::MAX as u64),
            )?;
            let (bytes, sha256) = transfer(&mut file, &mut zip, LIMIT)?;
            require(
                before.len() == bytes
                    && before.modified()? == file.metadata()?.modified()?
                    && file_id(path)? == paths::identity(&file)?,
                CHANGED,
            )?;
            index.extend(encode(&Member {
                path: name,
                bytes,
                sha256,
            })?);
            index.push(b'\n');
            limits(names.len(), 1, index.len() as u64)
        };
        for name in self.members.iter().filter(|n| !immutable_object(n)) {
            add(name.clone(), &self.path.join(name))?
        }
        release();
        for (i, role) in ROLES.iter().enumerate() {
            self.db[i].backup("main", stage.path.join(role), None)?;
            if self.db[i].is_readonly("main")? {
                self.db[i].execute_batch("ROLLBACK")?;
            }
        }
        let state = Connection::open_with_flags(
            stage.path.join("state"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        recovery::references(self.path, &state)?;
        drop(state);
        for role in ROLES {
            let copy = stage.path.join(role);
            add(
                format!("{GENERATIONS}/{}/{role}.sqlite", self.g.generation),
                &copy,
            )?;
        }
        for name in self.members.into_iter().filter(|n| immutable_object(n)) {
            let file = self.path.join(&name);
            add(name, &file)?
        }
        let m = BackupMetadata {
            required_features: self.g.required_features.clone(),
            format: "reeflat-backup".into(),
            schema: 1,
            min_app_version: APP_VERSION.into(),
            scope: "workspace-full".into(),
            encryption: "none".into(),
            member_index: Member {
                path: INDEX.into(),
                bytes: index.len() as u64,
                sha256: digest(&index),
            },
            backup_id: id()?,
            data_space_id: self.g.space_id.clone(),
            created_at: now(),
            files_count: names.len(),
            snapshot,
        };
        let mut raw = encode(&m)?;
        raw.push(10);
        limits(names.len(), raw.len() as u64, index.len() as u64)?;
        for (name, body) in [(INDEX, index), (META, raw)] {
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )?;
            zip.write_all(&body)?
        }
        zip.finish()?.sync_all()?;
        let stamp = || -> Result<_> {
            let file = open_file(&archive)?;
            let stat = file.metadata()?;
            Ok((identity(&file)?, stat.len(), stat.modified()?))
        };
        let original = stamp()?;
        let result = verify(&archive, m)?;
        pin.verify()?;
        require(stamp()? == original, CHANGED)?;
        #[cfg(target_os = "android")]
        move_private(&archive, output)?;
        #[cfg(not(target_os = "android"))]
        {
            fs::hard_link(&archive, output)?;
            fs::remove_file(archive)?;
        }
        pin.sync()?;
        Ok(result)
    }
}
pub(super) fn ensure_dir(path: &Path) -> Result<()> {
    require(
        path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
        UNSAFE,
    )?;
    if !present(path)? {
        ensure_dir(path.parent().ok_or(UNSAFE)?)?;
        fs::create_dir(path)?
    }
    ancestry(path)?;
    Pin::new(path)?;
    Ok(())
}
fn checked_entries(file: &mut File) -> Result<usize> {
    let len = file.metadata()?.len();
    let tail = len.min(65557);
    file.seek(SeekFrom::End(-(tail as i64)))?;
    let mut bytes = vec![0; tail as usize];
    file.read_exact(&mut bytes)?;
    let pos = bytes
        .windows(4)
        .rposition(|b| b == b"PK\x05\x06")
        .ok_or(BAD)?;
    let end = &bytes[pos..];
    require(
        end.len() >= 22
            && end.len() == 22 + usize::from(u16::from_le_bytes(end[20..22].try_into().unwrap())),
        BAD,
    )?;
    let mut count = u16::from_le_bytes(end[10..12].try_into().unwrap()) as u64;
    if pos >= 20 && &bytes[pos - 20..pos - 16] == b"PK\x06\x07" {
        let offset = u64::from_le_bytes(bytes[pos - 12..pos - 4].try_into().unwrap());
        file.seek(SeekFrom::Start(offset))?;
        let mut record = [0; 40];
        file.read_exact(&mut record).map_err(|_| BAD)?;
        require(&record[..4] == b"PK\x06\x06", BAD)?;
        count = u64::from_le_bytes(record[32..].try_into().unwrap())
    }
    require((3..=262146).contains(&count), BAD)?;
    file.rewind()?;
    Ok(count as usize)
}
pub(super) fn members(
    raw: &[u8],
    m: &BackupMetadata,
    sizes: &BTreeMap<String, u64>,
) -> Result<Vec<Member>> {
    require(
        m.member_index.bytes == raw.len() as u64 && m.member_index.sha256 == digest(raw),
        BAD,
    )?;
    let mut found = BTreeSet::new();
    let mut result = vec![];
    for line in raw.split_inclusive(|b| *b == b'\n') {
        require(line.len() <= 32768 && result.len() < m.files_count, BAD)?;
        let member: Member = wire::decode(line).map_err(|_| BAD)?;
        require(
            valid(&member.path)
                && valid_digest(&member.sha256)
                && sizes.get(&member.path) == Some(&member.bytes)
                && found.insert(member.path.clone()),
            BAD,
        )?;
        result.push(member)
    }
    require(result.len() == m.files_count, BAD)?;
    Ok(result)
}
pub(super) fn unpack(
    mut source: File,
    stage: &Path,
    snapshot: Option<&Snapshot>,
    secrets: &dyn SecretProtector,
) -> Result<BackupMetadata> {
    let count = checked_entries(&mut source)?;
    let mut zip = ZipArchive::new(source)?;
    require(zip.len() == count, BAD)?;
    let mut sizes = BTreeMap::new();
    let mut folded = BTreeSet::new();
    for i in 0..count {
        let f = zip.by_index(i)?;
        let name = f.name();
        require(
            f.name_raw() == name.as_bytes()
                && f.is_file()
                && f.unix_mode()
                    .is_none_or(|v| matches!(v & 0o170000, 0 | 0o100000))
                && folded.insert(name.to_lowercase())
                && f.size() <= LIMIT
                && (matches!(name, META | INDEX) || valid(name)),
            BAD,
        )?;
        sizes.insert(name.to_string(), f.size());
    }
    let meta = *sizes.get(META).ok_or(BAD)?;
    let idx = *sizes.get(INDEX).ok_or(BAD)?;
    limits(count - 2, meta, idx)?;
    let mut raw = vec![];
    transfer(zip.by_name(META)?, &mut raw, meta)?;
    let m = metadata(&raw, count - 2, idx)?;
    require(
        snapshot.is_some() == m.snapshot
            && snapshot
                .is_none_or(|s| s.space_id == m.data_space_id && s.created_at == m.created_at),
        BAD,
    )?;
    raw.clear();
    transfer(zip.by_name(INDEX)?, &mut raw, idx)?;
    let list = members(&raw, &m, &sizes)?;
    let mut required = 64u64 << 20;
    for entry in &list {
        required = required.checked_add(entry.bytes).ok_or(BAD)?;
        let name = entry.path.to_lowercase();
        if name.starts_with(OBJECTS) || name.starts_with(INCOMING) {
            require(name.rsplit('/').next().is_some_and(valid_digest), BAD)?
        }
    }
    require(
        snapshots::available(stage)?.1 >= required,
        Error("insufficient_storage"),
    )?;
    for entry in list {
        let path = stage.join(&entry.path);
        ensure_dir(path.parent().ok_or(BAD)?)?;
        let mut file = File::create_new(&path)?;
        let (size, hash) = transfer(zip.by_name(&entry.path)?, &mut file, entry.bytes)?;
        require(hash == entry.sha256 && size == entry.bytes, BAD)?;
        file.sync_all()?;
    }
    for dir in REQUIRED_DIRS {
        ensure_dir(&stage.join(dir))?
    }
    write_new(&stage.join(".kernel.lock"), b"")?;
    let g = Generation::decode(&read(&stage.join("reeflat.json"), 4096)?, secrets)?;
    require(
        g.space_id == m.data_space_id
            && snapshot.is_none_or(|s| s.device_id == g.device_id && s.generation == g.generation),
        GROUP,
    )?;
    recovery::layout(stage, &g)?;
    recovery::inspect(stage, &g, false)?;
    if let Some(s) = snapshot
        && !present(&stage.join(RECOVERY))?
    {
        write_new(&stage.join(RECOVERY), s.id.as_bytes())?
    }
    Ok(m)
}
pub(super) fn restore(
    source: &Path,
    target: &Path,
    secrets: &dyn SecretProtector,
    snapshot: Option<&Snapshot>,
    server_key: Option<&[u8]>,
) -> Result<BackupMetadata> {
    let parent = target.parent().ok_or(UNSAFE)?;
    for ancestor in target.ancestors().skip(1) {
        if present(ancestor)? {
            require(!present(&ancestor.join("reeflat.json"))?, UNSAFE)?
        }
    }
    ensure_dir(parent)?;
    destination(target)?;
    let pin = Pin::new(parent)?;
    let original = if present(target)? {
        let original = Pin::new(target)?;
        require(entries(target)?.is_empty(), CONFLICT)?;
        Some(original)
    } else {
        None
    };
    let mut stage = Staging::new(parent)?;
    let file = open_file(source)?;
    if let Some(s) = snapshot {
        require(
            reeflat_contract::sha256(&file).map_err(|_| BAD)? == s.sha256,
            BAD,
        )?
    }
    let metadata = unpack(file, &stage.path, snapshot, secrets)?;
    let restored = Generation::decode(&read(&stage.path.join("reeflat.json"), 4096)?, secrets)?;
    database::upgrade_history(&restored.directory(&stage.path), &restored)?;
    if let Some(key) = server_key {
        require(key.len() == 32, BAD)?;
        write_new(&stage.path.join(SERVER), key)?
    }
    pin.verify()?;
    if let Some(original) = original {
        original.verify()?;
        require(entries(target)?.is_empty(), CONFLICT)?;
        drop(original);
        #[cfg(windows)]
        fs::remove_dir(target)?;
    } else {
        require(!present(target)?, CONFLICT)?
    }
    fs::rename(&stage.path, target)?;
    stage.keep = true;
    pin.sync()?;
    Ok(metadata)
}
impl Root {
    pub fn create_backup(&self, output: &Path) -> Result<BackupMetadata> {
        let _reader = self.snapshot_writer.lock().unwrap();
        self.inner.lock().unwrap().backup(output, false)
    }
    pub fn prepare_restore(&self, source: &Path, target: &Path) -> Result<BackupMetadata> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let key = stores.path.join(SERVER);
        let key = if present(&key)? {
            Some(read(&key, 32)?)
        } else {
            None
        };
        restore(
            source,
            target,
            stores.secrets.as_ref(),
            None,
            key.as_deref(),
        )
    }
}
pub fn restore_backup(
    source: &Path,
    target: &Path,
    secrets: &dyn SecretProtector,
) -> Result<BackupMetadata> {
    restore(source, target, secrets, None, None)
}
