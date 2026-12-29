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
mod namespace;
mod resources;
mod snapshot;
pub use interaction::cancel_interaction;
pub const CAPABILITIES: &[&str] = &[
    "system.resources.read",
    "system.resources.open",
    "system.resources.context-menu",
    "system.desktop.context-menu",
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
    "system.links.icon",
];
const DENIED: Error = Error("forbidden");
const INVALID: Error = Error("invalid_argument");
const UNAVAILABLE: Error = Error("capability_unavailable");
#[derive(Default)]
pub struct Windows {
    entries: resources::Directory,
    shell: namespace::Shell,
}
pub(crate) fn launch(path: &std::ffi::OsStr) -> Result<()> {
    let target = HSTRING::from(path);
    let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        return Err(UNAVAILABLE);
    }
    Ok(())
}
fn pick() -> Result<Value> {
    let mut file = vec![0u16; 65536];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        lpstrFilter: w!("Programs\0*.exe;*.com;*.lnk;*.appref-ms;*.bat;*.cmd\0"),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_PATHMUSTEXIST
            | OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_NODEREFERENCELINKS,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        return if unsafe { CommDlgExtendedError() }.0 == 0 {
            Ok(json!({"cancelled":true}))
        } else {
            Err(UNAVAILABLE)
        };
    }
    let mut parts = file
        .split(|c| *c == 0)
        .take_while(|s| !s.is_empty())
        .map(|s| String::from_utf16(s).map_err(|_| INVALID));
    let first = PathBuf::from(parts.next().ok_or(INVALID)??);
    let mut paths = Vec::new();
    for name in parts {
        let name = name?;
        if Path::new(&name).file_name() != Some(name.as_ref()) || paths.len() == 20 {
            return Err(INVALID);
        }
        paths.push(first.join(name));
    }
    if paths.is_empty() {
        paths.push(first);
    }
    let programs = paths
        .iter()
        .map(|path| resources::program(path, None, |record, _| Ok(record)))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"programs":programs,"cancelled":false}))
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
    let name = HSTRING::from(path.as_os_str());
    render_icon(windows::core::PCWSTR(name.as_ptr()), SHGFI_ICON, size)
}
fn render_icon(name: windows::core::PCWSTR, flags: SHGFI_FLAGS, size: i32) -> Result<Value> {
    if !(16..=256).contains(&size) {
        return Err(INVALID);
    }
    let mut info = SHFILEINFOW::default();
    let mut buffer = vec![0u8; (size * size * 4) as usize];
    unsafe {
        if SHGetFileInfoW(
            name,
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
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
    fn provider_proxy(&self, target: &str) -> Result<Option<String>> {
        Ok(reeflat_desktop::issuer::provider_proxy(target))
    }
    fn forget_directory(&self, state: &str) {
        self.entries.forget(state);
    }
    fn supports(&self, op: &str) -> bool {
        matches!(
            op,
            "system.resources.list" | "system.resources.icon" | "system.resources.menu"
        ) || !matches!(
            op,
            "system.resources.read"
                | "system.resources.context-menu"
                | "system.desktop.context-menu"
        ) && CAPABILITIES.contains(&op)
    }
    fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
        crate::windows_host::choose_directory().map_err(|_| UNAVAILABLE)
    }
    fn open_file(&self, path: &Path, hash: &str, size: u64) -> Result<()> {
        let file = std::fs::File::open(path)?;
        if file.metadata()?.len() != size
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
        if op == "system.programs.select" {
            return pick();
        }
        if op.starts_with("system.programs.") {
            let record = &v["program"];
            return resources::program(
                Path::new(record["path"].as_str().ok_or(DENIED)?),
                Some(record),
                |_, path| {
                    if !current() {
                        return Err(DENIED);
                    }
                    match op {
                        "system.programs.icon" => icon(path, namespace::size(v)?),
                        "system.programs.open" => launch(path.as_os_str()).map(|_| Value::Null),
                        "system.programs.menu" => context_menu(path, &|| {
                            current()
                                && resources::program(path, Some(record), |_, _| Ok(())).is_ok()
                        })
                        .map_err(|_| UNAVAILABLE),
                        _ => Err(UNAVAILABLE),
                    }
                },
            );
        }
        self.shell.execute(installation, op, v, current)
    }
}
