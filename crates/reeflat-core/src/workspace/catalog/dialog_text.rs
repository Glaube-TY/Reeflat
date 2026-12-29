use super::*;
use std::io::{self, Seek, SeekFrom, Write};

const LEAF: usize = 8192;
const WIDTH: usize = 32;
const SPACE: Error = Error("insufficient_storage");

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TextPage {
    offset: u64,
    bytes: u32,
    units: u64,
    height: u8,
    hash: String,
}

struct Log {
    path: PathBuf,
    pin: Pin,
    file: File,
    free: u64,
    unpublished: bool,
}

impl Drop for Log {
    fn drop(&mut self) {
        if self.unpublished
            && identity(&self.file)
                .is_ok_and(|file| file_id(&self.path).is_ok_and(|stored| stored == file))
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn path(base: &Path, session: &str) -> Result<PathBuf> {
    require(is_id(session), BAD)?;
    Ok(base.join("files/.platform/dialog-drafts").join(session))
}

impl Log {
    fn open(base: &Path, session: &str, create: bool, write: bool) -> Result<Self> {
        let path = path(base, session)?;
        let parent = path.parent().ok_or(UNSAFE)?;
        if create {
            backup::ensure_dir(parent)?;
        }
        let pin = Pin::new(parent)?;
        let free = if write {
            snapshots::available(parent)?.1.saturating_sub(64 << 20)
        } else {
            0
        };
        let file = if !write {
            open_file(&path)?
        } else {
            let mut options = File::options();
            options.append(true).read(true).create_new(create);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.custom_flags(0x00200000);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW);
            }
            let writer = options.open(&path)?;
            require(identity(&writer)? == file_id(&path)?, CHANGED)?;
            writer
        };
        Ok(Self {
            path,
            pin,
            file,
            free,
            unpublished: create,
        })
    }
    fn finish(&mut self) -> Result<()> {
        self.file.sync_all()?;
        self.pin.sync()?;
        require(identity(&self.file)? == file_id(&self.path)?, CHANGED)?;
        self.unpublished = false;
        Ok(())
    }
    fn append(&mut self, bytes: &[u8], units: u64, height: u8) -> Result<TextPage> {
        let offset = self.file.seek(SeekFrom::End(0))?;
        require(
            offset
                .checked_add(bytes.len() as u64)
                .is_some_and(|end| end <= i64::MAX as u64),
            SPACE,
        )?;
        if (offset >> 24) != ((offset + bytes.len() as u64) >> 24) {
            self.free = snapshots::available(self.path.parent().ok_or(UNSAFE)?)?
                .1
                .saturating_sub(64 << 20);
        }
        self.free = self.free.checked_sub(bytes.len() as u64).ok_or(SPACE)?;
        self.file.write_all(bytes)?;
        Ok(TextPage {
            offset,
            bytes: bytes.len().try_into().map_err(|_| BAD)?,
            units,
            height,
            hash: digest(bytes),
        })
    }
    fn leaf(&mut self, units: &[u16]) -> Result<TextPage> {
        let bytes = units
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        self.append(&bytes, units.len() as u64, 0)
    }
    fn branch(&mut self, children: &[TextPage]) -> Result<TextPage> {
        let length = children
            .iter()
            .try_fold(0u64, |sum, node| sum.checked_add(node.units).ok_or(SPACE))?;
        let height = children
            .first()
            .ok_or(BAD)?
            .height
            .checked_add(1)
            .ok_or(BAD)?;
        self.append(&serde_json::to_vec(children)?, length, height)
    }
    fn level(&mut self, levels: &mut Vec<Vec<TextPage>>, mut page: TextPage) -> Result<()> {
        loop {
            let level = page.height as usize;
            if levels.len() <= level {
                levels.resize_with(level + 1, Vec::new)
            }
            levels[level].push(page);
            if levels[level].len() < WIDTH {
                return Ok(());
            }
            page = self.branch(&levels[level])?;
            levels[level].clear();
        }
    }
    fn bytes(&mut self, page: &TextPage) -> Result<Vec<u8>> {
        page.validate()?;
        self.file.seek(SeekFrom::Start(page.offset))?;
        let mut bytes = vec![0; page.bytes as usize];
        self.file.read_exact(&mut bytes)?;
        require(digest(&bytes) == page.hash, BAD)?;
        Ok(bytes)
    }
    fn children(&mut self, page: &TextPage) -> Result<Vec<TextPage>> {
        let children: Vec<TextPage> = serde_json::from_slice(&self.bytes(page)?)?;
        require(!children.is_empty() && children.len() <= WIDTH, BAD)?;
        let mut size = 0u64;
        for child in &children {
            child.validate()?;
            require(
                child.height + 1 == page.height && child.offset < page.offset,
                BAD,
            )?;
            size = size.checked_add(child.units).ok_or(BAD)?;
        }
        require(size == page.units, BAD)?;
        Ok(children)
    }
    fn read(&mut self, page: &TextPage, start: u64, end: u64, result: &mut Vec<u16>) -> Result<()> {
        require(start <= end && end <= page.units, BAD)?;
        if page.height == 0 {
            let bytes = self.bytes(page)?;
            result.extend(
                bytes[start as usize * 2..end as usize * 2]
                    .chunks_exact(2)
                    .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]])),
            );
            return Ok(());
        }
        let mut position = 0;
        for child in self.children(page)? {
            let next = position + child.units;
            if start < next && position < end {
                self.read(
                    &child,
                    start.saturating_sub(position),
                    end.min(next) - position,
                    result,
                )?;
            }
            position = next;
        }
        Ok(())
    }
    fn rewrite(
        &mut self,
        page: &TextPage,
        start: u64,
        end: u64,
        insert: &[u16],
    ) -> Result<Vec<TextPage>> {
        require(start <= end && end <= page.units, INVALID)?;
        if page.height == 0 {
            let mut units = Vec::new();
            self.read(page, 0, page.units, &mut units)?;
            if &units[start as usize..end as usize] == insert {
                return Ok(vec![page.clone()]);
            }
            units.splice(start as usize..end as usize, insert.iter().copied());
            let size = if units.len() > LEAF {
                units.len().div_ceil(2)
            } else {
                LEAF
            };
            return units.chunks(size).map(|part| self.leaf(part)).collect();
        }
        let mut updated = Vec::new();
        let mut first = true;
        let mut position = 0;
        for child in self.children(page)? {
            let next = position + child.units;
            if (first && start >= position && start <= next) || (start < next && end > position) {
                let change = if first { insert } else { &[] };
                first = false;
                if !change.is_empty() || start > position || end < next {
                    updated.extend(self.rewrite(
                        &child,
                        start.saturating_sub(position),
                        end.min(next) - position,
                        change,
                    )?);
                }
            } else {
                updated.push(child);
            }
            position = next;
        }
        let size = if updated.len() > WIDTH {
            updated.len().div_ceil(2)
        } else {
            WIDTH
        };
        updated.chunks(size).map(|part| self.branch(part)).collect()
    }
}

