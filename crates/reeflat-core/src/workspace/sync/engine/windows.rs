use super::*;
use std::io::{Seek, SeekFrom};
use std::time::SystemTime;

const RESERVE: u64 = 64 << 20;

#[derive(PartialEq)]
pub(in crate::workspace) struct FileProof {
    identity: Identity,
    size: u64,
    modified: SystemTime,
}
pub(in crate::workspace) fn proof(source: &File) -> Result<FileProof> {
    let metadata = source.metadata()?;
    Ok(FileProof {
        identity: identity(source)?,
        size: metadata.len(),
        modified: metadata.modified()?,
    })
}

static VERIFIED: std::sync::Mutex<BTreeMap<String, FileProof>> =
    std::sync::Mutex::new(BTreeMap::new());
type Prefixes = BTreeMap<String, (FileProof, ring::digest::Context)>;
static PREFIXES: std::sync::Mutex<Prefixes> = std::sync::Mutex::new(BTreeMap::new());
fn remember(blob: &Blob, observed: FileProof) {
    let mut verified = VERIFIED.lock().unwrap();
    if verified.len() >= 1024 {
        verified.pop_first();
    }
    verified.insert(blob.sha256.clone(), observed);
}
pub(super) fn authenticate(path: &Path, blob: &Blob) -> Result<File> {
    let mut source = open_file(path).map_err(|_| MISSING)?;
    let observed = proof(&source)?;
    require(
        blob.bytes.0 >= 0 && observed.size == blob.bytes.0 as u64,
        INTEGRITY,
    )?;
    if VERIFIED.lock().unwrap().get(&blob.sha256) != Some(&observed) {
        let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; observed.size.clamp(1, BLOCK_BYTES as u64) as usize];
        loop {
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            sha.update(&buffer[..n]);
        }
        require(
            hex(sha.finish().as_ref()) == blob.sha256 && proof(&source)? == observed,
            INTEGRITY,
        )?;
        source.rewind()?;
        remember(blob, observed);
    }
    Ok(source)
}

pub(in crate::workspace) fn referenced(base: &Path, hash: &str, relative: &str) -> Result<PathBuf> {
    let parts = relative.split('/').collect::<Vec<_>>();
    require(
        match parts.as_slice() {
            [".platform", "attachments", name] => *name == hash,
            [owner, ".reeflat", "versions", object] => {
                plugin_key(owner) && leaf(owner) && is_id(object)
            }
            _ => false,
        },
        UNSAFE,
    )?;
    Ok(base.join("files").join(relative))
}

pub(super) fn resolve(base: &Path, dest: PathBuf, hash: &str) -> Result<PathBuf> {
    let reference = dest.with_extension("ref");
    if !present(&dest)? && present(&reference)? {
        let relative = String::from_utf8(read(&reference, 512)?).map_err(|_| UNSAFE)?;
        let path = referenced(base, hash, &relative)?;
        if present(&path)? {
            return Ok(path);
        }
    }
    Ok(dest)
}

pub(super) fn register(base: &Path, blob: &Blob, relative: &str) -> Result<()> {
    let source = referenced(base, &blob.sha256, relative)?;
    let file = open_file(&source)?;
    require(
        blob.bytes.0 >= 0 && proof(&file)?.size == blob.bytes.0 as u64,
        INTEGRITY,
    )?;
    let dest = transfer_path(base, &blob.sha256)?;
    if !present(&dest)? {
        replace(&dest.with_extension("ref"), relative.as_bytes())?;
    }
    Ok(())
}

pub(super) fn project(base: &Path, blob: &Blob, relative: &str) -> Result<()> {
    let dest = referenced(base, &blob.sha256, relative)?;
    let folder = dest.parent().ok_or(UNSAFE)?;
    backup::ensure_dir(folder)?;
    if !present(&dest)? {
        let pin = Pin::new(folder)?;
        let raw = transfer_path(base, &blob.sha256)?;
        let mut source = verified_object(base, blob)?;
        if present(&raw)? {
            replace(&raw.with_extension("ref"), relative.as_bytes())?;
            require(identity(&source)? == file_id(&raw)?, CHANGED)?;
            drop(source);
            pin.verify()?;
            move_private(&raw, &dest)?;
        } else {
            let stage = Staging::new(folder)?;
            let path = stage.path.join(&blob.sha256);
            let mut output = File::create_new(&path)?;
            std::io::copy(&mut source, &mut output)?;
            output.sync_all()?;
            drop(output);
            authenticate(&path, blob)?;
            pin.verify()?;
            move_private(&path, &dest)?;
        }
        pin.sync()?;
    }
    authenticate(&dest, blob).map(drop)
}

