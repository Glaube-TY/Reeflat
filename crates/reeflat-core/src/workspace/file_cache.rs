use super::*;
use std::{
    collections::VecDeque,
    sync::{
        Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

const MAX_BYTES: usize = 16 << 20;
const MAX_ENTRIES: usize = 64;
const IDLE: Duration = Duration::from_secs(30);

#[derive(PartialEq)]
pub(super) struct Version {
    pub installation: String,
    pub module: String,
    pub file: String,
    pub object: String,
    pub version: String,
    pub request: String,
    pub hash: String,
    pub size: u64,
    pub source: Source,
}

#[derive(PartialEq)]
pub(super) enum Source {
    Published,
    Remote,
    Upload(i64),
    Intent,
}

pub(super) struct Snapshot {
    content: std::result::Result<String, Vec<u8>>,
    pub revisions: Value,
}

impl Snapshot {
    pub fn bytes(&self) -> &[u8] {
        match &self.content {
            Ok(text) => text.as_bytes(),
            Err(bytes) => bytes,
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.content.as_deref().ok()
    }
}

struct Entry {
    version: Version,
    snapshot: Arc<Snapshot>,
    touched: Instant,
    readers: BTreeSet<u64>,
}

#[derive(Default)]
pub(super) struct Pool {
    entries: VecDeque<Entry>,
    pub prefixes: BTreeMap<String, (String, ring::digest::Context)>,
    pub active_stages: BTreeSet<String>,
    pub ranges: BTreeMap<String, (String, String, Instant)>,
}

impl Pool {
    #[cfg(test)]
    pub fn usage(&self) -> (usize, usize) {
        (
            self.entries.len(),
            self.entries
                .iter()
                .map(|entry| entry.snapshot.bytes().len())
                .sum(),
        )
    }
    pub fn expire(&mut self) {
        self.ranges.retain(|_, (_, _, when)| when.elapsed() < IDLE);
        while self
            .entries
            .front()
            .is_some_and(|entry| entry.touched.elapsed() >= IDLE)
        {
            self.entries.pop_front();
        }
    }

    pub fn forget_upload(&mut self, request: &str) {
        self.prefixes.remove(request);
        self.entries.retain(|entry| {
            entry.version.request != request
                || !matches!(entry.version.source, Source::Upload(_) | Source::Intent)
        });
    }

    pub fn revoke(&mut self, installation: &str) {
        self.ranges.retain(|_, (owner, _, _)| owner != installation);
        self.prefixes.retain(|_, (owner, _)| owner != installation);
        self.entries
            .retain(|entry| entry.version.installation != installation);
    }
}

pub(super) struct Reader {
    pool: Weak<Mutex<Pool>>,
    id: u64,
    active: AtomicBool,
}

impl Root {
    pub(super) fn file_reader(&self) -> Arc<Reader> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Arc::new(Reader {
            pool: Arc::downgrade(&self.file_cache),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            active: AtomicBool::new(true),
        })
    }
}

impl Reader {
    pub fn current(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn detach(&self, installation: Option<&str>) {
        if let Some(pool) = self.pool.upgrade() {
            let mut cache = pool.lock().unwrap();
            if let Some(id) = installation {
                cache.ranges.retain(|_, (owner, _, _)| owner != id);
            }
            cache.entries.retain_mut(|entry| {
                if installation.is_none_or(|owner| entry.version.installation == owner) {
                    entry.readers.remove(&self.id);
                }
                !entry.readers.is_empty()
            });
        }
    }

    pub fn close(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            self.detach(None);
        }
    }

    pub fn snapshot(
        &self,
        version: Version,
        markdown: bool,
        load: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Arc<Snapshot>> {
        let pool = self.pool.upgrade().ok_or(DENIED)?;
        {
            let mut cache = pool.lock().unwrap();
            require(self.current(), DENIED)?;
            cache.expire();
            if let Some(index) = cache
                .entries
                .iter()
                .position(|entry| entry.version == version)
            {
                let mut entry = cache.entries.remove(index).unwrap();
                entry.touched = Instant::now();
                entry.readers.insert(self.id);
                let snapshot = entry.snapshot.clone();
                cache.entries.push_back(entry);
                return Ok(snapshot);
            }
        }
        let bytes = load()?;
        #[cfg(test)]
        measure(|work| work.utf8_bytes += bytes.len());
        let content = String::from_utf8(bytes).map_err(|invalid| invalid.into_bytes());
        let mut revisions = json!({});
        if markdown && let Ok(source) = &content {
            note_text_revisions(&mut revisions, source);
            if !source.contains("[[") && !source.contains("\"rf-asset:") {
                revisions["noReferenceMarkers"] = json!(true);
            }
        }
        let snapshot = Arc::new(Snapshot { content, revisions });
        let mut cache = pool.lock().unwrap();
        require(self.current(), DENIED)?;
        let mut used = snapshot.bytes().len()
            + cache
                .entries
                .iter()
                .map(|item| item.snapshot.bytes().len())
                .sum::<usize>();
        while cache.entries.len() >= MAX_ENTRIES || used > MAX_BYTES {
            let Some(oldest) = cache.entries.pop_front() else {
                return Ok(snapshot);
            };
            used -= oldest.snapshot.bytes().len();
        }
        cache.entries.push_back(Entry {
            version,
            snapshot: snapshot.clone(),
            touched: Instant::now(),
            readers: BTreeSet::from([self.id]),
        });
        Ok(snapshot)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Work {
    pub object_reads: usize,
    pub read_hash_bytes: usize,
    pub seal_bytes: usize,
    pub projection_bytes: u64,
    pub stage_bytes: u64,
    pub utf8_bytes: usize,
    pub note_parses: usize,
    pub append_bytes: usize,
    pub write_hash_bytes: usize,
    pub prefix_reads: usize,
    pub append_calls: usize,
    pub chunk_calls: usize,
}

#[cfg(test)]
thread_local!(static COUNTS: std::cell::RefCell<Work> = Default::default());

#[cfg(test)]
pub(super) fn measure(record: impl FnOnce(&mut Work)) {
    COUNTS.with_borrow_mut(record);
}

#[cfg(test)]
pub(super) fn take() -> Work {
    COUNTS.take()
}

#[test]
fn bounded_snapshots_expire_and_never_reuse_other_versions() -> Result<()> {
    let (_directory, _proof, root) = tests::create()?;
    let reader = root.file_reader();
    let fetch = |index: usize, size: usize| {
        let version = Version {
            installation: "owner".into(),
            module: "notes".into(),
            file: "document".into(),
            object: "object".into(),
            version: index.to_string(),
            request: "request".into(),
            hash: "digest".into(),
            size: size as u64,
            source: Source::Published,
        };
        reader.snapshot(version, false, || Ok(vec![0; size]))
    };
    let original = fetch(0, 1)?;
    assert!(Arc::ptr_eq(&original, &fetch(0, 1)?));
    assert!(!Arc::ptr_eq(&original, &fetch(1, 1)?));
    for index in 2..=MAX_ENTRIES {
        fetch(index, 1)?;
    }
    assert_eq!(
        root.file_cache.lock().unwrap().usage(),
        (MAX_ENTRIES, MAX_ENTRIES)
    );
    assert!(!Arc::ptr_eq(&original, &fetch(0, 1)?));
    for index in 0..5 {
        fetch(index, 4 << 20)?;
    }
    {
        let mut pool = root.file_cache.lock().unwrap();
        assert_eq!(pool.usage(), (4, MAX_BYTES));
        for entry in &mut pool.entries {
            entry.touched -= IDLE;
        }
        pool.expire();
        assert_eq!(pool.usage(), (0, 0));
    }
    fetch(1, 1)?;
    drop(reader);
    assert_eq!(root.file_cache.lock().unwrap().usage(), (0, 0));
    Ok(())
}
