use base64::{Engine, engine::general_purpose::STANDARD};
use reeflat_core::workspace::{Error, Result, catalog::Platform};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::Gdi::*,
        System::Ole::{OleInitialize, OleUninitialize},
        UI::{Controls::Dialogs::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCSTR, w},
};
mod interaction;
mod resources;
pub use interaction::cancel_interaction;
pub const CAPABILITIES: &[&str] = &[
    "system.resources.read",
    "system.resources.open",
    "system.resources.context-menu",
    "system.desktop.list",
    "system.desktop.icon",
    "system.desktop.open",
    "system.desktop.menu",
    "system.resources.select",
    "system.programs.select",
    "system.programs.icon",
    "system.programs.open",
    "system.programs.menu",
    "system.files.open",
    "system.files.open-outcome",
    "system.launch.outcome",
    "system.applications.list",
    "system.applications.icon",
    "system.applications.open",
    "system.links.open",
];
const DENIED: Error = Error("forbidden");
const INVALID: Error = Error("invalid_argument");
const UNAVAILABLE: Error = Error("capability_unavailable");
#[derive(Default)]
pub struct Windows {
    entries: resources::Directory,
    targets: Mutex<BTreeMap<(String, String, String), PathBuf>>,
}
pub(crate) fn launch(path: &std::ffi::OsStr) -> Result<()> {
    let target = HSTRING::from(path);
    let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        return Err(UNAVAILABLE);
    }
    Ok(())
}
fn pick() -> Option<PathBuf> {
    let mut file = [0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        return None;
    }
    Some(PathBuf::from(
        String::from_utf16(&file[..file.iter().position(|c| *c == 0)?]).ok()?,
    ))
}
fn context_menu(path: &Path, current: &dyn Fn() -> bool) -> windows::core::Result<Value> {
    unsafe {
        OleInitialize(None)?;
        let result = (|| {
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            let actions: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
            let menu = CreatePopupMenu()?;
            let result = (|| {
                actions
                    .QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL)
                    .ok()?;
                let mut point = POINT::default();
                GetCursorPos(&mut point)?;
                let window = interaction::owner()?;
                let command = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    None,
                    window.0,
                    None,
                )
                .0;
                if command > 0 {
                    if !current() {
                        return Err(windows::core::Error::from(
                            windows::Win32::Foundation::E_ACCESSDENIED,
                        ));
                    }
                    actions.InvokeCommand(&CMINVOKECOMMANDINFO {
                        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                        hwnd: window.0,
                        lpVerb: PCSTR((command - 1) as usize as *const u8),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    })?;
                }
                Ok(json!({"cancelled":command==0}))
            })();
            DestroyMenu(menu)?;
            result
        })();
        OleUninitialize();
        result
    }
}
fn icon(path: &Path, size: i32) -> Result<Value> {
    if !(16..=256).contains(&size) {
        return Err(INVALID);
    }
    let mut info = SHFILEINFOW::default();
    let mut buffer = vec![0u8; (size * size * 4) as usize];
    unsafe {
        if SHGetFileInfoW(
            &HSTRING::from(path.as_os_str()),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON,
        ) == 0
        {
            return Err(UNAVAILABLE);
        }
        let result = (|| {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(UNAVAILABLE);
            }
            let mut pixels = std::ptr::null_mut();
            let header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size,
                    biHeight: -size,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let bitmap = CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut pixels, None, 0);
            let result = if let Ok(bitmap) = bitmap {
                let old = SelectObject(dc, bitmap.into());
                let drawn = DrawIconEx(dc, 0, 0, info.hIcon, size, size, 0, None, DI_NORMAL);
                if drawn.is_ok() {
                    let _ = GdiFlush();
                    std::ptr::copy_nonoverlapping(
                        pixels.cast::<u8>(),
                        buffer.as_mut_ptr(),
                        buffer.len(),
                    )
                }
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
                drawn.map_err(|_| UNAVAILABLE)
            } else {
                Err(UNAVAILABLE)
            };
            let _ = DeleteDC(dc);
            result
        })();
        let _ = DestroyIcon(info.hIcon);
        result?;
    }
    for pixel in buffer.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2)
    }
    let mut out = std::io::Cursor::new(vec![]);
    image::write_buffer_with_format(
        &mut out,
        &buffer,
        size as u32,
        size as u32,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|_| UNAVAILABLE)?;
    Ok(json!({"pngBase64":STANDARD.encode(out.into_inner())}))
}
impl Platform for Windows {
    fn forget_directory(&self, state: &str) {
        self.entries.forget(state);
    }
    fn supports(&self, op: &str) -> bool {
        matches!(
            op,
            "system.resources.list" | "system.resources.icon" | "system.resources.menu"
        ) || !matches!(
            op,
            "system.resources.read" | "system.resources.context-menu"
        ) && CAPABILITIES.contains(&op)
    }
    fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
        crate::windows_host::choose_directory().map_err(|_| UNAVAILABLE)
    }
    fn open_file(&self, path: &Path, hash: &str, size: usize) -> Result<()> {
        let file = std::fs::File::open(path)?;
        if file.metadata()?.len() != size as u64
            || reeflat_contract::sha256(file).map_err(|_| DENIED)? != hash
        {
            return Err(DENIED);
        }
        launch(path.as_os_str())
    }
    fn notify(&self, payload: &Value) -> Result<String> {
        crate::windows_host::reminder(payload)
    }
    fn interact(
        &self,
        installation: &str,
        op: &str,
        input: &Value,
        current: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value> {
        interaction::watch(current, |valid| {
            if op == "system.resources.select" {
                return self
                    .select(
                        input["plugin"].as_str().ok_or(INVALID)?,
                        input["slot"].as_str().ok_or(INVALID)?,
                    )
                    .map(|p| json!(p));
            }
            self.execute(installation, op, input, valid)
        })
    }
    fn dispatch(&self, installation: &str, op: &str, v: &Value) -> Result<Value> {
        self.execute(installation, op, v, &|| true)
    }
}
impl Windows {
    fn execute(
        &self,
        installation: &str,
        op: &str,
        v: &Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        if op.starts_with("system.resources.") {
            return self.entries.execute(installation, op, v, current);
        }
        if op == "system.links.open" {
            launch(v["uri"].as_str().ok_or(INVALID)?.as_ref())?;
            return Ok(Value::Null);
        }
        let group = op.split('.').nth(1).ok_or(INVALID)?;
        let field = match group {
            "programs" => "targetId",
            "desktop" => "entryKey",
            "applications" => "applicationKey",
            _ => return Err(UNAVAILABLE),
        };
        let key = |id: &str| (installation.to_string(), group.to_string(), id.to_string());
        if op == "system.programs.select" {
            let Some(path) = pick() else {
                return Ok(json!({"items":[],"cancelled":true}));
            };
            if !matches!(
                path.extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
                    .as_str(),
                "exe" | "com" | "lnk" | "appref-ms" | "bat" | "cmd"
            ) {
                return Err(INVALID);
            }
            let id = reeflat_contract::ordered_id().map_err(|_| UNAVAILABLE)?;
            let name = path
                .file_stem()
                .ok_or(INVALID)?
                .to_string_lossy()
                .into_owned();
            self.targets.lock().unwrap().insert(key(&id), path);
            return Ok(json!({"items":[{"targetId":id,"displayName":name}],"cancelled":false}));
        }
        if op.ends_with(".list") {
            let query = v["query"].as_str().unwrap_or_default().to_lowercase();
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
            let desktop = group == "desktop";
            let roots = if desktop {
                ["USERPROFILE", "PUBLIC"]
            } else {
                ["APPDATA", "PROGRAMDATA"]
            };
            let mut pending = roots
                .iter()
                .filter_map(std::env::var_os)
                .map(|p| {
                    PathBuf::from(p).join(if desktop {
                        "Desktop"
                    } else {
                        "Microsoft/Windows/Start Menu/Programs"
                    })
                })
                .collect::<Vec<_>>();
            let mut entries = vec![];
            while let Some(dir) = pending.pop() {
                let Ok(children) = dir.read_dir() else {
                    continue;
                };
                for child in children.flatten() {
                    use std::os::windows::fs::MetadataExt;
                    let meta = child.metadata()?;
                    if meta.file_attributes() & 0x406 != 0 {
                        continue;
                    }
                    let path = child.path();
                    if !desktop && meta.is_dir() {
                        pending.push(path);
                        continue;
                    }
                    if !desktop
                        && !path
                            .extension()
                            .is_some_and(|v| v.eq_ignore_ascii_case("lnk"))
                    {
                        continue;
                    }
                    let name = child.file_name().to_string_lossy().into_owned();
                    if !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    entries.push((!meta.is_dir(), name, path));
                    if entries.len() > 4096 {
                        return Err(Error("body_too_large"));
                    }
                }
            }
            entries.sort();
            let mut items = vec![];
            let mut targets = self.targets.lock().unwrap();
            for (file, name, path) in
                entries
                    .iter()
                    .skip(offset)
                    .take(if limit == 0 { 20 } else { limit })
            {
                let id = reeflat_contract::sha256(path.to_string_lossy().as_bytes())
                    .map_err(|_| INVALID)?;
                let mut row = json!({(field):id,"displayName":name});
                if desktop {
                    row["kind"] = json!(if *file { "file" } else { "directory" })
                }
                items.push(row);
                if json!(items).to_string().len() > 6144 {
                    items.pop();
                    break;
                }
                targets.insert(key(&id), path.clone());
            }
            let next = offset + items.len();
            return Ok(json!({"items":items,"nextOffset":(next<entries.len()).then_some(next)}));
        }
        let path = self
            .targets
            .lock()
            .unwrap()
            .get(&key(v[field].as_str().ok_or(INVALID)?))
            .cloned()
            .ok_or(DENIED)?;
        if op.ends_with(".icon") {
            return icon(
                &path,
                v["pixelSize"]
                    .as_i64()
                    .unwrap_or(32)
                    .try_into()
                    .map_err(|_| INVALID)?,
            );
        }
        if op.ends_with(".menu") {
            return context_menu(&path, current).map_err(|_| UNAVAILABLE);
        }
        if op.ends_with(".open") {
            launch(path.as_os_str())?;
            return Ok(Value::Null);
        }
        Err(UNAVAILABLE)
    }
}
