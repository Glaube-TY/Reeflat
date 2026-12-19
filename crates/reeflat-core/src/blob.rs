use crate::{Space, storage};
use reeflat_contract::{Fault, SparseOp, sha256};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub const BLOCK: usize = 512 * 1024;
pub const LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub enum Method {
    Get,
    Put { checksum: String },
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct BlockRequest {
    pub blob: Blob,
    pub offset: u64,
    pub method: Method,
}

#[derive(Serialize, Deserialize)]
pub enum Transfer {
    Direct,
    Presigned {
        request: BlockRequest,
        url: String,
        expires_ms: u64,
    },
}

pub trait ObjectStore {
    fn grant(&self, request: &BlockRequest, now: u64) -> Result<Transfer, Fault>;
}

impl ObjectStore for Objects {
    fn grant(&self, request: &BlockRequest, _: u64) -> Result<Transfer, Fault> {
        if request.method == Method::Get {
            self.require(&request.blob)?
        }
        Ok(Transfer::Direct)
    }
}

impl BlockRequest {
    pub fn transfer(&self, store: &impl ObjectStore, now: u64) -> Result<Transfer, Fault> {
        self.blob.block_len(self.offset)?;
        if let Method::Put { checksum } = &self.method {
            Blob {
                digest: checksum.clone(),
                size: 1,
            }
            .validate()?;
        }
        let transfer = store.grant(self, now)?;
        if let Transfer::Presigned {
            request,
            url,
            expires_ms,
        } = &transfer
        {
            let key = format!("/objects/{}/{}?", self.blob.digest, self.offset);
            let (host, query) = url
                .strip_prefix("https://")
                .and_then(|rest| rest.split_once(&key))
                .ok_or(Fault::Invalid)?;
            if self != request
                || *expires_ms <= now
                || *expires_ms > now.saturating_add(900_000)
                || host.is_empty()
                || !host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
                || query.is_empty()
            {
                return Err(Fault::Integrity);
            }
        }
        Ok(transfer)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Blob {
    pub digest: String,
    pub size: u64,
}

impl Blob {
    pub fn validate(&self) -> Result<(), Fault> {
        if !(1..=LIMIT).contains(&self.size)
            || self.digest.len() != 64
            || !self
                .digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(Fault::Invalid);
        }
        Ok(())
    }

    pub fn reference(op: &SparseOp) -> Result<Option<Self>, Fault> {
        if op.entity_type != "attachment" || op.deleted {
            return Ok(None);
        }
        if op.attr_key != "bytes" || op.element_id.is_some() {
            return Err(Fault::Invalid);
        }
        let blob = Self {
            digest: op.entity_id.clone(),
            size: op.value.as_u64().ok_or(Fault::Invalid)?,
        };
        blob.validate()?;
        Ok(Some(blob))
    }

    pub fn block_len(&self, offset: u64) -> Result<usize, Fault> {
        self.validate()?;
        if offset >= self.size || !offset.is_multiple_of(BLOCK as u64) {
            return Err(Fault::Invalid);
        }
        Ok((self.size - offset).min(BLOCK as u64) as usize)
    }
}

#[derive(Clone)]
pub struct Objects {
    folder: PathBuf,
    writing: Arc<Mutex<()>>,
}

impl Space {
    pub fn objects(&self) -> Result<Objects, Fault> {
        let folder = self.root.join("objects");
        fs::create_dir_all(&folder).map_err(storage)?;
        if !fs::symlink_metadata(&folder).map_err(storage)?.is_dir() {
            return Err(Fault::Integrity);
        }
        Ok(Objects {
            folder,
            writing: self.object_lock.clone(),
        })
    }

    pub fn attach(&mut self, blob: &Blob) -> Result<(), Fault> {
        self.objects()?.require(blob)?;
        let op = self.edit(
            "attachment",
            &blob.digest,
            "bytes",
            None,
            Some(blob.size.into()),
        )?;
        self.merge_ops(&[op])
    }
}

impl Objects {
    pub fn import(&self, mut source: impl Read) -> Result<Blob, Fault> {
        let (path, mut staging) = crate::StagingPath::create(&self.folder)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; BLOCK];
        let mut size = 0;
        loop {
            let count = source.read(&mut buffer).map_err(storage)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            if size > LIMIT {
                return Err(Fault::Invalid);
            }
            hash.update(&buffer[..count]);
            staging.write_all(&buffer[..count]).map_err(storage)?;
        }
        use std::fmt::Write as _;
        let mut digest = String::with_capacity(64);
        for byte in hash.finalize() {
            write!(&mut digest, "{byte:02x}").expect("hex")
        }
        let blob = Blob { digest, size };
        blob.validate()?;
        let _guard = self.writing.lock().map_err(storage)?;
        if self.offset_inner(&blob)? != size {
            staging.sync_all().map_err(storage)?;
            drop(staging);
            fs::rename(&path.0, self.folder.join(&blob.digest)).map_err(storage)?;
            crate::generation::sync_directory(&self.folder)?;
        }
        Ok(blob)
    }

    fn partial(&self, blob: &Blob) -> PathBuf {
        self.folder
            .join(format!("{}.{}.part", blob.digest, blob.size))
    }

    fn offset_inner(&self, blob: &Blob) -> Result<u64, Fault> {
        blob.validate()?;
        for (path, complete) in [
            (self.folder.join(&blob.digest), true),
            (self.partial(blob), false),
        ] {
            match fs::symlink_metadata(&path) {
                Ok(stat) if stat.is_file() && complete && stat.len() == blob.size => {
                    return Ok(blob.size);
                }
                Ok(stat) if stat.is_file() && !complete && stat.len() <= blob.size => {
                    let aligned = stat.len().min(blob.size - 1) / BLOCK as u64 * BLOCK as u64;
                    if aligned != stat.len() {
                        File::options()
                            .write(true)
                            .open(path)
                            .map_err(storage)?
                            .set_len(aligned)
                            .map_err(storage)?;
                    }
                    return Ok(aligned);
                }
                Ok(_) => return Err(Fault::Integrity),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(Fault::Storage),
            }
        }
        Ok(0)
    }

    pub fn offset(&self, blob: &Blob) -> Result<u64, Fault> {
        let _guard = self.writing.lock().map_err(storage)?;
        self.offset_inner(blob)
    }

    pub fn require(&self, blob: &Blob) -> Result<(), Fault> {
        if self.offset(blob)? != blob.size {
            return Err(Fault::Integrity);
        }
        Ok(())
    }

    pub fn append(
        &self,
        blob: &Blob,
        offset: u64,
        bytes: &[u8],
        checksum: &str,
    ) -> Result<u64, Fault> {
        if bytes.len() != blob.block_len(offset)? || sha256(bytes)? != checksum {
            return Err(Fault::Integrity);
        }
        let _guard = self.writing.lock().map_err(storage)?;
        let next = self.offset_inner(blob)?;
        if next > offset {
            return Ok(next);
        }
        if next != offset {
            return Err(Fault::Conflict);
        }
        let path = self.partial(blob);
        let mut file = File::options()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(storage)?;
        file.write_all(bytes).map_err(storage)?;
        let end = offset + bytes.len() as u64;
        if end == blob.size {
            file.sync_all().map_err(storage)?;
            drop(file);
            if sha256(File::open(&path).map_err(storage)?)? != blob.digest {
                fs::remove_file(path).map_err(storage)?;
                return Err(Fault::Integrity);
            }
            fs::rename(path, self.folder.join(&blob.digest)).map_err(storage)?;
            crate::generation::sync_directory(&self.folder)?;
        }
        Ok(end)
    }

    pub fn block(&self, blob: &Blob, offset: u64) -> Result<Vec<u8>, Fault> {
        let mut bytes = vec![0; blob.block_len(offset)?];
        self.require(blob)?;
        let mut file = File::open(self.folder.join(&blob.digest)).map_err(storage)?;
        file.seek(SeekFrom::Start(offset)).map_err(storage)?;
        file.read_exact(&mut bytes).map_err(storage)?;
        Ok(bytes)
    }
}
