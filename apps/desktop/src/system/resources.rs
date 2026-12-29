use super::*;
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Value) {
        let directory = tempfile::tempdir().unwrap();
        let root = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(directory.path())
            .unwrap();
        let grant = json!({"path":directory.path(),"authorizationId":"a","options":{"identity":identity(&root).unwrap()}});
        (
            directory,
            json!({"grant":grant,"parentEntryKey":"","limit":20,"offset":0}),
        )
    }
    #[test]
    fn grants_pin_names_and_reject_replacements() {
        let (dir, mut input) = fixture();
        let entries = Directory::default();
        let list = |v: &Value| entries.execute("one", "system.resources.list", v, &|| true);
        for bad in [
            "../escape",
            "sub/..",
            "C:",
            "NUL.txt",
            "Lpt1",
            "COM².txt",
            "a.",
            "abc ",
            "a\\b",
            "CONOUT$",
            &"a".repeat(256),
        ] {
            assert!(!name_valid(bad));
        }
        let target = dir.path().join("demo.txt");
        std::fs::write(&target, "hello").unwrap();
        std::fs::write(dir.path().join("hide.LnK"), "test").unwrap();
        std::fs::write(dir.path().join("hide.Url"), "test").unwrap();
        let parent = dir.path().join("sub");
        std::fs::create_dir(&parent).unwrap();
        input["grant"]["options"]["hideWindowsShortcutFiles"] = json!(true);
        let page = list(&input).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
        assert_eq!(page["items"][0]["kind"], "directory");
        for op in [
            "system.resources.icon",
            "system.resources.menu",
            "system.resources.open",
        ] {
            input["entryKey"] = json!("hide.LnK");
            assert_eq!(entries.execute("one", op, &input, &|| true), Err(DENIED));
        }
        input["entryKey"] = json!("demo.txt");
        assert_eq!(
            entries.execute("other", "system.resources.icon", &input, &|| true),
            Err(CHANGED)
        );
        std::fs::rename(&target, dir.path().join("prior")).unwrap();
        std::fs::write(&target, "changed").unwrap();
        assert_eq!(
            entries.execute("one", "system.resources.icon", &input, &|| true),
            Err(CHANGED)
        );
        input["grant"]["authorizationId"] = json!("b");
        input["offset"] = json!(1);
        assert_eq!(list(&input), Err(CHANGED));
        input["offset"] = json!(0);
        input["grant"]["options"]["identity"] = json!("replaced");
        assert_eq!(list(&input), Err(CHANGED));
    }
    #[test]
    fn reparse_points_are_not_descendants() {
        let (dir, input) = fixture();
        let link = dir.path().join("junction");
        let outside = tempfile::tempdir().unwrap();
        std::os::windows::fs::symlink_dir(outside.path(), &link).unwrap();
        let result = Chain::pin(&input["grant"], "junction");
        std::fs::remove_dir(&link).unwrap();
        assert!(result.is_err());
    }
    #[test]
    fn paged_snapshot_progress_cancel_order_and_invalidation() {
        let (dir, mut input) = fixture();
        let entries = Directory::default();
        let list = |v: &Value| entries.execute("one", "system.resources.list", v, &|| true);
        for i in 0..22 {
            File::create(dir.path().join(format!("{i:03}{}", "字".repeat(63)))).unwrap();
        }
        let first = list(&input).unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= 6144);
        let count = first["items"].as_array().unwrap().len();
        assert!(count < 20 && count > 0);
        assert_eq!(first["nextOffset"], count);
        for i in (0..4105).rev() {
            File::create(dir.path().join(format!("file{i}.txt"))).unwrap();
        }
        std::fs::create_dir(dir.path().join("file-directory")).unwrap();
        input["sort"] = json!("name");
        input["query"] = json!("FILE");
        let partial = list(&input).unwrap();
        assert_eq!(partial["items"], json!([]));
        assert!(partial["scanned"].as_u64().unwrap() > 0);
        input["snapshot"] = partial["snapshot"].clone();
        input["cancel"] = json!(true);
        list(&input).unwrap();
        input.as_object_mut().unwrap().remove("cancel");
        assert_eq!(list(&input), Err(CHANGED));
        input.as_object_mut().unwrap().remove("snapshot");
        let mut progress = 0;
        let mut pages = 0;
        let mut expected = 0;
        let mut snapshot = Value::Null;
        loop {
            let page = list(&input).unwrap();
            if snapshot.is_null() {
                snapshot = page["snapshot"].clone();
            }
            assert_eq!(snapshot, page["snapshot"]);
            input["snapshot"] = snapshot.clone();
            if let Some(scanned) = page["scanned"].as_u64() {
                assert!(scanned > progress && page["items"] == json!([]));
                progress = scanned;
                continue;
            }
            pages += 1;
            for row in page["items"].as_array().unwrap() {
                let title = if expected == 0 {
                    "file-directory".to_owned()
                } else {
                    format!("file{}.txt", expected - 1)
                };
                assert_eq!(row["displayName"], title);
                expected += 1;
            }
            if page["nextOffset"].is_null() {
                input["offset"] = page["previousOffset"].clone();
                assert_eq!(
                    list(&input).unwrap()["nextOffset"],
                    expected - page["items"].as_array().unwrap().len()
                );
                break;
            }
            input["offset"] = page["nextOffset"].clone();
        }
        assert_eq!(expected, 4106);
        assert!((4128 - 128..4128).contains(&progress));
        assert_eq!(
            entries
                .listings
                .lock()
                .unwrap()
                .values()
                .next()
                .unwrap()
                .scanned,
            4128
        );
        File::create(dir.path().join("file-new.txt")).unwrap();
        assert_eq!(list(&input), Err(CHANGED));
        eprintln!(
            "F1_DIRECTORY scanned=4128 accepted={expected} pages={pages} progress={progress} cancelled=true changed=true reverse=true"
        );
    }
}
use std::{
    fs::File,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Prefix},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Storage::FileSystem::*,
        System::IO::IO_STATUS_BLOCK,
    },
};

