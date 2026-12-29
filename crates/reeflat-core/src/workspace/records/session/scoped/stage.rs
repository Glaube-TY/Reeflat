use super::*;
use crate::workspace::attachments::hex_digest;
use ring::digest::{Context, SHA256};
use std::io::{Seek, SeekFrom};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Transfer {
    pub(super) total: u64,
    pub(super) received: u64,
    pub(super) hash: String,
    pub(super) grant: String,
    object: String,
    folder: String,
    target: Option<String>,
    identity: String,
}

fn parent_key(path: &Path) -> Result<String> {
    #[cfg(windows)]
    return Pin::new(path)?.directory_key();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = path.symlink_metadata()?;
        require(info.is_dir(), UNSAFE)?;
        Ok(format!("{}:{}", info.dev(), info.ino()))
    }
}

fn target_stamp(path: &Path, pin: &Pin) -> Result<Option<String>> {
    if !present(path)? {
        return Ok(None);
    }
    Ok(Some(format!(
        "{}:{}",
        pin.placement_key(path)?,
        open_file(path)?.metadata()?.len()
    )))
}

impl Transfer {
    pub(super) fn decode(raw: &[u8], deleting: bool, phase: &str) -> Result<Self> {
        let saved: Self = serde_json::from_slice(raw).map_err(|_| BAD)?;
        require(
            is_id(&saved.object)
                && (saved.grant.is_empty() || is_id(&saved.grant))
                && valid_digest(&saved.hash)
                && saved.received <= saved.total
                && saved.total <= i64::MAX as u64
                && (!deleting || saved.total == 0)
                && (phase == "uploading" || saved.received == saved.total),
            BAD,
        )?;
        Ok(saved)
    }

    fn path(&self, base: &Path) -> PathBuf {
        base.join("files/.platform/scoped-staging")
            .join(&self.object)
    }

    pub(super) fn begin(base: &Path, path: &Path, grant: String, total: u64) -> Result<Self> {
        let parent = path.parent().ok_or(UNSAFE)?;
        let pin = Pin::new(parent)?;
        let mut state = Self {
            object: id()?,
            grant,
            folder: parent_key(parent)?,
            target: target_stamp(path, &pin)?,
            total,
            received: 0,
            hash: digest([]),
            identity: String::new(),
        };
        let (source, free) = snapshots::available(base)?;
        let (destination, usable) = snapshots::available(parent)?;
        let reserved = if source == destination {
            total.checked_mul(2).ok_or(LIMIT)?
        } else {
            total
        };
        require(
            free.saturating_sub(64 << 20) >= reserved && usable >= total,
            Error("insufficient_storage"),
        )?;
        if total > 0 {
            let stage = state.path(base);
            backup::ensure_dir(stage.parent().ok_or(UNSAFE)?)?;
            write_new(&stage, &[])?;
            state.identity = format!("{:?}", file_id(&stage)?);
        }
        Ok(state)
    }

    fn cache_key(&self) -> String {
        format!("scoped/{}", self.object)
    }

    pub(super) fn discard(&self, root: &Root, base: &Path) -> Result<()> {
        root.file_cache
            .lock()
            .unwrap()
            .forget_upload(&self.cache_key());
        let stage = self.path(base);
        if self.total > 0 && present(&stage)? {
            require(format!("{:?}", file_id(&stage)?) == self.identity, EXTERNAL)?;
            fs::remove_file(stage)?;
        }
        Ok(())
    }
}

impl Scoped {
    pub(super) fn target(&self, session: &Session<'_>, stores: &Stores) -> Result<(PathBuf, Pin)> {
        let (path, grant) = session
            .scoped_path(stores, &self.scope, &self.path, true)?
            .ok_or(DENY)?;
        require(grant == self.transfer.grant, DENY)?;
        let folder = path.parent().ok_or(UNSAFE)?;
        let pin = Pin::new(folder)?;
        require(parent_key(folder)? == self.transfer.folder, EXTERNAL)?;
        if self.phase == "uploading" {
            require(target_stamp(&path, &pin)? == self.transfer.target, EXTERNAL)?;
        }
        Ok((path, pin))
    }

