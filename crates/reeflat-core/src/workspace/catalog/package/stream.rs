use super::*;
use archive::Entry;
use ring::digest::{Context, SHA256};
use std::io::{Seek, SeekFrom, Write};

const WINDOW: usize = 1 << 20;
const RESOURCE_BLOCK: usize = 64 << 10;

pub(super) trait Input: Read + Seek + Send {}
impl<T: Read + Seek + Send> Input for T {}

pub(super) struct Store {
    stream: Mutex<Box<dyn Input>>,
    pub length: u64,
    pub entries: BTreeMap<String, Entry>,
    blocks: Vec<[u8; 32]>,
    expanded: Mutex<BTreeMap<String, File>>,
    folder: Mutex<Option<PathBuf>>,
}

fn block_hash(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&SHA256, bytes)
        .as_ref()
        .try_into()
        .unwrap()
}

fn checked_range<const BLOCK: usize>(
    stream: &mut dyn Input,
    start: u64,
    size: u64,
    blocks: &[[u8; 32]],
    offset: u64,
    length: usize,
) -> Result<Vec<u8>> {
    let end = offset.checked_add(length as u64).ok_or(PACKAGE)?;
    require(length <= WINDOW && end <= size, PACKAGE)?;
    let mut result = Vec::with_capacity(length);
    let mut position = offset / BLOCK as u64 * BLOCK as u64;
    while position < end {
        let mut bytes = vec![0; (size - position).min(BLOCK as u64) as usize];
        stream.seek(SeekFrom::Start(start.checked_add(position).ok_or(PACKAGE)?))?;
        stream.read_exact(&mut bytes)?;
        let block = usize::try_from(position / BLOCK as u64).map_err(|_| PACKAGE)?;
        require(blocks.get(block) == Some(&block_hash(&bytes)), CHANGED)?;
        result.extend_from_slice(
            &bytes[offset.saturating_sub(position) as usize
                ..(end - position).min(BLOCK as u64) as usize],
        );
        position = position.checked_add(bytes.len() as u64).ok_or(PACKAGE)?;
    }
    Ok(result)
}

impl Entry {
    pub(super) fn visit(
        &self,
        source: &mut dyn Input,
        mut consume: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        source.seek(SeekFrom::Start(self.offset))?;
        let mut remaining = self.packed;
        let mut decoder = flate2::Decompress::new(false);
        let mut crc = flate2::Crc::new();
        let mut produced = 0u64;
        let mut output = vec![0; self.length.clamp(1, RESOURCE_BLOCK as u64) as usize];
        let mut buffered = 0;
        let mut input = [0u8; 32768];
        let mut cursor = 0;
        let mut count = 0;
        loop {
            if cursor == count {
                count = remaining.min(input.len() as u64) as usize;
                if count != 0 {
                    source
                        .read_exact(&mut input[..count])
                        .map_err(|_| PACKAGE)?;
                    remaining -= count as u64;
                }
                cursor = 0;
            }
            let target = &mut output[buffered..];
            let complete = if self.method == 0 {
                let length = target.len().min(count - cursor);
                target[..length].copy_from_slice(&input[cursor..cursor + length]);
                cursor += length;
                buffered += length;
                remaining == 0 && cursor == count
            } else {
                let prior = (decoder.total_in(), decoder.total_out());
                let status = decoder
                    .decompress(&input[cursor..count], target, flate2::FlushDecompress::None)
                    .map_err(|_| PACKAGE)?;
                let used = decoder.total_in() - prior.0;
                let filled = decoder.total_out() - prior.1;
                cursor += used as usize;
                buffered += filled as usize;
                let finished = status == flate2::Status::StreamEnd;
                require(finished || used + filled > 0, PACKAGE)?;
                finished
            };
            if buffered == output.len() || complete {
                produced = produced.checked_add(buffered as u64).ok_or(PACKAGE)?;
                require(produced <= self.length, PACKAGE)?;
                if buffered > 0 {
                    crc.update(&output[..buffered]);
                    consume(&output[..buffered])?;
                    buffered = 0;
                }
            }
            if complete {
                return require(
                    remaining == 0
                        && count == cursor
                        && produced == self.length
                        && crc.sum() == self.crc,
                    PACKAGE,
                );
            }
        }
    }