const CHANGED: Error = Error("external_change");
const LARGE: Error = Error("body_too_large");
#[derive(Default)]
pub(super) struct Directory {
    listings: Mutex<BTreeMap<(String, String, String), Listing>>,
}
struct Listing {
    parent: String,
    modified: u64,
    pending: Option<std::fs::ReadDir>,
    scanned: u64,
    index: snapshot::Snapshot,
}
fn identity(file: &File) -> Result<String> {
    let meta = file.metadata()?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(meta.is_file() || meta.is_dir())
    {
        return Err(DENIED);
    }
    let mut info = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(DENIED);
    }
    Ok(format!(
        "{:016x}:{:032x}:{:016x}",
        info.VolumeSerialNumber,
        u128::from_be_bytes(info.FileId.Identifier),
        meta.creation_time()
    ))
}
fn name_valid(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.trim() == name
        && !name.ends_with('.')
        && name.encode_utf16().count() <= 255
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !matches!(
            base.as_str(),
            "CON" | "CONIN$" | "CONOUT$" | "PRN" | "AUX" | "NUL"
        )
        && !((base.starts_with("COM") || base.starts_with("LPT"))
            && base.chars().count() == 4
            && base.ends_with(|c| "0123456789¹²³".contains(c)))
}
fn child(parent: &File, name: &str, mutable: bool) -> Result<File> {
    if !name_valid(name) {
        return Err(DENIED);
    }
    let mut encoded = name.encode_utf16().collect::<Vec<_>>();
    let length = (encoded.len() * 2) as u16;
    let mut text = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: encoded.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut text,
        Attributes: OBJ_DONT_REPARSE | OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut status = IO_STATUS_BLOCK::default();
    let mut raw = std::ptr::null_mut();
    let sharing = FILE_SHARE_READ | FILE_SHARE_WRITE | if mutable { FILE_SHARE_DELETE } else { 0 };
    let code = unsafe {
        NtCreateFile(
            &mut raw,
            FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut status,
            std::ptr::null(),
            0,
            sharing,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            std::ptr::null(),
            0,
        )
    };
    if code < 0 {
        return Err(DENIED);
    }
    let file = unsafe { File::from_raw_handle(raw) };
    identity(&file)?;
    Ok(file)
}
struct Chain {
    path: PathBuf,
    handles: Vec<File>,
}
impl Chain {
    fn last(&self) -> &File {
        self.handles.last().unwrap()
    }
    fn descend(&mut self, name: &str) -> Result<()> {
        let file = child(self.last(), name, false)?;
        if !file.metadata()?.is_dir() {
            return Err(DENIED);
        }
        self.path.push(name);
        self.handles.push(file);
        Ok(())
    }
    fn root(path: &Path) -> Result<Self> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(DENIED);
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
            return Err(DENIED);
        }
        let root = path.ancestors().last().ok_or(DENIED)?.to_path_buf();
        let volume = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&root)?;
        let mut chain = Self {
            path: root,
            handles: vec![volume],
        };
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(DENIED);
            };
            chain.descend(name.to_str().ok_or(DENIED)?)?;
        }
        if chain.path.as_os_str() != path.as_os_str() {
            return Err(DENIED);
        }
        Ok(chain)
    }
    fn pin(grant: &Value, parent: &str) -> Result<Self> {
        let mut chain = Self::root(Path::new(grant["path"].as_str().ok_or(DENIED)?))?;
        if grant["options"]["identity"] != identity(chain.last())? {
            return Err(CHANGED);
        }
        if !parent.is_empty() {
            for part in parent.split('/') {
                if !allowed(grant, part, true) {
                    return Err(DENIED);
                }
                chain.descend(part)?;
            }
        }
        Ok(chain)
    }
}
pub(super) fn program<T>(
    path: &Path,
    expected: Option<&Value>,
    dispatch: impl FnOnce(Value, &Path) -> Result<T>,
) -> Result<T> {
    let directory = Chain::root(path.parent().ok_or(INVALID)?)?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(INVALID)?;
    if !name_valid(name)
        || !matches!(
            path.extension()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "exe" | "com" | "lnk" | "bat" | "cmd" | "appref-ms"
        )
    {
        return Err(INVALID);
    }
    let target = child(directory.last(), name, false)?;
    if !target.metadata()?.is_file() {
        return Err(DENIED);
    }
    let record =
        json!({"path":path,"parent":identity(directory.last())?,"target":identity(&target)?});
    if expected.is_some_and(|original| *original != record) {
        return Err(CHANGED);
    }
    dispatch(record, path)
}
fn allowed(grant: &Value, name: &str, directory: bool) -> bool {
    let options = &grant["options"];
    let ext = Path::new(name)
        .extension()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    name_valid(name)
        && !(options["hideWindowsShortcutFiles"] == true && matches!(ext.as_str(), "lnk" | "url"))
        && (options["launchableOnly"] != true
            || !directory
                && matches!(
                    ext.as_str(),
                    "exe" | "com" | "lnk" | "url" | "appref-ms" | "bat" | "cmd"
                ))
}
impl Listing {
    fn new(chain: &Chain, input: &Value) -> Result<Self> {
        Ok(Self {
            parent: identity(chain.last())?,
            modified: chain.last().metadata()?.last_write_time(),
            pending: Some(std::fs::read_dir(&chain.path)?),
            scanned: 0,
            index: snapshot::Snapshot::new(input)?,
        })
    }
    fn verify(&self, chain: &Chain) -> Result<()> {
        if self.parent != identity(chain.last())?
            || self.modified != chain.last().metadata()?.last_write_time()
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    fn read(
        &mut self,
        chain: &Chain,
        input: &Value,
        parent: &str,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        self.verify(chain)?;
        let offset = input["offset"].as_u64().ok_or(INVALID)?;
        let grant = &input["grant"];
        if let Some(entries) = &mut self.pending {
            if offset != 0 {
                return Err(INVALID);
            }
            let began = std::time::Instant::now();
            for _ in 0..128 {
                if !current() {
                    return Err(DENIED);
                }
                let Some(item) = entries.next() else {
                    self.pending = None;
                    break;
                };
                self.scanned += 1;
                let item = item?;
                let Ok(name) = item.file_name().into_string() else {
                    continue;
                };
                if !name_valid(&name)
                    || item.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                {
                    continue;
                }
                let key = if parent.is_empty() {
                    name.clone()
                } else {
                    format!("{parent}/{name}")
                };
                if key.encode_utf16().count() > 1024 {
                    continue;
                }
                let file = child(chain.last(), &name, false)?;
                let meta = file.metadata()?;
                if !allowed(grant, &name, meta.is_dir()) {
                    continue;
                }
                let mut row = json!({"entryKey":key,"displayName":name,"kind":"directory"});
                if meta.is_file() {
                    if meta.len() > 9007199254740991 {
                        return Err(LARGE);
                    }
                    row["kind"] = json!("file");
                    row["size"] = json!(meta.len());
                }
                self.index.insert(&key, &row, identity(&file)?.as_bytes())?;
                if began.elapsed() > std::time::Duration::from_millis(12) {
                    break;
                }
            }
            self.verify(chain)?;
            if self.pending.is_some() {
                return Ok(
                    json!({"items":[],"nextOffset":null,"snapshot":self.index.id,"scanned":self.scanned}),
                );
            }
        }
        self.index.page(offset)
    }
}
impl Directory {
    pub(super) fn forget(&self, state: &str) {
        self.listings
            .lock()
            .unwrap()
            .retain(|(_, id, _), _| id != state);
    }
    pub(super) fn execute(
        &self,
        installation: &str,
        op: &str,
        input: &Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let grant = &input["grant"];
        let state = grant["authorizationId"].as_str().ok_or(DENIED)?;
        let listing_request = op == "system.resources.list";
        let (parent, name) = if listing_request {
            (input["parentEntryKey"].as_str().ok_or(INVALID)?, "")
        } else {
            let key = input["entryKey"].as_str().ok_or(INVALID)?;
            key.rsplit_once('/').unwrap_or(("", key))
        };
        let chain = Chain::pin(grant, parent)?;
        let key = (installation.to_owned(), state.to_owned(), parent.to_owned());
        if listing_request {
            let mut lists = self.listings.lock().unwrap();
            if input.get("snapshot").is_none() && input["offset"] == 0 {
                if input["cancel"] == true {
                    return Err(INVALID);
                }
                let listing = Listing::new(&chain, input)?;
                lists.insert(key.clone(), listing);
                if lists.len() > 48 {
                    let oldest = lists
                        .iter()
                        .min_by_key(|(_, list)| list.index.id)
                        .unwrap()
                        .0
                        .clone();
                    lists.remove(&oldest);
                }
            } else {
                lists.get(&key).ok_or(CHANGED)?.index.check(input)?;
            }
            if input["cancel"] == true {
                lists.remove(&key);
                return Ok(json!({"items":[],"nextOffset":null}));
            }
            let result = lists
                .get_mut(&key)
                .ok_or(CHANGED)?
                .read(&chain, input, parent, current);
            if result.is_err() {
                lists.remove(&key);
            }
            return result;
        }
        let mutable = op == "system.resources.menu";
        let file = child(chain.last(), name, mutable)?;
        if !allowed(grant, name, file.metadata()?.is_dir()) {
            return Err(DENIED);
        }
        let expected = identity(&file)?;
        {
            let guard = self.listings.lock().unwrap();
            let list = guard.get(&key).ok_or(CHANGED)?;
            list.verify(&chain)?;
            if list.pending.is_some()
                || list
                    .index
                    .proof(input["entryKey"].as_str().ok_or(INVALID)?)?
                    != expected.as_bytes()
            {
                return Err(CHANGED);
            }
        }
        let path = chain.path.join(name);
        let verify = || {
            current()
                && child(chain.last(), name, mutable)
                    .and_then(|now| identity(&now))
                    .is_ok_and(|id| id == expected)
        };
        if !verify() {
            return Err(CHANGED);
        }
        match op {
            "system.resources.icon" => {
                icon(&path, input["pixelSize"].as_i64().ok_or(INVALID)? as i32)
            }
            "system.resources.open" => {
                launch(path.as_os_str())?;
                Ok(Value::Null)
            }
            "system.resources.menu" => context_menu(&path, &verify).map_err(|_| UNAVAILABLE),
            _ => Err(UNAVAILABLE),
        }
    }
}
