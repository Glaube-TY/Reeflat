use super::*;
use engine::HistoryRecord;
use serde::de::DeserializeOwned;

pub(super) const PARTS_PER_PAGE: usize = 4096;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    space: String,
    epoch: String,
    slot: String,
    pub(super) through: Sequence,
    pub(super) last: Option<Object>,
}

impl Snapshot {
    pub(super) fn digest(&self) -> Result<String> {
        Ok(digest(encode(&("bucket/history/1", self))?))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryPage {
    pub(super) previous: Option<Object>,
    pub(super) records: Vec<HistoryRecord>,
    pub(super) files: Option<Object>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IndexPage {
    pub(super) previous: Option<Object>,
    pub(super) parts: Vec<Object>,
}

#[derive(Default)]
struct Spool {
    head: String,
}

impl Spool {
    fn push(&mut self, stage: &Staging, keys: &Keyring, page: impl Serialize) -> Result<()> {
        let sealed = keys.control(&encode(&(&self.head, page))?)?;
        self.head = digest(sealed.as_bytes());
        fs::write(stage.path.join(&self.head), sealed)?;
        Ok(())
    }

    fn pop<T: DeserializeOwned>(&mut self, stage: &Staging, keys: &Keyring) -> Result<T> {
        require(hash_valid(&self.head), INTEGRITY)?;
        let raw = read(&stage.path.join(&self.head), 2 * OBJECT as u64)?;
        require(digest(&raw) == self.head, INTEGRITY)?;
        let plain = keys.read_control(std::str::from_utf8(&raw).map_err(|_| INTEGRITY)?)?;
        let (next, page) = serde_json::from_slice::<(String, T)>(&plain)?;
        self.head = next;
        Ok(page)
    }
}

pub(super) fn attachments(records: &[HistoryRecord]) -> Result<BTreeMap<&str, &Blob>> {
    let mut files = BTreeMap::new();
    for blob in records.iter().flat_map(HistoryRecord::blobs) {
        require(
            hash_valid(&blob.sha256)
                && blob.bytes.0 >= 0
                && files
                    .insert(blob.sha256.as_str(), blob)
                    .is_none_or(|old| old == blob),
            INTEGRITY,
        )?;
    }
    Ok(files)
}

impl Bucket<'_> {
    fn store_archive_page(&self, page: &impl Serialize) -> Result<Object> {
        let bytes = encode(page)?;
        let object = self.keys.upload(self.endpoint, &bytes, None)?;
        require(
            self.keys.download(self.endpoint, &object, None)? == bytes,
            INTEGRITY,
        )?;
        Ok(object)
    }

    fn store_part_index(&self, page: &IndexPage, batch: Option<&str>) -> Result<Object> {
        match batch {
            Some(owner) => self.keys.upload_as(
                self.endpoint,
                &encode(page)?,
                None,
                collection::part_key(owner)?,
            ),
            None => self.store_archive_page(page),
        }
    }

    pub(super) fn store_parts<'a>(
        &self,
        root: &Root,
        files: impl IntoIterator<Item = &'a Blob>,
        batch: Option<&str>,
    ) -> Result<Option<Object>> {
        let mut index = IndexPage {
            previous: None,
            parts: vec![],
        };
        let mut buffer = Vec::new();
        for blob in files {
            let mut source = root.sync_object(blob)?;
            let total = blob.bytes.0 as u64;
            let mut offset = 0;
            let mut hash = Sha256::new();
            while offset < total {
                let size = (total - offset).min(OBJECT as u64) as usize;
                buffer.resize(size, 0);
                source.read_exact(&mut buffer)?;
                let object = if let Some(owner) = batch {
                    self.keys.upload_as(
                        self.endpoint,
                        &buffer,
                        Some(offset),
                        collection::part_key(owner)?,
                    )?
                } else {
                    let object = self.keys.upload(self.endpoint, &buffer, Some(offset))?;
                    let returned = self.keys.download(self.endpoint, &object, Some(offset))?;
                    require(returned == buffer, INTEGRITY)?;
                    object
                };
                hash.update(&buffer);
                offset += size as u64;
                index.parts.push(object);
                if index.parts.len() == PARTS_PER_PAGE {
                    index.previous = Some(self.store_part_index(&index, batch)?);
                    index.parts.clear();
                }
            }
            require(
                source.read(&mut [0])? == 0 && hex(&hash.finalize()) == blob.sha256,
                INTEGRITY,
            )?;
        }
        if !index.parts.is_empty() {
            index.previous = Some(self.store_part_index(&index, batch)?);
        }
        Ok(index.previous)
    }

    pub(super) fn snapshot(&self, root: &Root, through: i64) -> Result<Snapshot> {
        let origin = root.generation();
        let epoch = self.keys.epoch();
        require(
            self.keys.header.generation == 1
                && self.keys.space() == origin.space_id
                && through >= 0
                && root.watermark(epoch)?.0 == through,
            STALE,
        )?;
        let mut after = 0;
        let mut last = None;
        while after < through {
            let records = root.bucket_history(epoch, after, through)?;
            let files = self.store_parts(root, attachments(&records)?.into_values(), None)?;
            after = records.last().ok_or(MISSING)?.sequence();
            last = Some(self.store_archive_page(&HistoryPage {
                previous: last,
                records,
                files,
            })?);
        }
        require(
            after == through && root.generation() == origin && root.watermark(epoch)?.0 == through,
            CONFLICT,
        )?;
        Ok(Snapshot {
            space: origin.space_id,
            epoch: epoch.into(),
            slot: self.keys.header.slot.clone(),
            through: Sequence(through),
            last,
        })
    }

    pub(super) fn receive_parts<'a>(
        &self,
        root: &Root,
        stage: &Staging,
        files: impl Iterator<Item = &'a Blob> + Clone,
        mut next: Option<Object>,
        batch: Option<&str>,
        download: &mut lan::Download<'_>,
    ) -> Result<()> {
        let mut remaining = files.clone().try_fold(0u64, |count, blob| {
            count
                .checked_add((blob.bytes.0 as u64).div_ceil(OBJECT as u64))
                .ok_or(LIMIT)
        })?;
        let mut index = Spool::default();
        while let Some(object) = next {
            collection::member(&object, batch)?;
            require(remaining != 0, INTEGRITY)?;
            let bytes = self.keys.download(self.endpoint, &object, None)?;
            let group: IndexPage = serde_json::from_slice(&bytes)?;
            let expected = (remaining - 1) % PARTS_PER_PAGE as u64 + 1;
            require(group.parts.len() as u64 == expected, INTEGRITY)?;
            remaining -= expected;
            for part in &group.parts {
                collection::member(part, batch)?;
            }
            index.push(stage, &self.keys, group.parts)?;
            next = group.previous;
        }
        require(remaining == 0, MISSING)?;
        let mut parts = Vec::new().into_iter();
        for blob in files {
            let total = blob.bytes.0 as u64;
            let scope = digest(self.keys.scope("transfer", &blob.sha256, total)?);
            let mut position = root.receive_part(&scope, blob, None)?;
            let mut offset = 0;
            while offset < total {
                if parts.len() == 0 {
                    parts = index.pop::<Vec<Object>>(stage, &self.keys)?.into_iter();
                }
                let object = parts.next().ok_or(MISSING)?;
                let size = (total - offset).min(OBJECT as u64);
                if position < offset + size {
                    let bytes = download.read(&self.keys, self.endpoint, &object, offset, size)?;
                    require(bytes.len() as u64 == size && position >= offset, INTEGRITY)?;
                    for block in bytes[(position - offset) as usize..].chunks(WINDOW_BYTES) {
                        let next = root.receive_part(&scope, blob, Some((position, block)))?;
                        require(next == position + block.len() as u64, INTEGRITY)?;
                        position = next;
                    }
                }
                offset += size;
            }
            require(position == total, INTEGRITY)?;
        }
        require(parts.len() == 0 && index.head.is_empty(), INTEGRITY)
    }