pub(crate) fn relocate_object(from: &Path, to: &Path, blob: &Blob) -> Result<()> {
    if present(&object(to, &blob.sha256)?)? {
        return verify_object(to, blob);
    }
    let source = object(from, &blob.sha256)?;
    let target = transfer_path(to, &blob.sha256)?;
    let before = Pin::new(source.parent().ok_or(UNSAFE)?)?;
    let after = Pin::new(target.parent().ok_or(UNSAFE)?)?;
    let file = authenticate(&source, blob)?;
    require(identity(&file)? == file_id(&source)?, CHANGED)?;
    drop(file);
    move_private(&source, &target)?;
    after.sync()?;
    before.sync()?;
    verify_object(to, blob)
}

pub(in crate::workspace) fn move_private(source: &Path, target: &Path) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    rename_noreplace(source, target)?;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        require(!present(target)?, CONFLICT)?;
        fs::rename(source, target)?;
    }
    Ok(())
}

pub(crate) fn part_size(total: u64, position: u64) -> Result<usize> {
    require(
        total <= i64::MAX as u64
            && position <= total
            && (position == total || position.is_multiple_of(WINDOW_BYTES as u64)),
        INVALID,
    )?;
    Ok((total - position).min(WINDOW_BYTES as u64) as usize)
}

pub(crate) fn read_part(source: &mut File, total: u64, position: u64) -> Result<Vec<u8>> {
    let count = part_size(total, position)?;
    require(source.metadata()?.len() == total, CHANGED)?;
    source.seek(SeekFrom::Start(position))?;
    let mut bytes = vec![0; count];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl Root {
    pub(crate) fn receive_part(
        &self,
        scope: &str,
        blob: &Blob,
        part: Option<(u64, &[u8])>,
    ) -> Result<u64> {
        self.receive_scoped_part(scope, blob, part, None)
    }
    pub(crate) fn receive_scoped_part(
        &self,
        scope: &str,
        blob: &Blob,
        part: Option<(u64, &[u8])>,
        staging: Option<&Path>,
    ) -> Result<u64> {
        let (mut base, g, protector) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(!stores.offline, DENY)?;
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.secrets.clone(),
            )
        };
        if let Some(path) = staging {
            require(
                path.starts_with(base.join("files/.platform/transfers")),
                UNSAFE,
            )?;
            base = path.to_owned();
            backup::ensure_dir(&base.join("files/.platform/transfers"))?;
        }
        let total = u64::try_from(blob.bytes.0).map_err(|_| LIMIT)?;
        let dest = transfer_path(&base, &blob.sha256)?;
        if present(&object(&base, &blob.sha256)?)? {
            let mut source = verified_object(&base, blob)?;
            if let Some((offset, bytes)) = part {
                require(
                    !bytes.is_empty() && read_part(&mut source, total, offset)? == bytes,
                    CONFLICT,
                )?;
            }
            return Ok(total);
        }
        let folder = dest.parent().ok_or(UNSAFE)?;
        let pin = Pin::new(folder)?;
        let binding = digest(encode(&(
            STREAM_FORMAT,
            g.space_id.as_str(),
            g.generation.as_str(),
            scope,
            blob,
        ))?);
        let path = folder.join(format!("{binding}.incoming"));
        let checkpoint = path.with_extension("verified");
        let current = || {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(!stores.offline && stores.g == g, CONFLICT)
        };
        let available = snapshots::available(folder)?.1.saturating_sub(RESERVE);
        if !present(&path)? && total > available {
            return Err(Error("insufficient_space"));
        }
        if !present(&path)? && part.is_none() && total > 0 {
            return Ok(0);
        }
        let mut file = lock(&path, false)?;
        let (mut position, last): (u64, String) = if present(&checkpoint)? {
            let sealed = read(&checkpoint, 16384)?;
            serde_json::from_slice(&protector.unprotect(&binding, &sealed)?)?
        } else {
            (0, String::new())
        };
        part_size(total, position)?;
        let invalidate = |file: &mut File| -> Result<u64> {
            pin.verify()?;
            if present(&checkpoint)? {
                fs::remove_file(&checkpoint)?;
            }
            file.set_len(0)?;
            file.sync_all()?;
            pin.sync()?;
            Err(INTEGRITY)
        };
        if file.metadata()?.len() < position {
            return invalidate(&mut file);
        }
        if position > 0 && (part.is_none() || position == total) {
            let offset = ((position - 1) / WINDOW_BYTES as u64)
                .checked_mul(WINDOW_BYTES as u64)
                .ok_or(LIMIT)?;
            file.seek(SeekFrom::Start(offset))?;
            let mut window = vec![0; (position - offset) as usize];
            file.read_exact(&mut window)?;
            if digest(window) != last {
                return invalidate(&mut file);
            }
        }
        if file.metadata()?.len() != position {
            file.set_len(position)?;
        }
        if let Some((offset, bytes)) = part {
            let length = part_size(total, offset)?;
            require(
                length == bytes.len() && length > 0 && offset <= position,
                INVALID,
            )?;
            if offset < position {
                file.seek(SeekFrom::Start(offset))?;
                let mut committed = vec![0; length];
                file.read_exact(&mut committed)?;
                require(committed == bytes, CONFLICT)?;
            } else {
                require(total - position <= available, Error("insufficient_space"))?;
                let previous = PREFIXES.lock().unwrap().remove(&binding);
                let digesting = if position == 0 {
                    Some(ring::digest::Context::new(&ring::digest::SHA256))
                } else if let Some((prefix, state)) = previous
                    && prefix == proof(&file)?
                {
                    Some(state)
                } else {
                    None
                };
                file.seek(SeekFrom::Start(position))?;
                file.write_all(bytes)?;
                file.sync_data()?;
                position = position.checked_add(length as u64).ok_or(LIMIT)?;
                let sealed = protector.protect(&binding, &encode(&(position, digest(bytes)))?)?;
                current()?;
                replace(&checkpoint, &sealed)?;
                if let Some(mut state) = digesting {
                    state.update(bytes);
                    let observed = proof(&file)?;
                    require(observed.size == position, CHANGED)?;
                    if position == total {
                        if hex(state.finish().as_ref()) != blob.sha256 {
                            return invalidate(&mut file);
                        }
                        remember(blob, observed);
                    } else {
                        let mut prefixes = PREFIXES.lock().unwrap();
                        if prefixes.len() >= 32 {
                            prefixes.pop_first();
                        }
                        prefixes.insert(binding, (observed, state));
                    }
                }
            }
        }
        if position == total {
            file.sync_all()?;
            drop(file);
            match authenticate(&path, blob) {
                Err(INTEGRITY) => {
                    let mut staged = lock(&path, false)?;
                    return invalidate(&mut staged);
                }
                result => drop(result?),
            }
            pin.verify()?;
            current()?;
            move_private(&path, &dest)?;
            pin.sync()?;
            if present(&checkpoint)? {
                fs::remove_file(checkpoint)?;
            }
        }
        Ok(position)
    }
}

