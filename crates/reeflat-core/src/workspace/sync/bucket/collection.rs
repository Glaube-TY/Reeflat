use super::*;
use transfer::{HistoryPage, IndexPage, PARTS_PER_PAGE};

const BATCH_LEN: usize = 65;
const PART_LEN: usize = BATCH_LEN + 48;
const INDEX_BYTES: usize = PART_LEN + 128;
const EXCESS: Error = Error("bucket_page_too_large");

pub(super) fn batch_key(revision: u64) -> Result<String> {
    Ok(format!("b{revision:016x}{}", opaque()?))
}

pub(super) fn part_key(owner: &str) -> Result<String> {
    require(batch_revision(owner).is_some(), INVALID)?;
    Ok(format!("{owner}{}", opaque()?))
}

fn legacy(key: &str) -> bool {
    key.len() == 48 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn batch_revision(key: &str) -> Option<u64> {
    if key.len() != BATCH_LEN
        || !key.starts_with('b')
        || !key.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    u64::from_str_radix(&key[1..17], 16)
        .ok()
        .filter(|revision| *revision != 0)
}

pub(super) fn valid_key(key: &str) -> bool {
    legacy(key)
        || batch_revision(key).is_some()
        || key.len() == PART_LEN
            && key.starts_with('b')
            && key.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn member(object: &Object, owner: Option<&str>) -> Result<()> {
    let valid = match owner {
        Some(batch) => object.key.strip_prefix(batch).is_some_and(legacy),
        None => legacy(&object.key),
    };
    require(valid && hash_valid(&object.hash), INTEGRITY)
}

impl Front {
    pub(super) fn validate_format(&self) -> Result<()> {
        let valid = match (self.recycle_generation, self.list_format.as_deref()) {
            (None, None) => legacy(&self.page.key),
            (Some(generation), Some(LIST_FORMAT)) => {
                generation == self.revision && batch_revision(&self.page.key) == Some(generation)
            }
            _ => false,
        };
        require(valid, OLD)
    }
}

impl Page {
    pub(super) fn pending(previous: Head, packets: &[Vec<u8>]) -> Result<Self> {
        let mut page = Self {
            previous: Some(previous),
            snapshot: None,
            handover: None,
            batches: vec![],
            files: vec![],
            index: None,
        };
        let mut budget = OBJECT
            .checked_sub(encode(&page)?.len() + INDEX_BYTES)
            .ok_or(EXCESS)?;
        for packet in packets.iter().take(16) {
            let batch = serde_json::from_slice::<Batch>(packet)?;
            let size = encode(&batch)?.len() + usize::from(!page.batches.is_empty());
            if size > budget {
                require(!page.batches.is_empty(), EXCESS)?;
                break;
            }
            budget -= size;
            page.batches.push(batch);
        }
        Ok(page)
    }

    pub(super) fn needs_index(&self, files: &BTreeMap<String, Blob>) -> Result<bool> {
        let mut budget = OBJECT.checked_sub(encode(self)?.len()).ok_or(EXCESS)?;
        require(budget >= INDEX_BYTES, EXCESS)?;
        let mut count = 0u64;
        for blob in files.values() {
            let parts = u64::try_from(blob.bytes.0)
                .map_err(|_| INVALID)?
                .div_ceil(OBJECT as u64);
            count = count.checked_add(parts).ok_or(EXCESS)?;
            if count > PARTS_PER_PAGE as u64 {
                return Ok(true);
            }
            let size = encode(blob)?.len() + 32 + parts as usize * INDEX_BYTES;
            let Some(left) = budget.checked_sub(size) else {
                return Ok(true);
            };
            budget = left;
        }
        Ok(false)
    }

    pub(super) fn prepare(
        &mut self,
        bucket: &Bucket<'_>,
        root: &Root,
        batch: &str,
        mut staged: Option<&mut lan::Packets>,
    ) -> Result<()> {
        require(self.files.is_empty() && self.index.is_none(), INTEGRITY)?;
        let files = blobs(&self.batches)?;
        if self.needs_index(&files)? {
            self.index = bucket.store_parts(root, files.values(), Some(batch))?;
            require(self.index.is_some(), EXCESS)?;
        } else {
            for blob in files.values() {
                self.files.push(bucket.keys.upload_file(
                    bucket.endpoint,
                    blob,
                    root.sync_object(blob)?,
                    batch,
                    staged.as_deref_mut(),
                )?);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Inventory {
    remaining: BTreeSet<String>,
    retained: BTreeSet<String>,
    closed: BTreeMap<u64, String>,
}

impl Inventory {
    fn retain(&mut self, object: &Object) -> Result<()> {
        if self.retained.insert(object.key.clone()) {
            require(self.remaining.remove(&object.key), MISSING)?;
        }
        Ok(())
    }

    fn inspect(
        &mut self,
        bucket: &Bucket<'_>,
        account: &Account<'_>,
        live: &Barrier,
        mark: &Mark,
    ) -> Result<()> {
        self.remaining = bucket.endpoint.inventory(false)?;
        require(self.remaining.remove(HEAD), MISSING)?;
        let mut expected = mark.hash.clone();
        let mut mode = live.clone();
        let mut current = Some(Head::parse(&bucket.endpoint.head()?.ok_or(MISSING)?.body)?);
        let mut revision = mark.revision;
        let mut fenced = mark.fenced;
        while let Some(head) = current {
            let keys = bucket.keys.ancestor(&head.header)?;
            let verified = head.verify(&keys, account, &mode, false, revision < mark.revision)?;
            let front = verified.front;
            require(
                verified.hash == expected && front.revision == revision,
                STALE,
            )?;
            let owner = front.recycle_generation.map(|_| front.page.key.as_str());
            require(fenced || owner.is_none(), STALE)?;
            fenced = owner.is_some();
            self.retain(&front.page)?;
            let bytes = keys.download(bucket.endpoint, &front.page, None)?;
            let page: Page = serde_json::from_slice(&bytes)?;
            let objects = references(&keys, bucket.endpoint, &page, owner)?;
            for object in objects {
                self.retain(&object)?;
            }
            if let Some(snapshot) = &page.snapshot {
                require(
                    revision == 1 && snapshot.digest()? == bucket.keys.baseline(),
                    STALE,
                )?;
                let mut next = snapshot.last.clone();
                while let Some(fragment) = next {
                    member(&fragment, None)?;
                    require(!self.retained.contains(&fragment.key), INTEGRITY)?;
                    self.retain(&fragment)?;
                    let bytes = keys.download(bucket.endpoint, &fragment, None)?;
                    let history: HistoryPage = serde_json::from_slice(&bytes)?;
                    let files = transfer::attachments(&history.records)?;
                    for object in indexed_parts(
                        &keys,
                        bucket.endpoint,
                        history.files,
                        files.into_values(),
                        None,
                    )? {
                        self.retain(&object)?;
                    }
                    next = history.previous;
                }
            }
            if fenced
                && revision > 1
                && front.mode == *live
                && head.header == bucket.keys.header
                && page.handover.is_none()
                && page.snapshot.is_none()
            {
                self.closed.insert(revision, front.previous.clone());
            }
            mode = front.mode;
            current = page.previous;
            expected = front.previous;
            revision = revision.checked_sub(1).ok_or(STALE)?;
        }
        require(revision == 0 && expected.is_empty(), STALE)
    }

    fn orphan(&self, bucket: &Bucket<'_>, key: &str, parent: &str) -> Result<Vec<Object>> {
        let response = bucket.endpoint.get(key, MAX_PACKET)?.ok_or(MISSING)?;
        let manifest = Object {
            key: key.into(),
            hash: digest(&response.body),
        };
        let bytes = bucket.keys.open_object(&manifest, &response.body, None)?;
        let page: Page = serde_json::from_slice(&bytes)?;
        require(
            page.handover.is_none()
                && page.snapshot.is_none()
                && page
                    .previous
                    .as_ref()
                    .is_some_and(|prior| prior.header == bucket.keys.header)
                && digest(encode(page.previous.as_ref().ok_or(STALE)?)?) == parent,
            STALE,
        )?;
        let mut objects = references(&bucket.keys, bucket.endpoint, &page, Some(key))?;
        let mut unique = BTreeSet::new();
        for object in &objects {
            require(
                !self.retained.contains(&object.key) && unique.insert(&object.key),
                INTEGRITY,
            )?;
        }
        objects.push(manifest);
        Ok(objects)
    }
}

fn references(
    keys: &Keyring,
    endpoint: &Endpoint,
    page: &Page,
    owner: Option<&str>,
) -> Result<Vec<Object>> {
    let mut expected = blobs(&page.batches)?;
    if page.index.is_some() {
        require(owner.is_some() && page.files.is_empty(), INTEGRITY)?;
        return indexed_parts(keys, endpoint, page.index.clone(), expected.values(), owner);
    }
    let mut objects = vec![];
    for map in &page.files {
        let blob = map.blob();
        require(
            expected.remove(&blob.sha256).as_ref() == Some(blob)
                && map.parts.len() as u64 == (blob.bytes.0 as u64).div_ceil(OBJECT as u64),
            INTEGRITY,
        )?;
        for object in &map.parts {
            member(object, owner)?;
            objects.push(object.clone());
        }
    }
    require(expected.is_empty(), MISSING)?;
    Ok(objects)
}

fn indexed_parts<'a>(
    keys: &Keyring,
    endpoint: &Endpoint,
    mut next: Option<Object>,
    mut files: impl Iterator<Item = &'a Blob>,
    owner: Option<&str>,
) -> Result<Vec<Object>> {
    let mut remaining = files.try_fold(0u64, |count, blob| {
        let bytes = u64::try_from(blob.bytes.0).map_err(|_| INTEGRITY)?;
        count
            .checked_add(bytes.div_ceil(OBJECT as u64))
            .ok_or(LIMIT)
    })?;
    require(remaining <= 131072, LIMIT)?;
    let mut parts = Vec::new();
    let mut pages = Vec::new();
    while let Some(object) = next {
        member(&object, owner)?;
        require(remaining > 0, INTEGRITY)?;
        let bytes = keys.download(endpoint, &object, None)?;
        let index: IndexPage = serde_json::from_slice(&bytes)?;
        let expected = (remaining - 1) % PARTS_PER_PAGE as u64 + 1;
        require(index.parts.len() as u64 == expected, INTEGRITY)?;
        for part in index.parts {
            member(&part, owner)?;
            parts.push(part);
        }
        remaining -= expected;
        pages.push(object);
        next = index.previous;
    }
    require(remaining == 0, MISSING)?;
    parts.extend(pages.into_iter().rev());
    Ok(parts)
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Analysis {
    complete: bool,
    objects: usize,
    retained: usize,
    candidates: usize,
    owned: usize,
    removed: u64,
    removed_bytes: Sequence,
    conditional_delete: bool,
}

impl Root {
    pub(in crate::workspace) fn bucket_maintenance(
        &self,
        account: &Account<'_>,
        reclaim: bool,
    ) -> Result<Value> {
        let (endpoint, preview) = self.saved_bucket(account)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys: preview.keys,
            paused: None,
        };
        bucket.maintain(self, account, reclaim)
    }
}

impl Bucket<'_> {
    fn authorize_maintenance(
        &self,
        root: &Root,
        account: &Account<'_>,
        live: &Barrier,
        mark: &Mark,
    ) -> Result<Instant> {
        let (_, deadline) =
            account.sign(root, live, &digest(encode(&("inventory", &mark.hash))?))?;
        let head = self.endpoint.head()?.ok_or(STALE)?;
        root.check_bucket(&self.keys, account)?;
        require(
            digest(&head.body) == mark.hash
                && root.bucket_mark(&self.keys)?.hash == mark.hash
                && account.mode()? == *live
                && Instant::now() < deadline,
            STALE,
        )?;
        Ok(deadline)
    }

    pub(super) fn maintain(
        &self,
        root: &Root,
        account: &Account<'_>,
        reclaim: bool,
    ) -> Result<Value> {
        let live = account.mode()?;
        let mark = root.bucket_mark(&self.keys)?;
        require(mark.ready && mark.handover.is_none(), STALE)?;
        self.authorize_maintenance(root, account, &live, &mark)?;
        let mut inventory = Inventory::default();
        let mut report = Analysis::default();
        match inventory.inspect(self, account, &live, &mark) {
            Ok(()) => report.complete = true,
            Err(OLD | LIMIT | MISSING | INTEGRITY) => return Ok(serde_json::to_value(report)?),
            Err(error) => return Err(error),
        }
        report.retained = inventory.retained.len();
        report.candidates = inventory.remaining.len();
        report.objects = report.retained + report.candidates;
        let mut groups = Vec::new();
        for name in &inventory.remaining {
            let Some(parent) =
                batch_revision(name).and_then(|number| inventory.closed.get(&number))
            else {
                continue;
            };
            match inventory.orphan(self, name, parent) {
                Ok(objects) => {
                    report.owned += objects.len();
                    groups.push(objects);
                }
                Err(STALE) => (),
                Err(_) => report.complete = false,
            }
        }
        self.authorize_maintenance(root, account, &live, &mark)?;
        if reclaim && report.complete && !groups.is_empty() {
            report.conditional_delete = self.endpoint.probe_delete().unwrap_or(false);
            if report.conditional_delete {
                let mut deadline = self.authorize_maintenance(root, account, &live, &mark)?;
                for group in groups {
                    for object in group {
                        let Some(reply) = self.endpoint.get(&object.key, MAX_PACKET)? else {
                            continue;
                        };
                        if digest(&reply.body) != object.hash {
                            report.complete = false;
                            break;
                        }
                        if Instant::now() >= deadline
                            || report.removed != 0 && report.removed.is_multiple_of(16)
                        {
                            deadline = self.authorize_maintenance(root, account, &live, &mark)?;
                        }
                        require(
                            Instant::now() < deadline
                                && (account.permits)(live.term, live.member_gen),
                            STALE,
                        )?;
                        self.endpoint.conditional_delete(&object.key, &reply.tag)?;
                        report.removed += 1;
                        report.removed_bytes.0 = report
                            .removed_bytes
                            .0
                            .checked_add(reply.body.len() as i64)
                            .ok_or(LIMIT)?;
                    }
                }
            }
        }
        Ok(serde_json::to_value(report)?)
    }
}