    fn archive_binding(&self, stores: &Stores, expected: &Generation) -> Result<()> {
        stores.check()?;
        let binding = stores.publication_binding()?.ok_or(STALE)?;
        require(
            stores.g == *expected
                && !stores.offline
                && binding["role"] == "bucket"
                && binding["paused"] != true
                && binding["revoked"] != true
                && binding["epoch"] == self.keys.epoch()
                && binding["incarnation"] == self.keys.incarnation()
                && binding["header"]["slot"] == self.keys.header.slot,
            STALE,
        )
    }

    pub(super) fn restore_snapshot(
        &self,
        root: &Root,
        snapshot: &Snapshot,
        permit: &mut authority::Reader<'_>,
        download: &mut lan::Download<'_>,
    ) -> Result<()> {
        let origin = root.generation();
        let epoch = self.keys.epoch();
        let through = snapshot.through.0;
        require(
            self.keys.header.generation == 1
                && self.keys.space() == origin.space_id
                && snapshot.space == origin.space_id
                && snapshot.epoch == epoch
                && snapshot.slot == self.keys.header.slot
                && snapshot.digest()? == self.keys.baseline()
                && through >= 0
                && (through == 0) == snapshot.last.is_none()
                && root.bucket_mark(&self.keys)?.revision == 0
                && root.watermark(epoch)?.0 <= through,
            STALE,
        )?;
        let base = {
            let stores = root.inner.lock().unwrap();
            self.archive_binding(&stores, &origin)?;
            stores.path.clone()
        };
        let stage = Staging::new(&base.join("files/.platform/transfers"))?;
        let mut pages = Spool::default();
        let mut next = snapshot.last.clone();
        let mut before = through;
        while let Some(object) = next {
            collection::member(&object, None)?;
            let bytes = self.keys.download(self.endpoint, &object, None)?;
            let page: HistoryPage = serde_json::from_slice(&bytes)?;
            require((1..=16).contains(&page.records.len()), LIMIT)?;
            for record in page.records.iter().rev() {
                require(before > 0 && record.sequence() == before, INTEGRITY)?;
                before -= 1;
            }
            require(page.previous.is_none() == (before == 0), MISSING)?;
            self.receive_parts(
                root,
                &stage,
                attachments(&page.records)?.values().copied(),
                page.files,
                None,
                download,
            )?;
            pages.push(&stage, &self.keys, page.records)?;
            next = page.previous;
        }
        require(before == 0, MISSING)?;
        while !pages.head.is_empty() {
            let records: Vec<HistoryRecord> = pages.pop(&stage, &self.keys)?;
            for record in &records {
                record.preflight(&base)?;
            }
            let cursor = root.drain_history(epoch)?;
            permit.renew(root)?;
            let mut stores = root.inner.lock().unwrap();
            permit.check(&stores)?;
            self.archive_binding(&stores, &origin)?;
            Root::history_drained(&stores, cursor)?;
            let path = stores.path.clone();
            let tx = stores.db[1].transaction()?;
            let mut events = Vec::new();
            for record in records {
                events.extend(engine::accept_history(
                    &tx,
                    &path,
                    &origin.space_id,
                    epoch,
                    &record,
                )?);
            }
            permit.valid()?;
            tx.commit()?;
            stores.changed();
            drop(stores);
            root.committed(&events);
        }
        require(
            root.generation() == origin && root.watermark(epoch)?.0 == through,
            STALE,
        )
    }
}
