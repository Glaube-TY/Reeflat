use super::*;
use windows::{
    Win32::{System::Com::CoTaskMemFree, UI::Shell::Common::ITEMIDLIST},
    core::PCWSTR,
};

struct Identifier(*mut ITEMIDLIST);
impl Drop for Identifier {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}
impl Identifier {
    fn name(&self, format: SIGDN) -> Option<String> {
        unsafe {
            let text = SHGetNameFromIDList(self.0, format).ok()?;
            let result = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast()));
            result.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        }
    }
}
struct Entry {
    key: String,
    title: String,
    kind: &'static str,
    pidl: Identifier,
}
fn key(name: &str, kind: &str) -> Option<String> {
    if kind == "system"
        && name.starts_with("::{")
        && name.ends_with('}')
        && !name.contains(['/', '\\'])
    {
        return Some(name.into());
    }
    let suffix = if kind == "file" {
        let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
        if !matches!(
            ext.as_str(),
            "exe" | "com" | "lnk" | "url" | "appref-ms" | "bat" | "cmd"
        ) {
            return None;
        }
        format!(".{ext}")
    } else {
        String::new()
    };
    let hash = reeflat_contract::sha256(name.as_bytes()).ok()?;
    Some(format!("{hash}{suffix}"))
}
fn enumerate(desktop: bool, mut visit: impl FnMut(Entry) -> Result<bool>) -> Result<()> {
    unsafe {
        let desktop_folder = SHGetDesktopFolder().map_err(|_| UNAVAILABLE)?;
        let base = if desktop {
            None
        } else {
            Some(Identifier(
                SHGetKnownFolderIDList(&FOLDERID_AppsFolder, 0, None).map_err(|_| UNAVAILABLE)?,
            ))
        };
        let folder: IShellFolder = if let Some(base) = &base {
            SHBindToObject(&desktop_folder, base.0, None).map_err(|_| UNAVAILABLE)?
        } else {
            desktop_folder
        };
        let mut enumerator = None;
        folder
            .EnumObjects(Default::default(), 0x60, &mut enumerator)
            .ok()
            .map_err(|_| UNAVAILABLE)?;
        let Some(enumerator) = enumerator else {
            return Ok(());
        };
        loop {
            let mut raw = [std::ptr::null_mut()];
            let mut count = 0;
            let status = enumerator.Next(&mut raw, Some(&mut count));
            let child = Identifier(raw[0]);
            status.ok().map_err(|_| UNAVAILABLE)?;
            if count == 0 {
                return Ok(());
            }
            if count != 1 || child.0.is_null() {
                return Err(UNAVAILABLE);
            }
            let mut mask = 0x60000000;
            let kind = if !desktop {
                "application"
            } else if folder.GetAttributesOf(&[child.0], &mut mask).is_err()
                || mask & 0x40000000 == 0
            {
                "system"
            } else if mask & 0x20000000 != 0 {
                "directory"
            } else {
                "file"
            };
            let pidl = if let Some(parent) = &base {
                Identifier(ILCombine(Some(parent.0), Some(child.0)))
            } else {
                child
            };
            if pidl.0.is_null() {
                return Err(UNAVAILABLE);
            }
            let Some(title) = pidl.name(SIGDN_NORMALDISPLAY) else {
                continue;
            };
            let Some(name) = pidl.name(SIGDN_DESKTOPABSOLUTEPARSING) else {
                continue;
            };
            if title.encode_utf16().count() > 512
                || name.encode_utf16().count() > 2048
                || Path::new(&title).is_absolute()
            {
                continue;
            }
            let Some(key) = key(&name, kind) else {
                continue;
            };
            if !visit(Entry {
                key,
                title,
                kind,
                pidl,
            })? {
                return Ok(());
            }
        }
    }
}
pub(super) fn size(v: &Value) -> Result<i32> {
    match v.get("pixelSize").map_or(Some(32), Value::as_i64) {
        Some(n @ (16 | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256)) => Ok(n as i32),
        _ => Err(INVALID),
    }
}
#[derive(Default)]
pub(super) struct Shell {
    indexes: Mutex<BTreeMap<(String, bool, u64), snapshot::Snapshot>>,
    #[cfg(test)]
    builds: std::sync::atomic::AtomicUsize,
}

fn find(desktop: bool, key: &str) -> Result<Entry> {
    let mut result = None;
    enumerate(desktop, |item| {
        if item.key != key {
            return Ok(true);
        }
        result = Some(item);
        Ok(false)
    })?;
    result.ok_or(DENIED)
}

