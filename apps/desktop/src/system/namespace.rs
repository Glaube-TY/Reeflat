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
fn entries(desktop: bool) -> Result<Vec<Entry>> {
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
        let mut rows = Vec::new();
        let Some(enumerator) = enumerator else {
            return Ok(rows);
        };
        let mut keys = std::collections::BTreeSet::new();
        for _ in 0..=4096 {
            let mut raw = [std::ptr::null_mut()];
            let mut count = 0;
            let status = enumerator.Next(&mut raw, Some(&mut count));
            let child = Identifier(raw[0]);
            status.ok().map_err(|_| UNAVAILABLE)?;
            if count == 0 {
                return Ok(rows);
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
            if keys.insert(key.clone()) {
                rows.push(Entry {
                    key,
                    title,
                    kind,
                    pidl,
                });
            }
        }
        Err(Error("body_too_large"))
    }
}
pub(super) fn size(v: &Value) -> Result<i32> {
    match v.get("pixelSize").map_or(Some(32), Value::as_i64) {
        Some(n @ (16 | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256)) => Ok(n as i32),
        _ => Err(INVALID),
    }
}
fn list(mut rows: Vec<Entry>, desktop: bool, field: &str, v: &Value) -> Result<Value> {
    let query = v
        .get("query")
        .map_or(Some(""), Value::as_str)
        .ok_or(INVALID)?;
    let offset = v
        .get("offset")
        .map_or(Some(0), Value::as_u64)
        .ok_or(INVALID)? as usize;
    let limit = v
        .get("limit")
        .map_or(Some(20), Value::as_u64)
        .ok_or(INVALID)? as usize;
    if offset > 4096 || limit > 20 || query.len() > 512 {
        return Err(INVALID);
    }
    let query = query.to_lowercase();
    rows.retain(|row| row.title.to_lowercase().contains(&query));
    rows.sort_by_cached_key(|row| {
        (
            match row.kind {
                "system" => 0,
                "directory" => 1,
                _ => 2,
            },
            row.title.to_lowercase(),
            row.key.clone(),
        )
    });
    let mut page = json!({"items":[],"nextOffset":null});
    for row in rows
        .iter()
        .skip(offset)
        .take(if limit == 0 { 20 } else { limit })
    {
        let mut entry = json!({(field):row.key,"displayName":row.title});
        if desktop {
            entry["kind"] = json!(row.kind);
        }
        let mut next = page.clone();
        let items = next["items"].as_array_mut().unwrap();
        items.push(entry);
        let end = offset + items.len();
        next["nextOffset"] = json!((end < rows.len()).then_some(end));
        if serde_json::to_vec(&next).map_err(|_| INVALID)?.len() > 6144 {
            break;
        }
        page = next;
    }
    Ok(page)
}
pub(super) fn execute(op: &str, v: &Value, current: &dyn Fn() -> bool) -> Result<Value> {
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
        let rows = entries(desktop)?;
        if op.ends_with(".list") {
            return list(rows, desktop, field, v);
        }
        let item = rows
            .into_iter()
            .find(|row| v[field] == row.key)
            .ok_or(DENIED)?;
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
                current()
                    && entries(true).is_ok_and(|rows| rows.iter().any(|row| row.key == item.key))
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
#[test]
fn shell_lists_consistent_private_entries() {
    for (prefix, field) in [("desktop", "entryKey"), ("applications", "applicationKey")] {
        let request =
            |action: &str, v: Value| execute(&format!("system.{prefix}.{action}"), &v, &|| true);
        let page = request("list", json!({"limit":20})).unwrap();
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