impl TextPage {
    pub(super) fn proof(&self, session: &str) -> String {
        digest(format!(
            "{session}:{}:{}:{}:{}:{}",
            self.offset, self.bytes, self.units, self.height, self.hash
        ))
    }
    pub(super) fn validate(&self) -> Result<()> {
        require(
            self.bytes <= 32768
                && self.height <= 32
                && valid_digest(&self.hash)
                && (self.height != 0
                    || self.units <= LEAF as u64 && self.units * 2 == self.bytes as u64)
                && self
                    .offset
                    .checked_add(self.bytes as u64)
                    .is_some_and(|end| end <= i64::MAX as u64)
                && self.units <= i64::MAX as u64 / 2,
            BAD,
        )
    }
    pub(super) fn create(
        base: &Path,
        session: &str,
        load: impl FnOnce(&mut dyn FnMut(&str) -> Result<()>) -> Result<()>,
    ) -> Result<Self> {
        let mut log = Log::open(base, session, true, true)?;
        let mut levels = Vec::new();
        let mut units = Vec::with_capacity(LEAF);
        load(&mut |text| {
            for unit in text.encode_utf16() {
                units.push(unit);
                if units.len() == LEAF {
                    let page = log.leaf(&units)?;
                    log.level(&mut levels, page)?;
                    units.clear();
                }
            }
            Ok(())
        })?;
        if !units.is_empty() || levels.is_empty() {
            let page = log.leaf(&units)?;
            log.level(&mut levels, page)?;
        }
        let mut level = 0;
        while level + 1 < levels.len() {
            if !levels[level].is_empty() {
                let page = log.branch(&levels[level])?;
                log.level(&mut levels, page)?;
            }
            level += 1;
        }
        let pages = levels.last_mut().ok_or(BAD)?;
        let top = if pages.len() == 1 {
            pages.pop().ok_or(BAD)?
        } else {
            log.branch(pages)?
        };
        top.validate()?;
        log.finish()?;
        Ok(top)
    }
    pub(super) fn splice(
        &self,
        base: &Path,
        session: &str,
        start: u64,
        end: u64,
        insert: &[u16],
    ) -> Result<Self> {
        require(start <= end && end <= self.units, INVALID)?;
        if start == end && insert.is_empty() {
            return Ok(self.clone());
        }
        let mut log = Log::open(base, session, false, true)?;
        let mut result = log.rewrite(self, start, end, insert)?;
        let next = match result.len() {
            0 => log.leaf(&[])?,
            1 => result.pop().ok_or(BAD)?,
            _ => log.branch(&result)?,
        };
        next.validate()?;
        log.finish()?;
        Ok(next)
    }
    pub(super) fn length(&self) -> u64 {
        self.units * 2
    }
    pub(super) fn wire(&self, base: &Path, session: &str, offset: u64) -> Result<Vec<u8>> {
        require(offset <= self.length() && offset.is_multiple_of(2), INVALID)?;
        let start = offset / 2;
        let end = self.units.min(start + 24576);
        let mut units = Vec::new();
        let mut log = Log::open(base, session, false, false)?;
        log.read(self, start, end, &mut units)?;
        Ok(units.into_iter().flat_map(u16::to_le_bytes).collect())
    }
    pub(super) fn plain(&self, base: &Path, session: &str) -> Result<impl Read + use<>> {
        Ok(Plain {
            log: Log::open(base, session, false, false)?,
            page: self.clone(),
            offset: 0,
            buffer: io::Cursor::new(Vec::new()),
        })
    }
    pub(super) fn remove(&self, base: &Path, session: &str) -> Result<()> {
        let mut log = Log::open(base, session, false, false)?;
        log.bytes(self)?;
        require(identity(&log.file)? == file_id(&log.path)?, CHANGED)?;
        std::fs::remove_file(&log.path)?;
        Ok(())
    }
}
struct Plain {
    log: Log,
    page: TextPage,
    offset: u64,
    buffer: io::Cursor<Vec<u8>>,
}
impl Read for Plain {
    fn read(&mut self, target: &mut [u8]) -> io::Result<usize> {
        if self.buffer.position() == self.buffer.get_ref().len() as u64
            && self.offset < self.page.units
        {
            let end = self.page.units.min(self.offset + LEAF as u64);
            let mut units = Vec::new();
            self.log
                .read(&self.page, self.offset, end, &mut units)
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if end < self.page.units && matches!(units.last(), Some(0xd800..=0xdbff)) {
                units.pop();
            }
            let text = String::from_utf16(&units).map_err(|_| io::ErrorKind::InvalidData)?;
            self.offset += units.len() as u64;
            self.buffer = io::Cursor::new(text.into_bytes());
        }
        self.buffer.read(target)
    }
}

