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

struct Inventory {
    db: Connection,
}

impl Inventory {
    fn new() -> Result<Self> {
        let db = storage::listing::ledger()?;
        db.execute_batch(
            "CREATE TABLE closed(revision TEXT PRIMARY KEY, parent TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE reclaim(id INTEGER PRIMARY KEY, owner TEXT NOT NULL, class INTEGER NOT NULL, key TEXT UNIQUE, hash TEXT NOT NULL);
             CREATE INDEX deletion_order ON reclaim(owner,class,id DESC)",
        )?;
        Ok(Self { db })
    }
    fn retain(&self, object: &Object) -> Result<()> {
        let rows = self
            .db
            .prepare_cached("UPDATE names SET live=? WHERE key=? AND live IS NULL")?
            .execute(params![object.hash, object.key])?;
        require(rows == 1, MISSING)
    }

    fn candidate(&self, owner: &str, object: &Object, class: u8) -> Result<()> {
        let rows = self
            .db
            .prepare_cached(
                "INSERT OR IGNORE INTO reclaim(owner,class,key,hash)
             SELECT ?,?,key,? FROM names WHERE key=? AND live IS NULL",
            )?
            .execute(params![owner, class, object.hash, object.key])?;
        require(rows == 1, INTEGRITY)
    }

    fn inspect(
        &mut self,
        bucket: &Bucket<'_>,
        account: &Account<'_>,
        live: &Barrier,
        mark: &Mark,
    ) -> Result<()> {
        bucket.endpoint.listing(&self.db, false)?;
        require(
            self.db.execute("DELETE FROM names WHERE key=?", [HEAD])? == 1,
            MISSING,
        )?;
        let mut expected = mark.hash.clone();
        let mut mode = live.clone();
        let mut current = Some(Head::parse(&bucket.endpoint.head()?.ok_or(MISSING)?.body)?);
        let mut revision = mark.revision;
        let mut fenced = mark.fenced;
        let mut keys = bucket.keys.duplicate()?;
        while let Some(head) = current {
            if keys.header.generation != head.header.generation {
                require(
                    keys.header.generation == head.header.generation.checked_add(1).ok_or(STALE)?,
                    STALE,
                )?;
                self.retain(keys.history_page().ok_or(STALE)?)?;
            }
            keys.rewind(bucket.endpoint, &head.header)?;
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
            references(&keys, bucket.endpoint, &page, owner, |object, _| {
                self.retain(object)
            })?;
            if let Some(snapshot) = &page.snapshot {
                require(
                    revision == 1 && snapshot.digest()? == bucket.keys.baseline(),
                    STALE,
                )?;
                let mut next = snapshot.last.clone();
                while let Some(fragment) = next {
                    member(&fragment, None)?;
                    self.retain(&fragment)?;
                    let bytes = keys.download(bucket.endpoint, &fragment, None)?;
                    let history: HistoryPage = serde_json::from_slice(&bytes)?;
                    let files = transfer::attachments(&history.records)?;
                    indexed_parts(
                        &keys,
                        bucket.endpoint,
                        history.files,
                        files.into_values(),
                        None,
                        |object, _| self.retain(object),
                    )?;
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
                self.db
                    .prepare_cached("INSERT INTO closed VALUES(?,?)")?
                    .execute(params![revision.to_string(), front.previous])?;
            }
            mode = front.mode;
            current = page.previous;
            expected = front.previous;
            revision = revision.checked_sub(1).ok_or(STALE)?;
        }
        require(
            revision == 0 && expected.is_empty() && keys.header.generation == 1,
            STALE,
        )
    }

    fn orphan(&self, bucket: &Bucket<'_>, key: &str, parent: &str) -> Result<()> {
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
        references(
            &bucket.keys,
            bucket.endpoint,
            &page,
            Some(key),
            |object, class| self.candidate(key, object, class),
        )?;
        self.candidate(key, &manifest, 2)
    }
}

fn references(
    keys: &Keyring,
    endpoint: &Endpoint,
    page: &Page,
    owner: Option<&str>,
    mut visit: impl FnMut(&Object, u8) -> Result<()>,
) -> Result<()> {
    let mut expected = blobs(&page.batches)?;
    if page.index.is_some() {
        require(owner.is_some() && page.files.is_empty(), INTEGRITY)?;
        return indexed_parts(
            keys,
            endpoint,
            page.index.clone(),
            expected.values(),
            owner,
            visit,
        );
    }
    for map in &page.files {
        let blob = map.blob();
        require(
            expected.remove(&blob.sha256).as_ref() == Some(blob)
                && map.parts.len() as u64 == (blob.bytes.0 as u64).div_ceil(OBJECT as u64),
            INTEGRITY,
        )?;
        for object in &map.parts {
            member(object, owner)?;
            visit(object, 0)?;
        }
    }
    require(expected.is_empty(), MISSING)
}

fn indexed_parts<'a>(
    keys: &Keyring,
    endpoint: &Endpoint,
    next: Option<Object>,
    mut files: impl Iterator<Item = &'a Blob>,
    owner: Option<&str>,
    visit: impl FnMut(&Object, u8) -> Result<()>,
) -> Result<()> {
    let remaining = files.try_fold(0u64, |count, blob| {
        let bytes = u64::try_from(blob.bytes.0).map_err(|_| INTEGRITY)?;
        count
            .checked_add(bytes.div_ceil(OBJECT as u64))
            .ok_or(LIMIT)
    })?;
    walk_parts(
        next,
        remaining,
        owner,
        |object| {
            let bytes = keys.download(endpoint, object, None)?;
            Ok(serde_json::from_slice(&bytes)?)
        },
        visit,
    )
}

