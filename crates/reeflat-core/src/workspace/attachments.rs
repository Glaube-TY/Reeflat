use super::*;
use ring::digest::{Context, SHA256};
use std::io::{Cursor, Write};
use std::time::Instant;

const INLINE: usize = 65536;
const RESERVE: u64 = 64 << 20;
pub fn attachment_length(text: &str) -> Option<u64> {
    let length = text.parse::<i64>().ok()?;
    (length >= 0 && length.to_string() == text).then_some(length as u64)
}

pub(super) enum Content {
    Packed(Vec<u8>),
    Staged(Staging),
}

pub(super) struct Incoming {
    pub content: Content,
    pub size: u64,
    pub hash: String,
    pub format: Option<image::ImageFormat>,
}
trait Source: Read + std::io::Seek + Send {}
impl<T: Read + std::io::Seek + Send> Source for T {}
mod merge;
pub(super) fn merge_base(current: &str, local: &str, heads: &str) -> Result<String> {
    Ok(digest(encode(&(current, local, heads))?))
}
enum Grant {
    Merge(merge::Candidate),
    Upload(Incoming),
    Download(AttachmentReader),
    Open { _copy: ReadOnlyCopy },
}
pub(super) struct ReadOnlyCopy {
    guard: File,
    path: PathBuf,
    _pin: Pin,
    _stage: Staging,
}
#[cfg(windows)]
impl Drop for ReadOnlyCopy {
    fn drop(&mut self) {
        if identity(&self.guard).is_ok_and(|key| file_id(&self.path) == Ok(key))
            && let Ok(metadata) = self.guard.metadata()
        {
            let mut permissions = metadata.permissions();
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&self.path, permissions);
        }
    }
}
#[derive(Default, Clone)]
pub(super) struct Grants(Arc<Mutex<BTreeMap<String, (Instant, String, Grant)>>>);
impl Grants {
    pub(super) fn dispatch(
        &self,
        generation: &str,
        copy: ReadOnlyCopy,
        launch: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        copy._pin.verify()?;
        let path = copy.path.clone();
        require(identity(&copy.guard)? == file_id(&path)?, CHANGED)?;
        let ticket = self.put(generation, Grant::Open { _copy: copy })?;
        if let Err(error) = launch(&path) {
            self.0.lock().unwrap().remove(&ticket);
            return Err(error);
        }
        Ok(())
    }
    fn put(&self, generation: &str, grant: Grant) -> Result<String> {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|_, (created, scope, _)| {
            created.elapsed() < Duration::from_secs(300) && scope == generation
        });
        require(entries.len() < 128, Error("busy"))?;
        let ticket = id()?;
        entries.insert(
            ticket.clone(),
            (Instant::now(), generation.to_owned(), grant),
        );
        Ok(ticket)
    }
    fn take(&self, generation: &str, ticket: &str) -> Result<Grant> {
        let (created, scope, grant) = self.0.lock().unwrap().remove(ticket).ok_or(DENIED)?;
        require(
            scope == generation && created.elapsed() < Duration::from_secs(300),
            DENIED,
        )?;
        Ok(grant)
    }
}
impl Stores {
    pub(super) fn release_duplicate(&self, ticket: &str, hash: &str, size: u64) -> Result<()> {
        let mut grants = self.attachments.0.lock().unwrap();
        if let Some((_, generation, grant)) = grants.get(ticket) {
            require(
                generation == &self.g.generation
                    && matches!(grant,Grant::Upload(upload) if upload.hash==hash && upload.size==size),
                DENIED,
            )?;
            grants.remove(ticket);
        }
        Ok(())
    }
    pub(super) fn incoming(&self, ticket: &str) -> Result<Incoming> {
        match self.attachments.take(&self.g.generation, ticket)? {
            Grant::Upload(upload) => Ok(upload),
            _ => Err(DENIED),
        }
    }
    pub(super) fn grant_download(
        &self,
        object: &str,
        relative: &str,
        size: u64,
        hash: String,
        extension: String,
    ) -> Result<String> {
        let reader = self.attachment_reader(object, relative, size, hash, extension)?;
        self.attachments
            .put(&self.g.generation, Grant::Download(reader))
    }
    pub(super) fn attachment_reader(
        &self,
        object: &str,
        relative: &str,
        size: u64,
        hash: String,
        extension: String,
    ) -> Result<AttachmentReader> {
        let packed = database::payload(&self.db[1], object)?;
        let source: Box<dyn Source> = if let Some(bytes) = packed {
            require(bytes.len() as u64 == size && digest(&bytes) == hash, BAD)?;
            Box::new(Cursor::new(bytes))
        } else {
            let file = open_file(&self.path.join("files").join(relative))?;
            require(file.metadata()?.len() == size, BAD)?;
            Box::new(file)
        };
        Ok(AttachmentReader {
            source,
            size,
            hash,
            extension,
            _stage: None,
        })
    }
}
pub struct AttachmentReader {
    source: Box<dyn Source>,
    pub size: u64,
    hash: String,
    extension: String,
    _stage: Option<Staging>,
}
impl Read for AttachmentReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.source.read(buffer)
    }
}
impl AttachmentReader {
    pub(super) fn read_only_copy(mut self, folder: &Path, name: &str) -> Result<ReadOnlyCopy> {
        require(leaf(name), DENIED)?;
        require(
            self.size <= snapshots::available(folder)?.1.saturating_sub(RESERVE),
            Error("insufficient_space"),
        )?;
        let stage = Staging::new(folder)?;
        let pin = Pin::new(&stage.path)?;
        let path = stage.path.join(name);
        let mut output = File::create_new(&path)?;
        let key = identity(&output)?;
        self.copy_verified(&mut output)?;
        output.sync_all()?;
        drop(output);
        pin.verify()?;
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1).custom_flags(0x00200000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let guard = options.open(&path)?;
        require(identity(&guard)? == key && file_id(&path)? == key, CHANGED)?;
        let copy = ReadOnlyCopy {
            guard,
            path,
            _pin: pin,
            _stage: stage,
        };
        let mut permissions = copy.guard.metadata()?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&copy.path, permissions)?;
        require(
            copy.guard.metadata()?.permissions().readonly()
                && copy.guard.metadata()?.len() == self.size
                && reeflat_contract::sha256(&copy.guard).map_err(|_| BAD)? == self.hash,
            CHANGED,
        )?;
        Ok(copy)
    }
    pub fn can_open(&self, name: &str) -> bool {
        name.rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(&self.extension))
            && matches!(
                self.extension.as_str(),
                "txt"
                    | "md"
                    | "markdown"
                    | "log"
                    | "csv"
                    | "tsv"
                    | "json"
                    | "pdf"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "webp"
                    | "wav"
                    | "mp3"
                    | "mp4"
                    | "webm"
                    | "docx"
                    | "xlsx"
                    | "pptx"
                    | "odt"
                    | "ods"
                    | "epub"
            )
    }
    pub fn preview(mut self, image: bool) -> Result<Value> {
        use base64::Engine;
        let mut bytes = Vec::new();
        if image {
            let mut decoder = image::ImageReader::new(std::io::BufReader::new(&mut self.source))
                .with_guessed_format()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(64 << 20);
            decoder.limits(limits);
            let decoded = decoder.decode().map_err(|_| INVALID)?;
            decoded
                .thumbnail(512, 512)
                .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
                .map_err(|_| INVALID)?;
        } else {
            self.by_ref().take(8192).read_to_end(&mut bytes)?;
        }
        Ok(json!({"contentBase64":base64::engine::general_purpose::STANDARD.encode(bytes)}))
    }
    pub fn copy_verified(&mut self, mut destination: impl Write) -> Result<()> {
        let mut hash = Context::new(&SHA256);
        let mut buffer = vec![0; 256 << 10];
        let mut remaining = self.size;
        while remaining > 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            self.read_exact(&mut buffer[..count])?;
            hash.update(&buffer[..count]);
            destination.write_all(&buffer[..count])?;
            remaining -= count as u64;
        }
        require(hex_digest(hash) == self.hash, BAD)
    }
}
pub(super) fn hex_digest(hash: Context) -> String {
    hash.finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub struct AttachmentWriter {
    root: Arc<Root>,
    folder: PathBuf,
    generation: String,
    expected: Option<u64>,
    capacity: u64,
    size: u64,
    hash: Context,
    prefix: Vec<u8>,
    output: Option<(File, Staging)>,
}
impl Root {
    pub(super) fn attachment_writer(
        self: &Arc<Self>,
        length: Option<u64>,
    ) -> Result<AttachmentWriter> {
        let (folder, generation) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(!stores.offline, DENIED)?;
            (
                stores.path.join("files/.platform"),
                stores.g.generation.clone(),
            )
        };
        let capacity = snapshots::available(&folder)?
            .1
            .saturating_sub(RESERVE)
            .min(i64::MAX as u64);
        require(
            length.is_none_or(|size| (1..=i64::MAX as u64).contains(&size)),
            INVALID,
        )?;
        Ok(AttachmentWriter {
            root: self.clone(),
            folder,
            generation,
            expected: length,
            capacity,
            size: 0,
            hash: Context::new(&SHA256),
            prefix: Vec::new(),
            output: None,
        })
    }
    pub(super) fn open_attachment(
        &self,
        ticket: &str,
        name: &str,
        launch: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let reader = self.take_attachment(ticket)?;
        require(reader.can_open(name), DENIED)?;
        let (folder, generation, grants) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            (
                stores.path.join("files/.platform"),
                stores.g.generation.clone(),
                stores.attachments.clone(),
            )
        };
        let copy = reader.read_only_copy(&folder, name)?;
        require(self.ready_generation()?.generation == generation, CHANGED)?;
        grants.dispatch(&generation, copy, launch)
    }
    pub(super) fn take_attachment(&self, ticket: &str) -> Result<AttachmentReader> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        match stores.attachments.take(&stores.g.generation, ticket)? {
            Grant::Download(reader) => Ok(reader),
            _ => Err(DENIED),
        }
    }
}
impl AttachmentWriter {
    pub fn shortage(&self) -> Option<Value> {
        self.expected
            .filter(|size| *size > self.capacity)
            .map(|size| json!({"required":size.to_string(),"available":self.capacity.to_string()}))
    }
    pub fn append(&mut self, chunk: &[u8]) -> Result<()> {
        let end = self.size.checked_add(chunk.len() as u64).ok_or(INVALID)?;
        if self.size >> 24 != end >> 24 {
            let free = snapshots::available(&self.folder)?
                .1
                .saturating_sub(RESERVE);
            self.capacity = self.size.saturating_add(free).min(i64::MAX as u64);
        }
        require(
            self.expected.unwrap_or(end).max(end) <= self.capacity,
            Error("insufficient_space"),
        )?;
        require(self.expected.is_none_or(|size| end <= size), INVALID)?;
        if self.output.is_none() && end > INLINE as u64 {
            let stage = Staging::new(&self.folder)?;
            let mut file = File::create_new(stage.path.join("content"))?;
            file.write_all(&self.prefix)?;
            self.prefix.truncate(32);
            self.output = Some((file, stage))
        }
        if let Some((file, _)) = &mut self.output {
            file.write_all(chunk)?;
            self.prefix.extend_from_slice(
                &chunk[..chunk.len().min(32usize.saturating_sub(self.prefix.len()))],
            );
        } else {
            self.prefix.extend_from_slice(chunk)
        }
        self.hash.update(chunk);
        self.size = end;
        Ok(())
    }
    pub fn import(mut self, mut source: impl Read) -> Result<Value> {
        if let Some(shortage) = self.shortage() {
            return Ok(shortage);
        }
        let mut buffer = vec![0; 256 << 10];
        loop {
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            self.append(&buffer[..n])?
        }
        self.finish()
    }
    pub(super) fn markdown_ticket(self) -> Result<Value> {
        use std::io::Seek;
        let (source, stage): (Box<dyn Source>, _) = if let Some((mut file, stage)) = self.output {
            file.rewind()?;
            (Box::new(file), Some(stage))
        } else {
            (Box::new(Cursor::new(self.prefix)), None)
        };
        let reader = AttachmentReader {
            source,
            size: self.size,
            hash: hex_digest(self.hash),
            extension: "md".into(),
            _stage: stage,
        };
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(stores.g.generation == self.generation, CHANGED)?;
        let ticket = stores
            .attachments
            .put(&self.generation, Grant::Download(reader))?;
        Ok(json!({"ticket":ticket,"size":self.size.to_string()}))
    }
    pub fn finish(self) -> Result<Value> {
        require(
            self.size > 0 && self.expected.is_none_or(|size| size == self.size),
            CHANGED,
        )?;
        let format = image::guess_format(&self.prefix).ok();
        let content = if let Some((file, stage)) = self.output {
            file.sync_all()?;
            drop(file);
            Content::Staged(stage)
        } else {
            Content::Packed(self.prefix)
        };
        let hash = hex_digest(self.hash);
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(stores.g.generation == self.generation, CHANGED)?;
        let ticket = stores.attachments.put(
            &self.generation,
            Grant::Upload(Incoming {
                content,
                size: self.size,
                hash: hash.clone(),
                format,
            }),
        )?;
        Ok(json!({"ticket":ticket,"size":self.size.to_string(),"hash":hash}))
    }
}
