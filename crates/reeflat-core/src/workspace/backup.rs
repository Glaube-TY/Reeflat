use super::*;
use std::io::{Seek, SeekFrom, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};
const META: &str = "backup_metadata.json";
const INDEX: &str = "backup_members.ndjson";
mod inventory;
#[cfg(test)]
mod tests;
pub(super) use inventory::Members;
const PAYLOAD: &str = "backup_payload.bin";
const LINE: usize = 32768;
const SPACE: Error = Error("insufficient_storage");
const UPGRADE: Error = Error("upgrade_required");
const SERVER: &str = "files/.platform/server.key";
const INCOMING: &str = "files/.platform/attachment-staging/";
const OBJECTS: &str = "files/.platform/attachments/";
impl From<zip::result::ZipError> for Error {
    fn from(error: zip::result::ZipError) -> Self {
        match error {
            zip::result::ZipError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => SPACE,
            _ => BAD,
        }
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
    if name.starts_with("database/") && !matches!(name, FLOOR | "database/manifest.json") {
        return name
            .strip_prefix("database/generations/")
            .and_then(|s| s.split_once('/'))
            .is_some_and(|(generation, file)| {
                is_id(generation)
                    && file
                        .strip_suffix(".sqlite")
                        .is_some_and(|role| ROLES.contains(&role))
            });
    }
    name.len() <= 4096
        && managed(name)
        && name != "database"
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
    require(count > 0 && (1..=65536).contains(&meta) && index > 0, BAD)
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
            && m.schema == 2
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
pub(super) fn transfer(
    mut input: impl Read,
    mut out: impl Write,
    limit: u64,
) -> Result<(u64, String)> {
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let mut total = 0u64;
    let mut buffer = [0; 32768];
    loop {
        let n = input.read(&mut buffer).map_err(|_| BAD)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or(BAD)?;
        require(total <= limit, BAD)?;
        sum.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
    }
    Ok((total, attachments::hex_digest(sum)))
}
fn walk(root: &Path, dir: &str, list: &mut Members) -> Result<()> {
    let folder = root.join(dir);
    let pin = Pin::new(&folder)?;
    for item in fs::read_dir(&folder)? {
        let entry = item?.path();
        require(present(&entry)?, CHANGED)?;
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
        if entry.is_dir() {
            require(name.len() <= 4096 && leaf(leaf_name), UNSAFE)?;
            walk(root, &name, list)?;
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
        list.observe(root, &name)?;
    }
    pin.verify()
}
fn verify_local_marker(root: &Path) -> Result<()> {
    let marker = root.join("files/.platform/.nosync");
    if present(&marker)? {
        require(read(&marker, 256)? == LOCAL_STORAGE, BAD)?;
    }
    Ok(())
}
pub(super) struct Cut {
    pub path: PathBuf,
    pub g: Generation,
    pub db: [Connection; 4],
    pub members: Members,
    pub writes: u64,
}
impl Cut {
    pub(super) fn capture(inner: &Mutex<Stores>) -> Result<Self> {
        let (path, g, writes) = {
            let stores = inner.lock().unwrap();
            stores.check()?;
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.rotation.writes,
            )
        };
        recovery::layout(&path, &g)?;
        verify_local_marker(&path)?;
        let members = Members::scan(&path)?;
        let mut readers = Vec::with_capacity(ROLES.len());
        for i in 0..ROLES.len() {
            readers.push(database::read_role(&path, &g, i)?);
        }
        let stores = inner.lock().unwrap();
        stores.check()?;
        require(stores.g == g && stores.rotation.writes == writes, CHANGED)?;
        for (i, db) in readers.iter().enumerate() {
            db.execute_batch("BEGIN")?;
            database::verify_generation(db, i, &g)?;
        }
        Ok(Self {
            path,
            g,
            db: readers.try_into().map_err(|_| GROUP)?,
            members,
            writes,
        })
    }
    pub(super) fn archive(&self) -> Archive<'_> {
        Archive {
            path: &self.path,
            g: &self.g,
            db: &self.db,
            members: &self.members,
        }
    }
}
pub(super) struct Archive<'a> {
    pub path: &'a Path,
    pub g: &'a Generation,
    pub db: &'a [Connection; 4],
    pub members: &'a Members,
}
fn archive_peak(files: u64, index: u64, databases: &[u64]) -> Result<u64> {
    let mut database_bytes = 0u64;
    let mut peak = 0;
    for &size in databases {
        database_bytes = database_bytes.checked_add(size).ok_or(SPACE)?;
        peak = peak.max(database_bytes.checked_add(size).ok_or(SPACE)?);
    }
    let sealing = database_bytes
        .checked_add(files)
        .and_then(|n| n.checked_add(index.checked_mul(2)?))
        .ok_or(SPACE)?;
    Ok(peak.max(sealing))
}
impl Archive<'_> {
    pub(super) fn write<T>(
        self,
        output: &Path,
        snapshot: bool,
        release: impl FnOnce(),
        verify: impl FnOnce(&Path, BackupMetadata, String) -> Result<T>,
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
            require(parent == self.path.join(snapshots::SNAPSHOTS), UNSAFE)?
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
        let staged = Pin::new(&stage.path)?;
        let archive = stage.path.join("backup.zip");
        release();
        let mut lengths = [0; ROLES.len()];
        for (db, bytes) in self.db.iter().zip(&mut lengths) {
            *bytes = db.query_row(
                "SELECT page_count*page_size FROM pragma_page_count,pragma_page_size",
                [],
                |r| r.get(0),
            )?;
        }
        check_space(
            parent,
            archive_peak(self.members.bytes, self.members.index_bytes, &lengths)?,
        )?;
        let mut zip = ZipWriter::new(std::io::BufWriter::with_capacity(
            256 << 10,
            File::create_new(&archive)?,
        ));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        zip.start_file(PAYLOAD, options)?;
        let index_path = stage.path.join(INDEX);
        let mut index = std::io::BufWriter::new(File::create_new(&index_path)?);
        let mut content = ring::digest::Context::new(&ring::digest::SHA256);
        let mut add = |name: &str, path: &Path, expected: Option<&str>| -> Result<()> {
            let mut file = open_file(path)?;
            let before = inventory::stamp(&file)?;
            require(expected.is_none_or(|v| v == before), CHANGED)?;
            let length = file.metadata()?.len();
            let (bytes, sha256) = transfer(&mut file, &mut zip, length)?;
            require(
                bytes == length
                    && before == inventory::stamp(&file)?
                    && file_id(path)? == identity(&file)?,
                CHANGED,
            )?;
            let line = encode(&Member {
                path: name.into(),
                bytes,
                sha256,
            })?;
            if expected.is_some() {
                content.update(&line);
            }
            require(line.len() < LINE, BAD)?;
            index.write_all(&line)?;
            index.write_all(b"\n")?;
            Ok(())
        };
        for (i, role) in ROLES.iter().enumerate() {
            let copy = stage.path.join(role);
            self.db[i].backup("main", &copy, None)?;
            if self.db[i].is_readonly("main")? {
                self.db[i].execute_batch("ROLLBACK")?;
            }
            {
                let image = Connection::open_with_flags(
                    &copy,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                        | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
                )?;
                recovery::verify_store(self.path, &image, i, self.g)?;
                if i == 3 {
                    recovery::document_stages(self.path, &image, self.g, true)?;
                }
            }
            add(
                &format!("{GENERATIONS}/{}/{role}.sqlite", self.g.generation),
                &copy,
                None,
            )?;
            fs::remove_file(copy)?;
        }
        self.members.visit(true, |name, _, proof| {
            add(name, &self.path.join(name), Some(proof))
        })?;
        index.flush()?;
        drop(index);
        zip.start_file(INDEX, options)?;
        let (bytes, sha256) = transfer(open_file(&index_path)?, &mut zip, u64::MAX)?;
        let m = BackupMetadata {
            required_features: self.g.required_features.clone(),
            format: "reeflat-backup".into(),
            schema: 2,
            min_app_version: APP_VERSION.into(),
            scope: "workspace-full".into(),
            encryption: "none".into(),
            member_index: Member {
                path: INDEX.into(),
                bytes,
                sha256,
            },
            backup_id: id()?,
            data_space_id: self.g.space_id.clone(),
            created_at: now(),
            files_count: self.members.count.checked_add(ROLES.len()).ok_or(SPACE)?,
            snapshot,
        };
        let mut raw = encode(&m)?;
        raw.push(10);
        limits(m.files_count, raw.len() as u64, bytes)?;
        zip.start_file(META, options)?;
        zip.write_all(&raw)?;
        let mut finished = zip.finish()?;
        finished.flush()?;
        finished.get_ref().sync_all()?;
        drop(finished);
        fs::remove_file(index_path)?;
        let stamp = || -> Result<_> {
            let file = open_file(&archive)?;
            let stat = file.metadata()?;
            Ok((identity(&file)?, stat.len(), stat.modified()?))
        };
        let original = stamp()?;
        let result = verify(&archive, m, attachments::hex_digest(content))?;
        pin.verify()?;
        staged.verify()?;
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
pub(super) fn check_space(parent: &Path, bytes: u64) -> Result<()> {
    let required = bytes.checked_add(64 << 20).ok_or(SPACE)?;
    require(snapshots::available(parent)?.1 >= required, SPACE)
}
fn directory(file: &mut File) -> Result<u64> {
    let length = file.metadata()?.len();
    require(length >= 98, BAD)?;
    file.seek(SeekFrom::End(-98))?;
    let mut tail = [0u8; 98];
    file.read_exact(&mut tail)?;
    file.rewind()?;
    directory_start(&tail, length)
}
fn directory_start(tail: &[u8; 98], length: u64) -> Result<u64> {
    require(length >= 98, BAD)?;
    let end = &tail[76..];
    require(
        end[..12] == *b"PK\x05\x06\0\0\0\0\x03\0\x03\0" && end[20..] == [0, 0],
        BAD,
    )?;
    let size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as u64;
    let offset = u32::from_le_bytes(end[16..20].try_into().unwrap()) as u64;

    let start = if tail[56..60] == *b"PK\x06\x07" {
        let word = |n| u64::from_le_bytes(tail[n..n + 8].try_into().unwrap());
        require(
            tail[..4] == *b"PK\x06\x06"
                && word(4) == 44
                && word(16) == 0
                && word(24) == 3
                && word(32) == 3
                && size == u32::MAX as u64
                && (138..=4096).contains(&word(40))
                && word(64) == length - 98
                && tail[60..64] == [0; 4]
                && tail[72..76] == [1, 0, 0, 0]
                && word(48).checked_add(word(40)) == Some(length - 98)
                && word(48).min(u32::MAX as u64) == offset,
            BAD,
        )?;
        word(48)
    } else {
        require(
            (138..=4096).contains(&size) && offset + size == length - 22,
            BAD,
        )?;
        offset
    };
    Ok(start)
}
fn container(file: File) -> Result<ZipArchive<File>> {
    stream_container(file, [PAYLOAD, INDEX, META])
}
pub(super) fn stream_container(mut file: File, names: [&str; 3]) -> Result<ZipArchive<File>> {
    let start = directory(&mut file)?;
    let mut zip = ZipArchive::new(file)?;
    require(
        zip.len() == 3
            && zip.offset() == 0
            && zip.central_directory_start() == start
            && !zip.has_overlapping_files()?,
        BAD,
    )?;
    let mut offset = 0;
    for (i, name) in names.into_iter().enumerate() {
        let f = zip.by_index(i)?;
        let body = f.data_start().ok_or(BAD)?;
        require(
            f.header_start() == offset
                && body > offset
                && body - offset <= 4096
                && f.name_raw() == name.as_bytes()
                && f.is_file()
                && f.unix_mode()
                    .is_none_or(|v| matches!(v & 0o170000, 0 | 0o100000))
                && f.compression() == CompressionMethod::Stored
                && f.compressed_size() == f.size(),
            BAD,
        )?;
        offset = body.checked_add(f.size()).ok_or(BAD)?;
    }
    require(offset == start, BAD)?;
    Ok(zip)
}
pub(super) fn read_index(input: impl Read, m: &BackupMetadata, parent: &Path) -> Result<Members> {
    use std::io::BufRead;
    let mut members = Members::new(parent)?;
    let mut reader = std::io::BufReader::with_capacity(128 << 10, input);
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let mut line = Vec::new();
    let mut total = 0u64;
    loop {
        line.clear();
        let len = reader
            .by_ref()
            .take(LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| BAD)?;
        if len == 0 {
            break;
        }
        total = total.checked_add(len as u64).ok_or(BAD)?;
        require(
            len <= LINE
                && line.last() == Some(&b'\n')
                && total <= m.member_index.bytes
                && members.count < m.files_count,
            BAD,
        )?;
        sum.update(&line);
        let member: Member = wire::decode(&line).map_err(|_| BAD)?;
        require(valid_digest(&member.sha256), BAD)?;
        members.insert(&member.path, member.bytes, &member.sha256)?;
    }
    require(
        members.count == m.files_count
            && m.member_index.bytes == total
            && m.member_index.sha256 == attachments::hex_digest(sum),
        BAD,
    )?;
    Ok(members)
}
pub(super) fn unpack(
    source: File,
    stage: &Path,
    snapshot: Option<&Snapshot>,
    secrets: &dyn SecretProtector,
) -> Result<BackupMetadata> {
    let original = inventory::stamp(&source)?;
    let mut zip = container(source)?;
    let index = zip.by_index(1)?.size();
    let length = zip.by_index(0)?.size();
    let mut raw = vec![];
    transfer(zip.by_index(2)?, &mut raw, 65536)?;
    let count: usize = serde_json::from_slice::<BackupMetadata>(&raw)?.files_count;
    let m = metadata(&raw, count, index)?;
    require(
        snapshot.is_some() == m.snapshot
            && snapshot
                .is_none_or(|s| s.space_id == m.data_space_id && s.created_at == m.created_at),
        BAD,
    )?;
    check_space(stage, length)?;
    let list = read_index(zip.by_index(1)?, &m, stage)?;
    require(list.bytes == length, BAD)?;
    check_space(stage, length.checked_add(list.database_bytes).ok_or(SPACE)?)?;
    let mut roles = 0;
    let mut contents = std::io::BufReader::with_capacity(256 << 10, zip.by_index(0)?);
    let mut held: Option<(PathBuf, Pin)> = None;
    list.visit(false, |name, bytes, sha256| {
        if name.starts_with("database/generations/") {
            roles += 1;
            require(roles <= ROLES.len(), BAD)?;
        }
        let path = stage.join(name);
        let parent = path.parent().ok_or(BAD)?;
        if !held.as_ref().is_some_and(|(folder, _)| folder == parent) {
            ensure_dir(parent)?;
            held = Some((parent.into(), Pin::new(parent)?));
        }
        let pin = &held.as_ref().ok_or(BAD)?.1;
        pin.verify()?;
        let mut file = File::create_new(&path)?;
        let (size, hash) = transfer(contents.by_ref().take(bytes), &mut file, bytes)?;
        require(hash == sha256 && size == bytes, BAD)?;
        file.sync_all()?;
        require(identity(&file)? == file_id(&path)?, CHANGED)?;
        pin.verify()
    })?;
    require(
        contents.read(&mut [0]).map_err(|_| BAD)? == 0 && roles == ROLES.len(),
        BAD,
    )?;
    verify_local_marker(stage)?;
    drop((held, contents, list));
    require(inventory::stamp(&zip.into_inner())? == original, CHANGED)?;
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
    recovery::document_stages(stage, &database::read_role(stage, &g, 3)?, &g, true)?;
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
        require(
            fs::read_dir(target)?.next().transpose()?.is_none(),
            CONFLICT,
        )?;
        Some(original)
    } else {
        None
    };
    let mut stage = Staging::new(parent)?;
    let staged = Pin::new(&stage.path)?;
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
    staged.sync()?;
    if let Some(original) = original {
        original.verify()?;
        require(
            fs::read_dir(target)?.next().transpose()?.is_none(),
            CONFLICT,
        )?;
        drop(original);
        #[cfg(windows)]
        fs::remove_dir(target)?;
    } else {
        require(!present(target)?, CONFLICT)?
    }
    staged.verify()?;
    drop(staged);
    fs::rename(&stage.path, target)?;
    stage.keep = true;
    pin.sync()?;
    Ok(metadata)
}
impl Root {
    pub fn create_backup(&self, output: &Path) -> Result<BackupMetadata> {
        let _reader = self.snapshot_writer.lock().unwrap();
        let cut = Cut::capture(&self.inner)?;
        cut.archive().write(
            output,
            false,
            || {},
            |_, meta, _| {
                let stores = self.inner.lock().unwrap();
                require(stores.g == cut.g, CHANGED)?;
                stores.check()?;
                Ok(meta)
            },
        )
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
        let secrets = stores.secrets.clone();
        drop(stores);
        restore(source, target, secrets.as_ref(), None, key.as_deref())
    }
}
pub fn restore_backup(
    source: &Path,
    target: &Path,
    secrets: &dyn SecretProtector,
) -> Result<BackupMetadata> {
    restore(source, target, secrets, None, None)
}