impl Shell {
    fn list(
        &self,
        installation: &str,
        desktop: bool,
        field: &str,
        v: &Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let key = |id| (installation.to_owned(), desktop, id);
        let offset = v
            .get("offset")
            .map_or(Some(0), Value::as_u64)
            .ok_or(INVALID)?;
        if offset == 0 && v.get("snapshot").is_none() {
            let index = snapshot::Snapshot::new(v)?;
            #[cfg(test)]
            self.builds
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            enumerate(desktop, |row| {
                if !current() {
                    return Err(DENIED);
                }
                if v["exclude"]
                    .as_array()
                    .is_some_and(|keys| keys.iter().any(|id| *id == row.key))
                    || v["kinds"]
                        .as_array()
                        .is_some_and(|kinds| !kinds.iter().any(|kind| *kind == row.kind))
                {
                    return Ok(true);
                }
                let mut entry = json!({(field):row.key,"displayName":row.title});
                if desktop {
                    entry["kind"] = json!(row.kind);
                }
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        row.pidl.0.cast::<u8>(),
                        ILGetSize(Some(row.pidl.0)) as usize,
                    )
                };
                if bytes.len() < 2 {
                    return Err(UNAVAILABLE);
                }
                index.insert(&row.key, &entry, bytes)?;
                Ok(true)
            })?;
            let page = index.page(0)?;
            let mut indexes = self.indexes.lock().unwrap();
            indexes.insert(key(index.id), index);
            if indexes.len() > 16 {
                let oldest = indexes.keys().min_by_key(|key| key.2).unwrap().clone();
                indexes.remove(&oldest);
            }
            return Ok(page);
        }
        let indexes = self.indexes.lock().unwrap();
        let index = indexes
            .get(&key(v["snapshot"].as_u64().ok_or(INVALID)?))
            .ok_or(snapshot::CHANGED)?;
        index.check(v)?;
        index.page(offset)
    }
    pub(super) fn execute(
        &self,
        installation: &str,
        op: &str,
        v: &Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let desktop = op.starts_with("system.desktop.");
        if !desktop && !op.starts_with("system.applications.") {
            return Err(UNAVAILABLE);
        }
        let field = if desktop {
            "entryKey"
        } else {
            "applicationKey"
        };
        unsafe {
            OleInitialize(None).map_err(|_| UNAVAILABLE)?;
        }
        let result = (|| {
            if op.ends_with(".list") {
                return self.list(installation, desktop, field, v, current);
            }
            let id = v[field].as_str().ok_or(INVALID)?;
            if op.ends_with(".icon") {
                let cached = self
                    .indexes
                    .lock()
                    .unwrap()
                    .iter()
                    .rev()
                    .filter(|((owner, kind, _), _)| owner == installation && *kind == desktop)
                    .find_map(|(_, index)| index.proof(id).ok());
                if let Some(bytes) = cached {
                    if !current() {
                        return Err(DENIED);
                    }
                    return render_icon(
                        PCWSTR(bytes.as_ptr().cast()),
                        SHGFI_ICON | SHGFI_PIDL,
                        size(v)?,
                    );
                }
            }
            let item = find(desktop, id)?;
            if !current() {
                return Err(DENIED);
            }
            let pidl = item.pidl.0;
            if op.ends_with(".icon") {
                return render_icon(PCWSTR(pidl.cast()), SHGFI_ICON | SHGFI_PIDL, size(v)?);
            }
            if op == "system.desktop.menu" {
                let name = item.pidl.name(SIGDN_DESKTOPABSOLUTEPARSING).ok_or(DENIED)?;
                return context_menu(Path::new(&name), &|| {
                    current() && find(true, &item.key).is_ok()
                })
                .map_err(|_| UNAVAILABLE);
            }
            if op.ends_with(".open") {
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_IDLIST,
                    lpIDList: pidl.cast(),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                unsafe {
                    ShellExecuteExW(&mut info).map_err(|_| UNAVAILABLE)?;
                }
                return Ok(Value::Null);
            }
            Err(UNAVAILABLE)
        })();
        unsafe {
            OleUninitialize();
        }
        result
    }
}
#[test]
fn shell_lists_consistent_private_entries() {
    let shell = Shell::default();
    for (prefix, field) in [("desktop", "entryKey"), ("applications", "applicationKey")] {
        let request = |action: &str, v: Value| {
            shell.execute("test", &format!("system.{prefix}.{action}"), &v, &|| true)
        };
        let before = shell.builds.load(std::sync::atomic::Ordering::Relaxed);
        let mut page = request("list", json!({"limit":1})).unwrap();
        let mut pages = 1;
        if let Some(item) = page["items"].as_array().unwrap().first() {
            let _ = request("icon", json!({(field):item[field],"pixelSize":32}));
        }
        while let Some(offset) = page["nextOffset"].as_u64() {
            page = request(
                "list",
                json!({"limit":1,"snapshot":page["snapshot"],"offset":offset}),
            )
            .unwrap();
            pages += 1;
        }
        assert_eq!(
            shell.builds.load(std::sync::atomic::Ordering::Relaxed) - before,
            1
        );
        eprintln!("F1_SHELL namespace={prefix} pages={pages} builds=1");
        for row in page["items"].as_array().unwrap() {
            let value = row[field].as_str().unwrap();
            assert!(!value.contains(['/', '\\']));
            assert!(!Path::new(row["displayName"].as_str().unwrap()).is_absolute());
        }
        for action in ["icon", "open"] {
            assert!(request(action, json!({(field):"invalid"})).is_err());
        }
    }
}
#[test]
fn shell_keys_preserve_only_launchable_suffixes() {
    for file in [
        "start.Exe",
        "document.LNK",
        "website.url",
        "build.cmd",
        "start.appref-ms",
    ] {
        let opaque = key(file, "file").unwrap();
        assert!(opaque.ends_with(&file[file.find('.').unwrap()..].to_ascii_lowercase()));
        assert!(!opaque.contains(file));
    }
    assert!(key("note.txt", "file").is_none());
    assert!(key("::{test}", "system").is_some());
}