fn walk_parts(
    mut next: Option<Object>,
    mut remaining: u64,
    owner: Option<&str>,
    mut fetch: impl FnMut(&Object) -> Result<IndexPage>,
    mut visit: impl FnMut(&Object, u8) -> Result<()>,
) -> Result<()> {
    while let Some(object) = next {
        member(&object, owner)?;
        require(remaining > 0, INTEGRITY)?;
        visit(&object, 1)?;
        let index = fetch(&object)?;
        let expected = (remaining - 1) % PARTS_PER_PAGE as u64 + 1;
        require(index.parts.len() as u64 == expected, INTEGRITY)?;
        for part in index.parts {
            member(&part, owner)?;
            visit(&part, 0)?;
        }
        remaining -= expected;
        next = index.previous;
    }
    require(remaining == 0, MISSING)
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Analysis {
    complete: bool,
    objects: u64,
    retained: u64,
    candidates: u64,
    owned: u64,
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
        let mut inventory = Inventory::new()?;
        let mut report = Analysis::default();
        match inventory.inspect(self, account, &live, &mark) {
            Ok(()) => report.complete = true,
            Err(OLD | LIMIT | MISSING | INTEGRITY) => return Ok(serde_json::to_value(report)?),
            Err(error) => return Err(error),
        }
        (report.objects, report.retained) =
            inventory
                .db
                .query_row("SELECT count(*),count(live) FROM names", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        report.candidates = report.objects - report.retained;
        let mut names = inventory
            .db
            .prepare("SELECT key FROM names WHERE live IS NULL ORDER BY key")?;
        for item in names.query_map([], |row| row.get::<_, String>(0))? {
            let name = item?;
            let Some(revision) = batch_revision(&name) else {
                continue;
            };
            let parent: Option<String> = inventory
                .db
                .prepare_cached("SELECT parent FROM closed WHERE revision=?")?
                .query_row([revision.to_string()], |row| row.get(0))
                .optional()?;
            let Some(parent) = parent else { continue };
            match inventory.orphan(self, &name, &parent) {
                Ok(()) | Err(STALE) => (),
                Err(_) => return Ok(serde_json::to_value(Analysis::default())?),
            }
        }
        report.owned = inventory
            .db
            .query_row("SELECT count(*) FROM reclaim", [], |row| row.get(0))?;
        self.authorize_maintenance(root, account, &live, &mark)?;
        if reclaim && report.owned > 0 {
            report.conditional_delete = self.endpoint.probe_delete().unwrap_or(false);
            if report.conditional_delete {
                let mut deadline = self.authorize_maintenance(root, account, &live, &mark)?;
                let mut selected = inventory
                    .db
                    .prepare("SELECT key,hash FROM reclaim ORDER BY owner,class,id DESC")?;
                let mut rows = selected.query([])?;
                while let Some(row) = rows.next()? {
                    let object = Object {
                        key: row.get(0)?,
                        hash: row.get(1)?,
                    };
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
                        Instant::now() < deadline && (account.permits)(live.term, live.member_gen),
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
        Ok(serde_json::to_value(report)?)
    }
}

#[test]
#[ignore]
fn streamed_inventory_marks_more_than_131072_parts() -> Result<()> {
    let inventory = Inventory::new()?;
    let count = 131_073;
    let pages = 33;
    let object = |number: u64| Object {
        key: format!("{number:048x}"),
        hash: digest(number.to_le_bytes()),
    };
    let mut listed = inventory
        .db
        .prepare_cached("INSERT INTO names(key) VALUES(?)")?;
    for number in 1..=count + pages {
        listed.execute([object(number).key])?;
    }
    let mut remaining = count;
    let mut visited = 0;
    walk_parts(
        Some(object(count + pages)),
        count,
        None,
        |page| {
            let number = count + pages - visited;
            assert_eq!(page.key, object(number).key);
            let end = remaining;
            remaining -= (end - 1) % PARTS_PER_PAGE as u64 + 1;
            visited += 1;
            Ok(IndexPage {
                previous: (remaining != 0).then(|| object(number - 1)),
                parts: (remaining + 1..=end).map(object).collect(),
            })
        },
        |part, _| inventory.retain(part),
    )?;
    assert_eq!(visited, pages);
    assert_eq!(
        inventory
            .db
            .query_row("SELECT count(live) FROM names", [], |r| r.get::<_, u64>(0))?,
        count + pages
    );
    assert!(inventory.candidate("miss", &object(1), 0).is_err());
    assert!(inventory.candidate("miss", &object(0), 0).is_err());
    assert!(walk_parts(None, count, None, |_| Err(BAD), |_, _| Ok(())).is_err());
    eprintln!(
        "S11L3 {}",
        json!({"parts":count,"indexPages":visited,"unlistedRejected":true,"activeRejected":true})
    );
    Ok(())
}