#[test]
fn dialog_external_log_cleanup_and_repeated_prefix_edits() -> Result<()> {
    use super::dialog_state::DialogEditor;
    let (_parent, _proof, root) = super::super::tests::create()?;
    let base = root.inner.lock().unwrap().path.clone();
    let folder = base.join("files/.platform/dialog-drafts");
    let block = "a".repeat(LEAF);
    assert!(
        DialogEditor::create(&root, |write| {
            write(&block)?;
            Err(CONFLICT)
        })
        .is_err()
    );
    assert_eq!(std::fs::read_dir(&folder)?.count(), 0);
    let preview = DialogEditor::create(&root, |write| write(&block))?;
    assert_eq!(std::fs::read_dir(&folder)?.count(), 1);
    drop(preview);
    assert_eq!(std::fs::read_dir(&folder)?.count(), 0);
    let session = id()?;
    let initial = TextPage::create(&base, &session, |write| {
        for _ in 0..WIDTH {
            write(&block)?;
        }
        Ok(())
    })?;
    let mut next = initial.clone();
    for _ in 0..40 {
        next = next.splice(&base, &session, 0, 0, &[98])?;
    }
    assert!(next.height <= 2);
    let mut prefix = [0; 42];
    initial.plain(&base, &session)?.read_exact(&mut prefix)?;
    assert_eq!(prefix, [b'a'; 42]);
    next.plain(&base, &session)?.read_exact(&mut prefix)?;
    assert_eq!(prefix[..40], [b'b'; 40]);
    assert_eq!(prefix[40..], [b'a'; 2]);
    next.remove(&base, &session)?;
    Ok(())
}
