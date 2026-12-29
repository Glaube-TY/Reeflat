use super::*;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    format: u8,
    kdf: u8,
    pub(super) slot: String,
    directory: String,
    pub(super) generation: u64,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Directory {
    account: String,
    space: String,
    epoch: String,
    anchor: String,
    incarnation: String,
    generation: u64,
    current: String,
    previous: Option<Object>,
    notice: String,
}
impl Drop for Directory {
    fn drop(&mut self) {
        self.current.zeroize();
        self.notice.zeroize();
    }
}
pub(super) struct Keyring {
    pub header: Header,
    dir: Directory,
    pub(super) key: SyncKey,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Object {
    pub(super) key: String,
    pub(super) hash: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileMap {
    blob: Blob,
    pub(super) parts: Vec<Object>,
}
impl Header {
    pub(super) fn scope(&self) -> Result<Vec<u8>> {
        require(
            self.format == 2
                && self.generation > 0
                && self.kdf == 1
                && self.slot.len() == 48
                && self.slot.bytes().all(|v| v.is_ascii_hexdigit()),
            OLD,
        )?;
        encode(&("bucket/wrap", self.format, self.kdf, &self.slot))
    }
    pub(super) fn open(&self, password: &str) -> Result<Keyring> {
        let scope = self.scope()?;
        let packet = B64.decode(&self.directory).map_err(|_| OLD)?;
        let wrap = SyncKey::derive(password, Some(SyncKey::salt(&packet)?))?;
        let raw = Zeroizing::new(wrap.open(&scope, &packet)?);
        Keyring::restore(self.clone(), &raw)
    }
}
impl Keyring {
    pub(super) fn create(
        password: &str,
        account: &str,
        space: &str,
        mode: &Barrier,
    ) -> Result<Self> {
        let mut header = Header {
            generation: 1,
            format: 2,
            kdf: 1,
            slot: opaque()?,
            directory: String::new(),
        };
        let seed = Zeroizing::new(random::<48>()?);
        let dir = Directory {
            account: account.into(),
            space: space.into(),
            epoch: mode.generation.clone(),
            anchor: mode.baseline.clone(),
            incarnation: mode.generation.clone(),
            generation: 1,
            current: B64.encode(&seed[..]),
            previous: None,
            notice: B64.encode(&Zeroizing::new(random::<48>()?)[..]),
        };
        let key = SyncKey::import(&dir.current)?;
        let clear = Zeroizing::new(encode(&dir)?);
        header.directory =
            B64.encode(SyncKey::derive(password, None)?.seal(&header.scope()?, &clear)?);
        Ok(Self { header, dir, key })
    }
    pub(super) fn incarnation(&self) -> &str {
        &self.dir.incarnation
    }
    pub(super) fn wrap_with(&mut self, wrapping: &SyncKey) -> Result<()> {
        self.header.generation = self.dir.generation;
        self.header.directory =
            B64.encode(wrapping.seal(&self.header.scope()?, &self.unlock_material()?)?);
        Ok(())
    }
    pub(super) fn wrap(&mut self, password: &str) -> Result<()> {
        self.wrap_with(&SyncKey::derive(password, None)?)?;
        let check = self.header.open(password)?;
        require(check.dir == self.dir, INTEGRITY)
    }
    pub(super) fn bind_cut(&mut self, password: &str, epoch: &str, mode: &Barrier) -> Result<()> {
        self.dir.epoch = epoch.to_owned();
        self.dir.anchor = mode.baseline.clone();
        self.dir.incarnation = mode.generation.clone();
        self.wrap(password)
    }
    pub(super) fn rotate(&self, endpoint: &Endpoint, password: &str, next: &str) -> Result<Self> {
        require(password != next, INVALID)?;
        let mut unlocked = self.header.open(password).map_err(|error| match error {
            Error("sync_password_mismatch" | "invalid_sync_password") => {
                Error("sync_old_password_mismatch")
            }
            other => other,
        })?;
        require(unlocked.dir == self.dir, DENY)?;
        unlocked.advance(endpoint)?;
        unlocked.wrap(next)?;
        Ok(unlocked)
    }
    pub(super) fn advance(&mut self, endpoint: &Endpoint) -> Result<()> {
        let prior = Zeroizing::new(encode(&(&self.header, &self.dir))?);
        self.dir.generation = self.dir.generation.checked_add(1).ok_or(LIMIT)?;
        self.header.generation = self.dir.generation;
        self.dir.current.zeroize();
        self.dir.current = B64.encode(&Zeroizing::new(random::<48>()?)[..]);
        self.key = SyncKey::import(&self.dir.current)?;
        self.dir.previous = Some(self.upload(endpoint, &prior, None)?);
        Ok(())
    }
    pub(super) fn history_page(&self) -> Option<&Object> {
        self.dir.previous.as_ref()
    }
    pub(super) fn duplicate(&self) -> Result<Self> {
        Ok(Self {
            header: self.header.clone(),
            dir: self.dir.clone(),
            key: SyncKey::import(&self.dir.current)?,
        })
    }
    pub(super) fn rewind(&mut self, endpoint: &Endpoint, header: &Header) -> Result<()> {
        header.scope()?;
        require(header.slot == self.header.slot, STALE)?;
        while header.generation < self.header.generation {
            let bytes =
                Zeroizing::new(self.download(endpoint, self.history_page().ok_or(STALE)?, None)?);
            let (prior, dir): (Header, Directory) = serde_json::from_slice(&bytes)?;
            require(
                prior.slot == self.header.slot
                    && prior.generation == self.header.generation - 1
                    && dir.account == self.dir.account
                    && dir.epoch == self.dir.epoch
                    && dir.space == self.dir.space
                    && dir.anchor == self.dir.anchor
                    && dir.incarnation == self.dir.incarnation
                    && dir.notice == self.dir.notice
                    && dir.current != self.dir.current,
                INTEGRITY,
            )?;
            *self = Self::validated(prior, dir)?;
        }
        require(self.header == *header, STALE)
    }
    pub(super) fn notice_key(&self) -> Result<SyncKey> {
        SyncKey::import(&self.dir.notice)
    }
    pub(super) fn space(&self) -> &str {
        &self.dir.space
    }
    pub(super) fn epoch(&self) -> &str {
        &self.dir.epoch
    }
    pub(super) fn baseline(&self) -> &str {
        &self.dir.anchor
    }
    pub(super) fn matches(&self, account: &str, mode: &Barrier) -> Result<()> {
        require(
            self.dir.account == account
                && self.incarnation() == mode.generation
                && self.dir.anchor == mode.baseline,
            STALE,
        )
    }
    pub(super) fn restore(header: Header, material: &[u8]) -> Result<Self> {
        Self::validated(header, serde_json::from_slice(material)?)
    }
    fn validated(header: Header, dir: Directory) -> Result<Self> {
        header.scope()?;
        require(
            dir.generation == header.generation
                && dir.previous.is_some() == (dir.generation > 1)
                && dir
                    .previous
                    .as_ref()
                    .is_none_or(|page| collection::valid_key(&page.key) && hash_valid(&page.hash))
                && SyncKey::import(&dir.notice).is_ok()
                && is_id(&dir.epoch)
                && is_id(&dir.incarnation)
                && is_id(&dir.space)
                && hash_valid(&dir.anchor),
            OLD,
        )?;
        let key = SyncKey::import(&dir.current)?;
        Ok(Self { header, dir, key })
    }
    pub(super) fn scope(&self, purpose: &str, key: &str, offset: u64) -> Result<Vec<u8>> {
        encode(&(
            "bucket",
            purpose,
            &self.header.slot,
            self.epoch(),
            self.space(),
            self.dir.generation,
            key,
            offset,
        ))
    }
    pub(super) fn control(&self, plain: &[u8]) -> Result<String> {
        Ok(B64.encode(
            self.key
                .seal_frames(10, &self.scope("control", "", 0)?, plain)?,
        ))
    }
    pub(super) fn read_control(&self, cipher: &str) -> Result<Vec<u8>> {
        self.key.open_frames(
            10,
            &self.scope("control", "", 0)?,
            &B64.decode(cipher).map_err(|_| INTEGRITY)?,
        )
    }
    pub(super) fn upload(
        &self,
        endpoint: &Endpoint,
        plain: &[u8],
        offset: Option<u64>,
    ) -> Result<Object> {
        self.upload_as(endpoint, plain, offset, opaque()?)
    }
    pub(super) fn upload_as(
        &self,
        endpoint: &Endpoint,
        plain: &[u8],
        offset: Option<u64>,
        key: String,
    ) -> Result<Object> {
        self.upload_packet(endpoint, plain, offset, key)
            .map(|p| p.0)
    }
    fn upload_packet(
        &self,
        endpoint: &Endpoint,
        plain: &[u8],
        offset: Option<u64>,
        key: String,
    ) -> Result<(Object, Vec<u8>)> {
        require(plain.len() <= OBJECT, LIMIT)?;
        let scope = self.scope(
            if offset.is_some() {
                "object"
            } else {
                "manifest"
            },
            &key,
            offset.unwrap_or(0),
        )?;
        let packet = self.key.seal_frames(11, &scope, plain)?;
        let hash = digest(&packet);
        match endpoint.put(&key, "*", &packet) {
            Ok(()) => (),
            Err(DOWN) => {
                let stored = endpoint.get(&key, MAX_PACKET)?.ok_or(DOWN)?;
                require(digest(stored.body) == hash, INTEGRITY)?;
            }
            Err(e) => return Err(e),
        }
        if offset.is_none() {
            let stale = format!("\"{}\"", opaque()?);
            for condition in ["*", stale.as_str()] {
                match endpoint.put(&key, condition, &packet) {
                    Err(PRECONDITION) => (),
                    Ok(()) => return Err(WEAK),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok((Object { key, hash }, packet))
    }
    pub(super) fn download(
        &self,
        endpoint: &Endpoint,
        object: &Object,
        offset: Option<u64>,
    ) -> Result<Vec<u8>> {
        require(
            collection::valid_key(&object.key) && hash_valid(&object.hash),
            INTEGRITY,
        )?;
        let response = endpoint.get(&object.key, MAX_PACKET)?.ok_or(MISSING)?;
        self.open_object(object, &response.body, offset)
    }
    pub(super) fn open_object(
        &self,
        object: &Object,
        packet: &[u8],
        offset: Option<u64>,
    ) -> Result<Vec<u8>> {
        require(digest(packet) == object.hash, INTEGRITY)?;
        let scope = self.scope(
            if offset.is_some() {
                "object"
            } else {
                "manifest"
            },
            &object.key,
            offset.unwrap_or(0),
        )?;
        self.key.open_frames(11, &scope, packet)
    }
    pub(super) fn upload_file(
        &self,
        endpoint: &Endpoint,
        blob: &Blob,
        mut input: impl Read,
        batch: &str,
        mut staged: Option<&mut lan::Packets>,
    ) -> Result<FileMap> {
        let mut parts = vec![];
        let mut offset = 0u64;
        let total = u64::try_from(blob.bytes.0).map_err(|_| INVALID)?;
        let mut buf = vec![0; OBJECT];
        let mut hash = Sha256::new();
        while offset < total {
            let size = (total - offset).min(OBJECT as u64) as usize;
            input.read_exact(&mut buf[..size])?;
            hash.update(&buf[..size]);
            let (object, packet) = self.upload_packet(
                endpoint,
                &buf[..size],
                Some(offset),
                collection::part_key(batch)?,
            )?;
            if let Some(pool) = staged.as_deref_mut() {
                pool.stage(&object, offset, size, packet);
            }
            parts.push(object);
            offset += size as u64;
        }
        require(
            input.read(&mut [0])? == 0 && hex(&hash.finalize()) == blob.sha256,
            INTEGRITY,
        )?;
        Ok(FileMap {
            blob: blob.clone(),
            parts,
        })
    }
    pub(super) fn receive(
        &self,
        endpoint: &Endpoint,
        map: &FileMap,
        root: &Root,
        download: &mut lan::Download<'_>,
    ) -> Result<()> {
        let total = u64::try_from(map.blob.bytes.0).map_err(|_| INTEGRITY)?;
        require(
            map.parts.len() as u64 == total.div_ceil(OBJECT as u64),
            INTEGRITY,
        )?;
        let scope = digest(self.scope("transfer", &map.blob.sha256, total)?);
        let mut position = root.receive_part(&scope, &map.blob, None)?;
        for (i, object) in map.parts.iter().enumerate() {
            let offset = i as u64 * OBJECT as u64;
            if position >= offset + OBJECT as u64 || position == total {
                continue;
            }
            let bytes = download.read(
                self,
                endpoint,
                object,
                offset,
                (total - offset).min(OBJECT as u64),
            )?;
            require(
                bytes.len() as u64 == (total - offset).min(OBJECT as u64),
                INTEGRITY,
            )?;
            for block in bytes[(position - offset) as usize..].chunks(WINDOW_BYTES) {
                let next = root.receive_part(&scope, &map.blob, Some((position, block)))?;
                require(next == position + block.len() as u64, INTEGRITY)?;
                position = next;
            }
        }
        require(position == total, INTEGRITY)
    }
    pub(super) fn unlock_material(&self) -> Result<Zeroizing<Vec<u8>>> {
        Ok(Zeroizing::new(encode(&self.dir)?))
    }
}
impl FileMap {
    pub(super) fn blob(&self) -> &Blob {
        &self.blob
    }
}