    pub(super) fn inspect(
        &mut self,
        source: &mut dyn Input,
        collect: bool,
    ) -> Result<(Vec<u8>, String)> {
        let mut bytes = Vec::new();
        let mut sha = Context::new(&SHA256);
        let mut blocks = Vec::new();
        self.visit(source, |block| {
            sha.update(block);
            blocks.push(block_hash(block));
            if collect {
                bytes.extend_from_slice(block);
            }
            Ok(())
        })?;
        self.blocks = blocks;
        Ok((bytes, attachments::hex_digest(sha)))
    }
}

impl Store {
    pub(super) fn new(
        mut source: impl Input + 'static,
        folder: Option<PathBuf>,
        market: bool,
        hash: &mut Option<String>,
    ) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        require(
            !market || length <= Package::MARKET_LIMIT,
            Error("market_package_quota"),
        )?;
        source.rewind()?;
        let mut remaining = length;
        let mut sha = Context::new(&SHA256);
        let mut blocks = Vec::new();
        let mut bytes = vec![0; length.min(WINDOW as u64) as usize];
        while remaining > 0 {
            let count = remaining.min(WINDOW as u64) as usize;
            let window = &mut bytes[..count];
            source.read_exact(window)?;
            sha.update(window);
            blocks.push(block_hash(window));
            remaining -= count as u64;
        }
        *hash = Some(attachments::hex_digest(sha));
        Ok(Self {
            stream: Mutex::new(Box::new(source)),
            length,
            entries: BTreeMap::new(),
            blocks,
            expanded: Mutex::default(),
            folder: Mutex::new(folder),
        })
    }

    pub(super) fn source(&mut self) -> &mut Box<dyn Input> {
        self.stream.get_mut().unwrap()
    }

    pub(super) fn set_cache_dir(&self, path: &Path) {
        *self.folder.lock().unwrap() = Some(path.to_owned());
    }

    pub(super) fn read_at(&self, offset: u64, length: usize) -> Result<Vec<u8>> {
        checked_range::<WINDOW>(
            self.stream.lock().unwrap().as_mut(),
            0,
            self.length,
            &self.blocks,
            offset,
            length,
        )
    }

    pub(super) fn range(
        &self,
        name: &str,
        hash: &str,
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>> {
        let entry = self.entries.get(name).ok_or(PACKAGE)?;
        require(
            length <= WINDOW
                && offset
                    .checked_add(length as u64)
                    .is_some_and(|end| end <= entry.length),
            PACKAGE,
        )?;
        if length == 0 {
            return Ok(Vec::new());
        }
        if entry.method == 0 {
            return checked_range::<RESOURCE_BLOCK>(
                self.stream.lock().unwrap().as_mut(),
                entry.offset,
                entry.length,
                &entry.blocks,
                offset,
                length,
            );
        }
        let mut cache = self.expanded.lock().unwrap();
        if let std::collections::btree_map::Entry::Vacant(slot) = cache.entry(hash.to_owned()) {
            let folder = if cfg!(target_os = "android") {
                self.folder.lock().unwrap().clone().ok_or(PACKAGE)?
            } else {
                std::env::temp_dir()
            };
            ancestry(&folder.join("resource"))?;
            require(
                available(&folder)?.1.saturating_sub(16 << 20) >= entry.length,
                Error("insufficient_storage"),
            )?;
            let mut file = tempfile::tempfile_in(folder)?;
            let mut index = 0;
            entry.visit(self.stream.lock().unwrap().as_mut(), |block| {
                require(entry.blocks.get(index) == Some(&block_hash(block)), CHANGED)?;
                file.write_all(block)?;
                index += 1;
                Ok(())
            })?;
            slot.insert(file);
        }
        let file = cache.get_mut(hash).ok_or(PACKAGE)?;
        checked_range::<RESOURCE_BLOCK>(file, 0, entry.length, &entry.blocks, offset, length)
    }
}
