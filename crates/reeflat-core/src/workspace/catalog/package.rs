use super::*;
use std::io::Cursor;
mod manifest;
pub(super) use manifest::*;
const LIMIT: usize = 4 << 20;
pub(super) const PACKAGE: Error = Error("invalid_plugin_package");
pub(super) const DECL: Error = Error("invalid_plugin_declaration");
pub(super) const UNSUP: Error = Error("unsupported_plugin_declaration");
pub struct Package {
    pub(super) manifest: Value,
    pub(super) digest: String,
    pub(super) files: BTreeMap<String, Vec<u8>>,
    pub(super) operations: BTreeMap<String, Operation>,
    pub(super) source: Vec<u8>,
}
fn small(b: &[u8], i: usize) -> usize {
    u16::from_le_bytes([b[i], b[i + 1]]) as usize
}
fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn valid_path(name: &str) -> bool {
    (1..=240).contains(&name.len())
        && name.split('/').all(|p| {
            leaf(p)
                && !matches!(
                    p.split('.').next().unwrap().to_ascii_uppercase().as_str(),
                    "COM0" | "LPT0"
                )
                && p.split('.').all(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                })
        })
}
fn directory(bytes: &[u8]) -> Result<usize> {
    require((22..=LIMIT).contains(&bytes.len()), PACKAGE)?;
    let end = &bytes[bytes.len() - 22..];
    let count = small(end, 10);
    let start = word(end, 16) as usize;
    require(
        word(end, 0) == 0x06054b50
            && word(end, 4) == 0
            && small(end, 8) == count
            && (2..=257).contains(&count)
            && small(end, 20) == 0
            && start as u64 + word(end, 12) as u64 == (bytes.len() - 22) as u64,
        PACKAGE,
    )?;
    let mut entries = &bytes[start..bytes.len() - 22];
    let mut offset = 0;
    for _ in 0..count {
        require(
            entries.len() >= 46
                && word(entries, 0) == 0x02014b50
                && small(entries, 6) <= 20
                && small(entries, 8) & !0x808 == 0
                && word(entries, 30) == 0
                && small(entries, 34) == 0
                && word(entries, 42) as usize == offset,
            PACKAGE,
        )?;
        let n = small(entries, 28);
        let mode = word(entries, 38);
        require(
            (1..=240).contains(&n)
                && entries.len() >= 46 + n
                && offset + 30 + n <= start
                && matches!(mode >> 28, 0 | 8)
                && mode & 0x58 == 0,
            PACKAGE,
        )?;
        let header = &bytes[offset..offset + 30 + n];
        let compressed = word(entries, 20) as usize;
        let size = word(entries, 24) as usize;
        require(
            word(header, 0) == 0x04034b50
                && header[4..14] == entries[6..16]
                && small(header, 26) == n
                && small(header, 28) == 0
                && header[30..] == entries[46..46 + n]
                && size <= LIMIT
                && compressed <= LIMIT
                && size <= compressed * 100,
            PACKAGE,
        )?;
        offset += 30 + n + compressed;
        require(offset <= start, PACKAGE)?;
        if header[6] & 8 != 0 {
            require(
                offset + 16 <= start
                    && word(bytes, offset) == 0x08074b50
                    && bytes[offset + 4..offset + 16] == entries[16..28]
                    && header[14..26] == [0; 12],
                PACKAGE,
            )?;
            offset += 16;
        } else {
            require(header[14..26] == entries[16..28], PACKAGE)?
        }
        entries = &entries[46 + n..];
    }
    require(entries.is_empty() && offset == start, PACKAGE)?;
    Ok(count)
}
fn files(bytes: &[u8]) -> Result<(Value, BTreeMap<String, Vec<u8>>)> {
    let count = directory(bytes)?;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| PACKAGE)?;
    require(zip.len() == count, PACKAGE)?;
    let mut all = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for index in 0..count {
        let mut file = zip.by_index(index).map_err(|_| PACKAGE)?;
        let name = file.name().to_owned();
        require(
            matches!(
                file.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ) && file.is_file()
                && valid_path(&name)
                && seen.insert(name.to_ascii_lowercase())
                && file.size() <= (LIMIT - total) as u64
                && (name != "plugin.json" || file.size() <= 131072),
            PACKAGE,
        )?;
        let mut content = vec![];
        let size = file.size();
        (&mut file)
            .take(size + 1)
            .read_to_end(&mut content)
            .map_err(|_| PACKAGE)?;
        require(content.len() as u64 == file.size(), PACKAGE)?;
        total += content.len();
        all.insert(name, content);
    }
    require(total <= bytes.len() * 100, PACKAGE)?;
    let body = all.remove("plugin.json").ok_or(PACKAGE)?;
    Ok((wire::decode_value(&body).map_err(|_| PACKAGE)?, all))
}
impl Package {
    pub fn inspect(source: &[u8]) -> Result<Self> {
        let (manifest, files) = files(source)?;
        Self::verify(source, manifest, files)
    }
    pub fn builtin(source: &[u8]) -> Result<Self> {
        require(source.len() <= LIMIT, PACKAGE)?;
        let v = wire::decode_value(source).map_err(|_| PACKAGE)?;
        require(
            shape(&v, "manifest files", "") && wire::canonical(&v).map_err(|_| PACKAGE)? == source,
            PACKAGE,
        )?;
        let mut files = BTreeMap::new();
        for (name, value) in v["files"].as_object().ok_or(PACKAGE)? {
            let encoded = value.as_str().ok_or(PACKAGE)?;
            let content = STANDARD.decode(encoded).map_err(|_| PACKAGE)?;
            require(STANDARD.encode(&content) == encoded, PACKAGE)?;
            files.insert(name.clone(), content);
        }
        Self::verify(source, v["manifest"].clone(), files)
    }
    fn verify(source: &[u8], manifest: Value, files: BTreeMap<String, Vec<u8>>) -> Result<Self> {
        require(
            canonical(&manifest)?.len() <= 131072
                && manifest["files"]
                    .as_object()
                    .is_some_and(|m| m.len() == files.len())
                && !files.is_empty()
                && files.len()
                    <= if manifest["runtime"] == "static" {
                        256
                    } else {
                        128
                    },
            PACKAGE,
        )?;
        let mut seen = BTreeSet::new();
        for (name, bytes) in &files {
            let info = &manifest["files"][name];
            require(
                valid_path(name)
                    && seen.insert(name.to_ascii_lowercase())
                    && shape(info, "size sha256", "")
                    && info["size"] == bytes.len()
                    && info["sha256"] == digest(bytes),
                PACKAGE,
            )?;
        }
        let operations = admit(&manifest, &files)?;
        Ok(Self {
            source: source.to_vec(),
            digest: digest(source),
            manifest,
            files,
            operations,
        })
    }
    pub fn key(&self) -> &str {
        string(&self.manifest, "key")
    }
    pub fn descriptor(&self) -> &Value {
        &self.manifest
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn descriptors(&self) -> Vec<Descriptor> {
        self.operations
            .values()
            .map(|o| o.descriptor.clone())
            .collect()
    }
    pub(super) fn service(&self, builtin: bool) -> Result<Option<reeflat_runner::Service>> {
        if self.manifest["runtime"] != "ecmascript" {
            return Ok(None);
        }
        let keys = |k| {
            array(&self.manifest, k)
                .iter()
                .map(|a| string(a, "key"))
                .collect::<Vec<_>>()
        };
        let names = self
            .operations
            .iter()
            .filter(|(_, op)| op.collection.is_none())
            .map(|(k, _)| k)
            .collect::<Vec<_>>();
        let spec = json!({"operations":names,"views":keys("views"),"intervals":keys("intervals"),"entitySources":keys("entitySources"),"configuration":!keys("configuration").is_empty()});
        let source = std::str::from_utf8(&self.files[string(&self.manifest, "entry")])
            .map_err(|_| PACKAGE)?;
        if builtin
            && matches!(
                self.key(),
                "notes"
                    | "tasks"
                    | "accounting"
                    | "calendar"
                    | "capsules"
                    | "journal"
                    | "files"
                    | "launcher"
                    | "assistant"
            )
        {
            reeflat_runner::Service::bundled(&spec, self.key(), source)
        } else {
            reeflat_runner::Service::new(&spec, source)
        }
        .map(Some)
        .map_err(|_| UNAVAILABLE)
    }
}