#[test]
fn checked_offsets_are_canonical() -> Result<()> {
    for edge in [1u64 << 31, 1 << 32, 8 << 30, 1 << 53, i64::MAX as u64] {
        for total in [edge - 1, edge, edge + 1] {
            if total > i64::MAX as u64 {
                assert!(part_size(total, 0).is_err());
                assert!(serde_json::from_value::<Sequence>(json!(total.to_string())).is_err());
                continue;
            }
            let offset = (total - 1) / WINDOW_BYTES as u64 * WINDOW_BYTES as u64;
            assert_eq!(offset + part_size(total, offset)? as u64, total);
            assert_eq!(part_size(total, total)?, 0);
            assert!(part_size(total, total + 1).is_err());
            let sequence = Sequence(total as i64);
            assert_eq!(
                serde_json::from_value::<Sequence>(json!(sequence))?,
                sequence
            );
        }
    }
    Ok(())
}

#[test]
fn interrupted_window_does_not_trust_file_length() -> Result<()> {
    let (_dir, _proof, root) = crate::workspace::tests::create()?;
    let bytes = vec![42; WINDOW_BYTES + 17];
    let blob = Blob {
        sha256: digest(&bytes),
        bytes: Sequence(bytes.len() as i64),
    };
    let put = |offset, part| root.receive_part("session", &blob, Some((offset, part)));
    assert!(put(WINDOW_BYTES as u64, &bytes[WINDOW_BYTES..]).is_err());
    assert!(put(0, &bytes[..10]).is_err());
    assert_eq!(put(0, &bytes[..WINDOW_BYTES])?, WINDOW_BYTES as u64);
    let changed = vec![43; WINDOW_BYTES];
    assert!(put(0, &changed).is_err());
    assert_eq!(root.receive_part("retired", &blob, None)?, 0);
    let folder = root
        .inner
        .lock()
        .unwrap()
        .path
        .join("files/.platform/transfers");
    let path = entries(&folder)?
        .into_iter()
        .find(|p| p.extension().is_some_and(|s| s == "incoming"))
        .ok_or(MISSING)?;
    File::options()
        .append(true)
        .open(&path)?
        .write_all(b"unconfirmed")?;
    assert_eq!(
        root.receive_part("session", &blob, None)?,
        WINDOW_BYTES as u64
    );
    assert_eq!(path.metadata()?.len(), WINDOW_BYTES as u64);
    assert_eq!(
        put(WINDOW_BYTES as u64, &bytes[WINDOW_BYTES..])?,
        bytes.len() as u64
    );
    assert_eq!(
        root.receive_part("session", &blob, None)?,
        bytes.len() as u64
    );
    assert!(!present(&path)?);
    assert!(put(0, &changed).is_err());
    assert_eq!(put(0, &bytes[..WINDOW_BYTES])?, bytes.len() as u64);
    Ok(())
}