    pub(super) fn append(
        &mut self,
        session: &Session<'_>,
        stores: &Stores,
        bytes: &[u8],
    ) -> Result<()> {
        self.target(session, stores)?;
        let part = &mut self.transfer;
        let stage = part.path(&stores.path);
        let input = open_file(&stage)?;
        let mut file = File::options().read(true).write(true).open(&stage)?;
        require(
            identity(&input)? == identity(&file)?
                && format!("{:?}", identity(&file)?) == part.identity
                && file.metadata()?.len() >= part.received,
            EXTERNAL,
        )?;
        let cached = session
            .root
            .file_cache
            .lock()
            .unwrap()
            .prefixes
            .remove(&part.cache_key());
        let mut hash = if let Some((owner, ctx)) = cached
            && owner == session.installation
            && hex_digest(ctx.clone()) == part.hash
        {
            ctx
        } else {
            let mut ctx = Context::new(&SHA256);
            let mut left = part.received;
            let mut buffer = vec![0; left.min(65536) as usize];
            while left > 0 {
                session.check(true)?;
                let count = left.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..count])?;
                ctx.update(&buffer[..count]);
                left -= count as u64;
            }
            require(hex_digest(ctx.clone()) == part.hash, EXTERNAL)?;
            ctx
        };
        file.seek(SeekFrom::Start(part.received))?;
        file.write_all(bytes)?;
        hash.update(bytes);
        part.received += bytes.len() as u64;
        if file.metadata()?.len() != part.received {
            file.set_len(part.received)?;
        }
        if part.received == part.total {
            file.sync_data()?;
        }
        require(identity(&file)? == file_id(&stage)?, EXTERNAL)?;
        part.hash = hex_digest(hash.clone());
        self.revision += 1;
        session.check(true)?;
        let raw = serde_json::to_vec(&part)?;
        require(stores.db[3].execute(
            "UPDATE plugin_scoped_file_requests SET body=?1,total_bytes=length(?1),revision=?2 WHERE request_id=?3 AND phase='uploading' AND revision=?2-1",
            params![raw,self.revision,self.request])?==1,CONFLICT)?;
        session
            .root
            .file_cache
            .lock()
            .unwrap()
            .prefixes
            .insert(part.cache_key(), (session.installation.clone(), hash));
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        session: &Session<'_>,
        stores: &Stores,
        pin: &Pin,
        stage: &Path,
    ) -> Result<()> {
        pin.verify()?;
        let part = &self.transfer;
        if present(stage)? {
            return require(
                recovery::hash_file(stage)? == (part.total, part.hash.clone()),
                EXTERNAL,
            );
        }
        let mut output = File::create_new(stage)?;
        let created = identity(&output)?;
        let mut copy = || -> Result<()> {
            let mut hash = Context::new(&SHA256);
            if part.total > 0 {
                let source = part.path(&stores.path);
                let mut reader = open_file(&source)?;
                require(
                    format!("{:?}", identity(&reader)?) == part.identity
                        && reader.metadata()?.len() == part.total,
                    EXTERNAL,
                )?;
                let mut buffer = vec![0; 256 << 10];
                let mut remaining = part.total;
                while remaining > 0 {
                    session.check(true)?;
                    let count = remaining.min(buffer.len() as u64) as usize;
                    reader.read_exact(&mut buffer[..count])?;
                    hash.update(&buffer[..count]);
                    output.write_all(&buffer[..count])?;
                    remaining -= count as u64;
                }
                require(identity(&reader)? == file_id(&source)?, EXTERNAL)?;
            }
            require(hex_digest(hash) == part.hash, EXTERNAL)?;
            output.sync_all()?;
            pin.sync()?;
            require(created == file_id(stage)?, EXTERNAL)
        };
        let result = copy();
        drop(output);
        if result.is_err() && pin.verify().is_ok() && file_id(stage).ok() == Some(created) {
            let _ = fs::remove_file(stage);
        }
        result
    }
}
