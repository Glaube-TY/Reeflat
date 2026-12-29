use super::*;
use std::io::{Cursor, Write};
mod archive;
mod manifest;
mod picture;
mod stream;
#[cfg(test)]
mod tests;
mod theme;
pub(super) use manifest::*;
use stream::Store;

#[cfg(test)]
thread_local! {
    static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EXPANDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn counts() -> (usize, usize) {
    (OPENED.get(), EXPANDED.get())
}

pub(super) const PACKAGE: Error = Error("invalid_plugin_package");
pub(super) const DECL: Error = Error("invalid_plugin_declaration");
pub(super) const UNSUP: Error = Error("unsupported_plugin_declaration");
const BUNDLED_JSON_LIMIT: usize = 4 << 20;
pub struct Package {
    pub(super) manifest: Value,
    configuration_index: std::sync::OnceLock<BTreeMap<String, usize>>,
    pub(super) digest: String,
    pub(super) files: BTreeMap<String, Vec<u8>>,
    pub(super) operations: BTreeMap<String, Operation>,
    store: Store,
    display: Value,
    positions: Value,
    pub appearance_bytes: u64,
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

fn declared_files(manifest: &Value, count: usize) -> Result<()> {
    require(
        canonical(manifest)?.len() <= 131072
            && manifest["files"]
                .as_object()
                .is_some_and(|files| files.len() == count)
            && count > 0
            && count
                <= if manifest["runtime"] == "static" {
                    256
                } else {
                    128
                },
        PACKAGE,
    )
}

fn member(manifest: &Value, name: &str, length: u64) -> Result<()> {
    let info = &manifest["files"][name];
    require(
        valid_path(name) && shape(info, "size sha256", "") && info["size"] == length,
        PACKAGE,
    )
}

fn inline(manifest: &Value, path: &str, length: u64) -> Result<bool> {
    if manifest["runtime"] == "ecmascript" && manifest["entry"] == path {
        require(length <= 1 << 20, Error("entry_script_too_large"))?;
        return Ok(true);
    }
    let limit = if manifest["appIcon"] == path {
        256 << 10
    } else if manifest["preview"] == path {
        768 << 10
    } else if ["default", "en", "zh"]
        .iter()
        .any(|key| manifest["readme"][key] == path)
    {
        65536
    } else {
        return Ok(false);
    };
    require(length <= limit, DECL)?;
    Ok(true)
}

impl Package {
    pub(super) fn configuration_position(&self, name: &str) -> Result<usize> {
        self.configuration_index
            .get_or_init(|| {
                array(&self.manifest, "configuration")
                    .iter()
                    .enumerate()
                    .map(|(index, field)| (string(field, "key").to_owned(), index))
                    .collect()
            })
            .get(name)
            .copied()
            .ok_or(INVALID)
    }
    pub const MARKET_LIMIT: u64 = 64 << 20;

    pub fn open(path: &Path, market: bool) -> Result<Self> {
        Self::open_report(path, market, &mut None)
    }

    pub fn open_report(path: &Path, market: bool, hash: &mut Option<String>) -> Result<Self> {
        #[cfg(test)]
        OPENED.set(OPENED.get() + 1);
        let path = std::path::absolute(path).map_err(|_| Error("unreadable_package"))?;
        let file = open_file(&path).map_err(|_| Error("unreadable_package"))?;
        let original = file.metadata()?;
        let store = Store::new(file, path.parent().map(Path::to_owned), market, hash)?;
        #[cfg(test)]
        EXPANDED.set(EXPANDED.get() + 1);
        let package = Self::parse(store, hash.clone().ok_or(PACKAGE)?, market)?;
        let current = path.symlink_metadata()?;
        require(
            current.is_file()
                && current.len() == original.len()
                && current.modified()? == original.modified()?,
            CHANGED,
        )?;
        Ok(package)
    }

    #[cfg(test)]
    pub fn inspect(source: &[u8]) -> Result<Self> {
        let mut hash = None;
        let store = Store::new(
            Cursor::new(source.to_owned()),
            Some(std::env::temp_dir()),
            false,
            &mut hash,
        )?;
        Self::parse(store, hash.ok_or(PACKAGE)?, false)
    }

    fn parse(mut store: Store, hash: String, market: bool) -> Result<Self> {
        let length = store.length;
        let source = store.source();
        let mut entries = archive::index(source, length)?;
        let mut declaration = entries.remove("plugin.json").ok_or(PACKAGE)?;
        require(declaration.length <= 131072, PACKAGE)?;
        let body = declaration.inspect(source.as_mut(), true)?.0;
        let manifest = wire::decode_value(&body).map_err(|_| PACKAGE)?;
        declared_files(&manifest, entries.len())?;
        let mut files = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut checked = BTreeSet::new();
        let mut appearance_bytes = 0u64;
        let theme = manifest["runtime"] == "static";
        for (path, entry) in &mut entries {
            member(&manifest, path, entry.length)?;
            let retain = inline(&manifest, path, entry.length)?;
            let appearance = theme && !retain;
            let resource_format = path.rsplit('.').next().unwrap();
            let decode = appearance && resource_format != "woff2";
            if decode {
                let limit = match resource_format {
                    "css" => 1 << 20,
                    "svg" => 4 << 20,
                    _ => 16 << 20,
                };
                require(entry.length <= limit, Error("appearance_budget"))?;
            }
            let (bytes, digest) = entry.inspect(source.as_mut(), retain || decode)?;
            require(manifest["files"][path]["sha256"] == digest, PACKAGE)?;
            if retain {
                files.insert(path.clone(), bytes);
            } else if appearance {
                if checked.insert((digest.clone(), resource_format)) {
                    theme::validate(path, &bytes)?;
                }
                if seen.insert(digest) {
                    appearance_bytes = appearance_bytes.checked_add(entry.length).ok_or(PACKAGE)?;
                }
            }
        }
        store.entries = entries;
        let operations = admit(&manifest, &files)?;
        if theme {
            theme::keys(&manifest["appearance"])?;
        }
        let mut package = Self {
            manifest,
            configuration_index: Default::default(),
            digest: hash,
            files,
            operations,
            store,
            display: json!({}),
            positions: json!({}),
            appearance_bytes,
        };
        package.validate_display(market)?;
        Ok(package)
    }

    fn validate_display(&mut self, market: bool) -> Result<()> {
        let manifest = &self.manifest;
        if market {
            for key in ["url", "author", "description", "readme", "appIcon"] {
                require(!manifest[key].is_null(), Error("missing_metadata"))?;
            }
            require(
                manifest["author"]
                    .as_str()
                    .is_some_and(|author| author.chars().count() <= 80),
                Error("invalid_author"),
            )?;
            for language in ["en", "zh"] {
                require(
                    string(&manifest["description"], language).len() <= 512,
                    Error("description_too_long"),
                )?;
            }
            require(
                semver::Version::parse(string(manifest, "version"))
                    .is_ok_and(|v| v != semver::Version::new(0, 0, 0)),
                Error("invalid_version"),
            )?;
            require(
                array(manifest, "views").is_empty(),
                Error("unsupported_view"),
            )?;
        }
        for path in manifest["readme"]
            .as_object()
            .into_iter()
            .flat_map(|names| names.values())
            .filter_map(Value::as_str)
        {
            self.display[path] = manifest["files"][path].clone();
        }
        for field in ["appIcon", "preview"] {
            if let Some(path) = manifest[field].as_str() {
                let icon = field == "appIcon";
                require(
                    !market || !icon || path.ends_with(".png") || path.ends_with(".webp"),
                    Error("invalid_icon"),
                )?;
                let bytes = self.files.get(path).ok_or(DECL)?;
                self.display[path] = manifest["files"][path].clone();
                if path.ends_with(".svg") {
                    theme::validate(path, bytes)?;
                } else {
                    let (width, height) =
                        picture::dimensions(bytes, market && icon).map_err(Error)?;
                    self.display[path]["width"] = json!(width);
                    self.display[path]["height"] = json!(height);
                }
            }
        }
        for path in self.display.as_object().ok_or(PACKAGE)?.keys() {
            let entry = self.store.entries.get(path).ok_or(PACKAGE)?;
            self.positions[path] = json!({"offset":entry.offset,"compressedSize":entry.packed,"method":entry.method,"crc32":entry.crc});
        }
        Ok(())
    }

    pub fn display(&self) -> &Value {
        &self.display
    }

    pub fn positions(&self) -> &Value {
        &self.positions
    }

    pub fn builtin(source: &[u8]) -> Result<Self> {
        require(source.len() <= BUNDLED_JSON_LIMIT, PACKAGE)?;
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
        let manifest = v["manifest"].clone();
        declared_files(&manifest, files.len())?;
        let mut seen = BTreeSet::new();
        for (name, bytes) in &files {
            member(&manifest, name, bytes.len() as u64)?;
            require(
                seen.insert(name.to_ascii_lowercase())
                    && manifest["files"][name]["sha256"] == digest(bytes),
                PACKAGE,
            )?;
        }
        let operations = admit(&manifest, &files)?;
        let mut hash = None;
        let store = Store::new(Cursor::new(source.to_vec()), None, false, &mut hash)?;
        Ok(Self {
            manifest,
            configuration_index: Default::default(),
            digest: hash.ok_or(PACKAGE)?,
            files,
            operations,
            store,
            display: json!({}),
            positions: json!({}),
            appearance_bytes: 0,
        })
    }

    pub fn len(&self) -> u64 {
        self.store.length
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn read_at(&self, offset: u64, length: usize) -> Result<Vec<u8>> {
        self.store.read_at(offset, length)
    }

    pub fn copy_to(&self, target: &mut impl Write) -> Result<()> {
        let mut position = 0;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        while position < self.len() {
            let count = (self.len() - position).min(1 << 20) as usize;
            let window = self.read_at(position, count)?;
            hash.update(&window);
            target.write_all(&window)?;
            position += count as u64;
        }
        require(attachments::hex_digest(hash) == self.digest, CHANGED)
    }

    pub(in crate::workspace::catalog) fn set_cache_dir(&self, path: &Path) {
        self.store.set_cache_dir(path)
    }

    pub fn resource_size(&self, path: &str) -> Result<u64> {
        self.manifest["files"][path]["size"].as_u64().ok_or(PACKAGE)
    }

    pub fn resource_digest(&self, path: &str) -> Result<String> {
        Ok(self.manifest["files"][path]["sha256"]
            .as_str()
            .ok_or(PACKAGE)?
            .to_owned())
    }

    pub fn resource_range(&self, path: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        if let Some(bytes) = self.files.get(path) {
            let start = usize::try_from(offset).map_err(|_| PACKAGE)?;
            let end = start.checked_add(length).ok_or(PACKAGE)?;
            require(
                length <= 1 << 20
                    && end <= bytes.len()
                    && digest(bytes) == self.resource_digest(path)?,
                CHANGED,
            )?;
            return Ok(bytes[start..end].to_vec());
        }
        self.store
            .range(path, &self.resource_digest(path)?, offset, length)
    }

    pub fn resource(&self, path: &str) -> Result<Vec<u8>> {
        let size = self.resource_size(path)?;
        require(size <= 16 << 20, LARGE)?;
        let mut result = Vec::with_capacity(size as usize);
        while (result.len() as u64) < size {
            let offset = result.len() as u64;
            result.extend_from_slice(&self.resource_range(
                path,
                offset,
                (size - offset).min(1 << 20) as usize,
            )?);
        }
        Ok(result)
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
