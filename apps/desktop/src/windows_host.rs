use nsh_platform_windows::{AppOptions, AppView, Bundle, set_ui_sets};
use reeflat_contract::broker::Context;
use reeflat_core::workspace::{
    Error, Generation, Intent, Root, WorkspaceIndex,
    catalog::{Host, Options},
};
use reeflat_desktop::issuer::{AccountHttp, WindowsCredentials};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc::sync_channel},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Ole::OleInitialize},
        UI::{
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const APP_CLASS: windows::core::PCWSTR = w!("ReeflatWorkbench");
const TRAY_EVENT: u32 = WM_APP + 1;
const DRAG_TITLE: u32 = WM_APP + 36;

struct Tray(NOTIFYICONDATAW);
static CLICK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
const OPEN_REMINDER: u32 = WM_APP + 12;
pub fn reminder(payload: &serde_json::Value) -> reeflat_core::workspace::Result<String> {
    use windows::Win32::UI::Shell::{NIF_INFO, NIM_MODIFY};
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(PRIMARY.load(Ordering::Acquire) as *mut _),
        uID: 1,
        uFlags: NIF_INFO,
        ..Default::default()
    };
    let title = if payload["showPreview"] == true {
        payload["title"]["zh"].as_str().unwrap_or("Reeflat")
    } else {
        "Reeflat"
    };
    for (out, ch) in icon
        .szInfoTitle
        .iter_mut()
        .take(63)
        .zip(title.encode_utf16())
    {
        *out = ch
    }
    for (out, ch) in icon.szInfo.iter_mut().zip("有 1 条到期提醒".encode_utf16()) {
        *out = ch
    }
    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) }.as_bool() {
        return Ok("unavailable".into());
    }
    *CLICK.lock().unwrap() = payload["token"].as_str().map(str::to_owned);
    Ok("accepted".into())
}

impl Tray {
    fn attach(parent: HWND) -> windows::core::Result<Self> {
        unsafe {
            let icon = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: parent,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE,
                uCallbackMessage: TRAY_EVENT,
                hIcon: LoadIconW(None, IDI_APPLICATION)?,
                ..Default::default()
            };
            Shell_NotifyIconW(NIM_ADD, &icon).ok()?;
            Ok(Self(icon))
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.0);
        }
    }
}

const SHOW: u32 = WM_APP + 2;
const HIDE: u32 = WM_APP + 3;
const EDIT: u32 = WM_APP + 4;
const RESIZE: u32 = WM_APP + 5;
const SETTINGS: u32 = WM_APP + 6;
const TASKBAR: u32 = WM_APP + 8;
const SAFE: u32 = WM_APP + 9;
const NORMAL: u32 = WM_APP + 10;
const ZOOM: u32 = WM_APP + 13;
const CHOOSE: u32 = WM_APP + 14;
const EXIT: u32 = WM_APP + 15;
const RETIRE_REPLY: u32 = WM_APP + 16;
const INSTALL: u32 = WM_APP + 17;
const INSTALL_RESULT: u32 = WM_APP + 18;
const RESTORED: u32 = WM_APP + 19;
mod retirement;
use retirement::{Destination, Retirement};
mod settings;
static EXPLORER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PRIMARY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn other_workbench() -> bool {
    unsafe {
        let mut after = None;
        while let Ok(parent) = FindWindowExW(None, after, APP_CLASS, None) {
            if parent.0 as usize != PRIMARY.load(Ordering::Acquire) {
                return true;
            }
            after = Some(parent);
        }
    }
    false
}

fn notify(message: u32) {
    let parent = HWND(PRIMARY.load(Ordering::Acquire) as *mut _);
    unsafe {
        let _ = PostMessageW(Some(parent), message, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn window(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let main = parent.0 as usize == PRIMARY.load(Ordering::Acquire);
    unsafe {
        match message {
            WM_CLOSE if main => notify(EXIT),
            WM_SIZE if main && wparam.0 == SIZE_RESTORED as usize => {
                notify(RESTORED);
                notify(RESIZE);
            }
            DRAG_TITLE if main => {
                let mut cursor = windows::Win32::Foundation::POINT::default();
                if GetCursorPos(&mut cursor).is_ok()
                    && windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(1) < 0
                {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    return DefWindowProcW(
                        parent,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        LPARAM(((cursor.y as u16 as u32) << 16 | cursor.x as u16 as u32) as isize),
                    );
                }
            }
            TRAY_EVENT if lparam.0 as u32 == windows::Win32::UI::Shell::NIN_BALLOONUSERCLICK => {
                notify(OPEN_REMINDER)
            }
            TRAY_EVENT if lparam.0 as u32 == WM_LBUTTONUP => notify(SHOW),
            TRAY_EVENT if lparam.0 as u32 == WM_RBUTTONUP => {
                let _ = tray_menu(parent);
            }
            WM_SIZE if main && wparam.0 == SIZE_MINIMIZED as usize => notify(HIDE),
            WM_SIZE if main => notify(RESIZE),
            WM_DPICHANGED if main && lparam.0 != 0 => {
                let rect = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    parent,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                notify(RESIZE);
            }
            WM_DISPLAYCHANGE if main => notify(RESIZE),
            WM_DESTROY if main => PostQuitMessage(0),
            value if main && value == EXPLORER.load(Ordering::Acquire) => notify(TASKBAR),
            _ => return DefWindowProcW(parent, message, wparam, lparam),
        }
        LRESULT(0)
    }
}

pub(crate) fn choose_directory() -> windows::core::Result<Option<PathBuf>> {
    use windows::Win32::{System::Com::*, UI::Shell::*};
    unsafe {
        OleInitialize(None)?;
        let selected = (|| {
            let picker: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            picker.SetOptions(
                picker.GetOptions()?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_NOCHANGEDIR
                    | FOS_DONTADDTORECENT,
            )?;
            if picker.Show(None).is_err() {
                return Ok(None);
            }
            let choice = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            use std::os::windows::ffi::OsStringExt;
            let directory = PathBuf::from(std::ffi::OsString::from_wide(choice.as_wide()));
            CoTaskMemFree(Some(choice.0.cast()));
            Ok(Some(directory))
        })();
        windows::Win32::System::Ole::OleUninitialize();
        selected
    }
}

fn create_workbench() -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: APP_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        CreateWindowExW(
            Default::default(),
            APP_CLASS,
            w!("Reeflat"),
            WS_POPUP
                | WS_THICKFRAME
                | WS_MINIMIZEBOX
                | WS_MAXIMIZEBOX
                | WS_SYSMENU
                | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            920,
            780,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

use nsh_engine::HostCall;
use nsh_platform_windows::AssetBase;
use std::{
    rc::Rc,
    sync::mpsc::{SyncSender, TrySendError},
};
use windows::{Win32::UI::HiDpi::*, core::HSTRING};

struct Surface(Rc<AppView>);
impl Drop for Surface {
    fn drop(&mut self) {
        self.0.stop();
        unsafe {
            if IsWindow(Some(self.0.hwnd())).as_bool() {
                let _ = DestroyWindow(self.0.hwnd());
            }
        }
    }
}

fn registry_text(
    root: windows::Win32::System::Registry::HKEY,
    path: &str,
    name: &str,
) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let mut value = [0u16; 1024];
    let mut size = std::mem::size_of_val(&value) as u32;
    unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let end = value.iter().position(|c| *c == 0)?;
    String::from_utf16(&value[..end]).ok()
}
fn edition(exe: &std::path::Path, dev: bool) -> &'static str {
    if dev {
        return "development";
    }
    let directory = registry_text(
        windows::Win32::System::Registry::HKEY_CURRENT_USER,
        r"Software\Reeflat\Installer",
        "Directory",
    );
    if directory.map(PathBuf::from).is_some_and(|dir| {
        dir.is_absolute()
            && dir
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && !m.is_symlink())
            && dir
                .join("Reeflat.exe")
                .as_os_str()
                .eq_ignore_ascii_case(exe.as_os_str())
    }) {
        "installed"
    } else {
        "portable"
    }
}
struct Window {
    retirement: Arc<std::sync::Mutex<Retirement>>,
    edition: &'static str,
    logs: PathBuf,
    parent: HWND,
    view: Option<Surface>,
    requests: SyncSender<HostCall>,
    navigation: SyncSender<HostCall>,
    updater: Arc<crate::updates::Updates>,
    update_requests: SyncSender<(&'static str, HostCall)>,
    controls: settings::Settings,
    ready: serde_json::Value,
    settings: PathBuf,
    directory: PathBuf,
}
impl Window {
    fn resize(&self) {
        let Some(view) = &self.view else { return };
        let mut rect = RECT::default();
        unsafe {
            if GetClientRect(self.parent, &mut rect).is_ok() {
                let _ = MoveWindow(view.0.hwnd(), 0, 0, rect.right, rect.bottom.max(1), true);
            }
        }
    }
    fn restore(&mut self, action: &str) -> Result<(), Box<dyn std::error::Error>> {
        if self.view.is_none() {
            let assets = std::env::current_exe()?
                .parent()
                .ok_or("Executable directory")?
                .join("assets");
            let view = AppView::new(
                Some(self.parent),
                AppOptions {
                    app_id: "app.reeflat.workbench".into(),
                    title: "Reeflat".into(),
                    asset_base: Some(AssetBase::Directory(assets)),
                    data_dir: Some(self.directory.clone()),
                    ..Default::default()
                },
            )?;
            view.set_ui_scale(settings::scale(&self.settings));
            let channel = view.host();
            self.retirement = Arc::default();
            Retirement::register(&self.retirement, &channel);
            for &action in settings::ACTIONS {
                let controls = self.controls.clone();
                let parent = self.parent.0 as usize;
                channel.handle(action, move |call| controls.answer(action, parent, call));
            }
            let touch = unsafe {
                GetSystemMetrics(SM_MAXIMUMTOUCHES) > 0 && GetSystemMetrics(SM_MOUSEPRESENT) == 0
            };
            channel.set_params(serde_json::Map::from_iter([
                ("action".to_string(), action.into()),
                ("touch".to_string(), touch.into()),
            ]));
            let queue = self.requests.clone();
            let navigation = self.navigation.clone();
            let parent = self.parent.0 as usize;
            channel.handle("window.control", move |call| window_control(parent, call));
            channel.handle("command", move |call| {
                let target = if call.data().as_str().is_some_and(opens_capsule_note) {
                    &navigation
                } else {
                    &queue
                };
                enqueue(target, call);
            });
            let edition = self.edition;
            let logs = self.logs.clone();
            for &action in &crate::updates::ACTIONS {
                if action == "update.install" {
                    continue;
                }
                let sender = self.update_requests.clone();
                let updater = self.updater.clone();
                channel.handle(action, move |call| {
                    if action == "update.cancel"
                        || action == "update.snapshot" && !updater.snapshot().is_null()
                    {
                        answer_update(&updater, action, call);
                    } else if let Err(
                        TrySendError::Full((_, call)) | TrySendError::Disconnected((_, call)),
                    ) = sender.try_send((action, call))
                    {
                        call.reject("busy");
                    }
                });
            }
            let updater = self.updater.clone();
            channel.handle("application.diagnostics",move|call|{
                let system=registry_text(windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,r"SOFTWARE\Microsoft\Windows NT\CurrentVersion","CurrentBuildNumber").filter(|s|s.len()<=6 && s.bytes().all(|c|c.is_ascii_digit())).unwrap_or_default();
                let response=serde_json::json!({"ok":true,"result":{"version":reeflat_contract::APP_VERSION,"system":system,"edition":edition,"network":updater.snapshot()["diagnostic"]}});
                call.resolve(response.to_string().into());
            });
            channel.handle("update.logs", move |call| {
                let text = reeflat_core::update::diagnostics::journal(
                    &logs,
                    reeflat_contract::now_ms(),
                    None,
                )
                .unwrap_or_default();
                call.resolve(
                    serde_json::json!({"ok":true,"result":{"text":text}})
                        .to_string()
                        .into(),
                );
            });
            let initial_appearance = self.ready.clone();
            let settings = self.settings.clone();
            channel.handle("ready", move |call| {
                let mut appearance = initial_appearance.clone();
                if let Ok(profile) = reeflat_core::workspace::ApplicationSettings::open(&settings) {
                    let prefs = profile
                        .appearance_mode(None)
                        .and_then(|mode| profile.language(None).map(|language| (mode, language)));
                    if let Ok((mode, language)) = prefs {
                        appearance["mode"] = mode.into();
                        appearance["language"] = language.into();
                    }
                }
                call.resolve(appearance.to_string().into());
            });
            let settings = self.settings.clone();
            channel.handle("appearance.preference", move |call| {
                answer_appearance(&settings, call);
            });
            let bundle = Bundle::source(include_str!("../../ui/dist/native/bundle.js").into())
                .with_capabilities_json(Some(include_str!(
                    "../../ui/dist/native/capabilities.json"
                )))?;
            view.load(bundle.into());
            self.view = Some(Surface(view));
            self.resize();
        }
        unsafe {
            let surface = self.view.as_ref().unwrap().0.hwnd();
            let _ = ShowWindow(self.parent, SW_RESTORE);
            let _ = SetForegroundWindow(self.parent);
            let _ = ShowWindow(surface, SW_SHOW);
            if GetForegroundWindow() == self.parent && GetFocus() == self.parent {
                let _ = SetFocus(Some(surface));
            }
        }
        Ok(())
    }
}
fn answer_appearance(path: &std::path::Path, call: HostCall) {
    let Some(input) = call.data().as_str().and_then(|raw| {
        (raw.len() <= 128)
            .then(|| reeflat_contract::wire::decode_value(raw.as_bytes()).ok())
            .flatten()
    }) else {
        call.reject("invalid_argument");
        return;
    };
    let Some(preference) = input
        .as_object()
        .filter(|fields| fields.len() == 2)
        .and_then(|fields| Some((fields.get("key")?.as_str()?, fields.get("value")?.as_str()?)))
    else {
        call.reject("invalid_argument");
        return;
    };
    let result =
        reeflat_core::workspace::ApplicationSettings::open(path).and_then(
            |profile| match preference {
                ("language", value) => profile.language(Some((value, false))),
                ("reeflat.appearanceMode", value) => profile.appearance_mode(Some(value)),
                _ => Err(reeflat_core::workspace::Error("invalid_argument")),
            },
        );
    match result {
        Ok(value) => call.resolve(value.into()),
        Err(error) => call.reject(error.0),
    }
}
fn answer_update(updater: &crate::updates::Updates, action: &str, call: HostCall) {
    let Some(input) = call.data().as_str().and_then(|raw| {
        (raw.len() <= 4096)
            .then(|| reeflat_contract::wire::decode_value(raw.as_bytes()).ok())
            .flatten()
    }) else {
        call.reject("invalid_argument");
        return;
    };
    let result = match updater.dispatch(action, &input) {
        Ok(state) => serde_json::json!({"ok":true,"result":state}),
        Err(code) => serde_json::json!({"ok":false,"code":code}),
    };
    call.resolve(result.to_string().into());
}
fn opens_capsule_note(packet: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(packet).is_ok_and(|frame| {
        frame["operationId"] == "platform.views.invoke"
            && frame["input"]["operationId"] == "capsules/open-note"
    })
}

fn enqueue(queue: &SyncSender<HostCall>, call: HostCall) {
    if let Err(TrySendError::Full(call) | TrySendError::Disconnected(call)) = queue.try_send(call) {
        call.reject("Busy");
    }
}

fn tray_menu(parent: HWND) -> windows::core::Result<()> {
    unsafe {
        let menu = CreatePopupMenu()?;
        let result = (|| {
            for (id, label) in [
                (1, w!("恢复 Reeflat")),
                (2, w!("编辑工作台界面")),
                (3, w!("工作台设置")),
                (4, w!("退出 Reeflat")),
            ] {
                AppendMenuW(menu, MF_STRING, id, label)?
            }
            let mut point = windows::Win32::Foundation::POINT::default();
            GetCursorPos(&mut point)?;
            let _ = SetForegroundWindow(parent);
            match TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                parent,
                None,
            )
            .0
            {
                1 => notify(SHOW),
                2 => notify(EDIT),
                3 => notify(SETTINGS),
                4 => notify(WM_CLOSE),
                _ => {}
            }
            Ok(())
        })();
        DestroyMenu(menu)?;
        result
    }
}
fn window_control(parent: usize, call: HostCall) {
    unsafe {
        let hwnd = HWND(parent as *mut _);
        let maximized = IsZoomed(hwnd).as_bool();
        let command = match call.data().as_str() {
            Some("state") => 0,
            Some("minimize") => SC_MINIMIZE,
            Some("toggle-maximize") => {
                if maximized {
                    SC_RESTORE
                } else {
                    SC_MAXIMIZE
                }
            }
            Some("close") => SC_CLOSE,
            Some("drag") => {
                if PostMessageW(Some(hwnd), DRAG_TITLE, WPARAM(0), LPARAM(0)).is_err() {
                    return call.reject("capability_unavailable");
                }
                0
            }
            _ => return call.reject("invalid_argument"),
        };
        if command != 0
            && PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                WPARAM(command as usize),
                LPARAM(0),
            )
            .is_err()
        {
            return call.reject("capability_unavailable");
        }
        let mut rect = RECT::default();
        let fullscreen = !maximized
            && GetWindowRect(hwnd, &mut rect).is_ok()
            && rect.left == 0
            && rect.top == 0
            && rect.right == GetSystemMetrics(SM_CXSCREEN)
            && rect.bottom == GetSystemMetrics(SM_CYSCREEN);
        call.resolve(serde_json::json!({"maximized":maximized,"fullscreen":fullscreen,"focused":GetForegroundWindow()==hwnd}).to_string().into());
    }
}
fn admission(path: &std::path::Path) -> reeflat_core::workspace::Result<()> {
    if !path.is_absolute() || path.join("manifest.json").try_exists()? {
        return Err(Error("incompatible_root"));
    }
    if !path.join("database/format-workspace-1").is_file() {
        return Err(Error("unsupported_format"));
    }
    let manifest = path.join("reeflat.json");
    let metadata = manifest.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err(Error("incompatible_root"));
    }
    Generation::decode(&std::fs::read(manifest)?, &WindowsCredentials)?;
    Ok(())
}

fn pick_space(
    profile: &std::path::Path,
    selected: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    std::fs::create_dir_all(profile)?;
    let index = WorkspaceIndex::open(profile).map_err(|e| e.0)?;
    let settings = reeflat_core::workspace::ApplicationSettings::open(profile).map_err(|e| e.0)?;
    let recent = index
        .list()
        .map_err(|e| e.0)?
        .into_iter()
        .filter(|location| !location.recovery)
        .map(|location| location.path)
        .collect::<Vec<_>>();
    let mut pending = selected
        .filter(|p| {
            p.is_absolute()
                && p.is_dir()
                && p.read_dir()
                    .is_ok_and(|mut entries| entries.next().is_none())
        })
        .map(|p| p.to_path_buf());
    let first = serde_json::json!({"picker":recent,"pending":pending,"desktop":true,"safe":true,"mode":settings.appearance_mode(None).map_err(|e|e.0)?,"language":settings.language(None).map_err(|e|e.0)?,"spaceName":selected.and_then(|p|p.file_name()).unwrap_or_default().to_string_lossy(),"systemLanguage":crate::supervisor::system_language()});
    set_ui_sets(vec![nsh_base::registry()]);
    let parent = create_workbench()?;
    PRIMARY.store(parent.0 as usize, Ordering::Release);
    let exe = std::env::current_exe()?;
    let view = Surface(AppView::new(
        Some(parent),
        AppOptions {
            app_id: "app.reeflat.workbench".into(),
            title: "Reeflat".into(),
            asset_base: Some(AssetBase::Directory(
                exe.parent().ok_or("directory")?.join("assets"),
            )),
            data_dir: Some(profile.to_path_buf()),
            ..Default::default()
        },
    )?);
    view.0.set_ui_scale(settings::scale(profile));
    let channel = view.0.host();
    let hwnd = parent.0 as usize;
    channel.handle("window.control", move |call| window_control(hwnd, call));
    channel.handle("ready", move |call| call.resolve(first.to_string().into()));
    let location = profile.to_path_buf();
    channel.handle("appearance.preference", move |call| {
        answer_appearance(&location, call)
    });
    let (sender, requests) = sync_channel::<HostCall>(1);
    const SELECT: u32 = WM_APP + 35;
    channel.handle("window.space", move |call| {
        if let Err(TrySendError::Full(call) | TrySendError::Disconnected(call)) =
            sender.try_send(call)
        {
            return call.reject("busy");
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), SELECT, WPARAM(0), LPARAM(0));
        }
    });
    let bundle = Bundle::source(include_str!("../../ui/dist/native/bundle.js").into())
        .with_capabilities_json(Some(include_str!("../../ui/dist/native/capabilities.json")))?;
    view.0.load(bundle.into());
    unsafe {
        let _ = ShowWindow(parent, SW_SHOW);
        let _ = ShowWindow(view.0.hwnd(), SW_SHOW);
        notify(RESIZE);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.hwnd == parent && message.message == RESIZE {
                let mut rect = RECT::default();
                GetClientRect(parent, &mut rect)?;
                MoveWindow(view.0.hwnd(), 0, 0, rect.right, rect.bottom.max(1), true)?;
                continue;
            }
            if message.hwnd == parent && message.message == EXIT {
                break;
            }
            if message.hwnd == parent && message.message == SELECT {
                let Ok(call) = requests.try_recv() else {
                    continue;
                };
                let action = call.data().as_str().unwrap_or_default();
                if let Some(entry) = action.strip_prefix("forget:") {
                    if let Some(path) = recent.iter().find(|p| p.to_string_lossy() == entry)
                        && index.forget(path).is_ok()
                    {
                        call.resolve("".into());
                    } else {
                        call.reject("workspace_identity_lost");
                    }
                    continue;
                }
                let choice = match action {
                    "create" | "open" => choose_directory()?,
                    "confirm" => pending.take(),
                    "cancel" => {
                        pending = None;
                        None
                    }
                    _ => recent
                        .iter()
                        .find(|p| p.to_string_lossy() == action)
                        .cloned(),
                };
                let Some(path) = choice else {
                    call.resolve("".into());
                    continue;
                };
                let empty = path.is_absolute()
                    && path.is_dir()
                    && path
                        .read_dir()
                        .is_ok_and(|mut entries| entries.next().is_none());
                if empty && action != "confirm" {
                    call.resolve(path.to_string_lossy().to_string().into());
                    pending = Some(path);
                    continue;
                }
                if action == "confirm" {
                    if !empty
                        || !matches!(index.expected_id(&path), Ok(None))
                        || Root::open(&path, Intent::Create, Arc::new(WindowsCredentials)).is_err()
                    {
                        call.reject("workspace_identity_lost");
                        continue;
                    }
                } else if action == "create" || admission(&path).is_err() {
                    call.reject("incompatible_root");
                    continue;
                }
                std::process::Command::new(&exe)
                    .arg("--workspace")
                    .arg(path)
                    .spawn()?;
                call.resolve("".into());
                break;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let dev = exe
        .file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case("ReeflatDev"));
    let profile = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("profile")?).join(if dev {
        "ReeflatDev"
    } else {
        "Reeflat"
    });
    let mut arguments = std::env::args_os().skip(1);
    let mut explicit = None;
    let mut choose = false;
    while let Some(arg) = arguments.next() {
        if arg == "--workspace" {
            explicit = arguments.next().map(PathBuf::from)
        }
        if arg == "--choose-workspace" {
            choose = true
        }
    }
    if choose
        || explicit.is_none()
            && std::env::var_os("REEFLAT_SPACE").is_none()
            && (dev
                || !profile.join("workspaces.sqlite").is_file()
                || reeflat_core::workspace::ApplicationSettings::open(&profile)
                    .and_then(|prefs| prefs.window(None))
                    .is_ok_and(|prefs| prefs["startupBehavior"] == "choose-space"))
    {
        return pick_space(&profile, explicit.as_deref());
    }
    let selected = if dev {
        explicit.or_else(|| std::env::var_os("REEFLAT_SPACE").map(PathBuf::from))
    } else {
        let selected = explicit
            .or_else(|| std::env::var_os("REEFLAT_SPACE").map(PathBuf::from))
            .or_else(|| {
                if !profile.join("workspaces.sqlite").is_file() {
                    return None;
                }
                WorkspaceIndex::open(&profile)
                    .ok()?
                    .list()
                    .ok()?
                    .into_iter()
                    .find(|entry| !entry.recovery)
                    .map(|entry| entry.path)
            });
        if selected.is_some() {
            selected
        } else {
            choose_directory()?
        }
    };
    let Some(directory) = selected else {
        println!("admission directory_confirmation_required");
        return Ok(());
    };
    if directory.is_absolute() && directory.is_dir() && directory.read_dir()?.next().is_none() {
        return pick_space(&profile, Some(&directory));
    }
    if let Err(reason) = admission(&directory) {
        println!("admission {} {}", reason.0, reason.workspace_code());
        return Ok(());
    }
    std::fs::create_dir_all(&profile)?;
    let safe = std::env::args_os().any(|a| a == "--safe-mode");
    if crate::supervisor::dispatch(&directory, &profile, safe)? {
        return Ok(());
    }
    crate::supervisor::report("index");
    let index = WorkspaceIndex::open(&profile).map_err(|e| e.0)?;
    let expected = index
        .expected_id(&directory)
        .map_err(|e| e.0)?
        .unwrap_or_default();
    crate::supervisor::report("space");
    let opened = Root::open(
        &directory,
        Intent::Resume {
            expected: &expected,
        },
        Arc::new(WindowsCredentials),
    );
    let identity = HSTRING::from(format!(
        "Reeflat.{}.{}",
        dev,
        directory.canonicalize()?.display()
    ));
    let root = match opened {
        Ok(root) => Arc::new(root),
        Err(reason) => {
            if reason.0 == "root_in_use" {
                unsafe {
                    let mut after = None;
                    while let Ok(parent) = FindWindowExW(None, after, APP_CLASS, None) {
                        if !GetPropW(parent, &identity).is_invalid() {
                            PostMessageW(Some(parent), SHOW, WPARAM(0), LPARAM(0))?;
                            println!("activation forwarded");
                            return Ok(());
                        }
                        after = Some(parent);
                    }
                }
            }
            println!("admission {}", reason.workspace_code());
            return Ok(());
        }
    };
    let generation = root.generation();
    index
        .remember(&directory, &generation.space_id)
        .map_err(|e| e.0)?;
    crate::supervisor::report("kernel");
    let edition = edition(&exe, dev);
    let updater = Arc::new(crate::updates::Updates::new(
        profile.clone(),
        edition,
        Arc::downgrade(&root),
    ));
    let updates = profile.join("logs");
    let mut boot = reeflat_core::update::handoff::Boot::read(
        &updates,
        reeflat_contract::APP_VERSION,
        reeflat_contract::now_ms(),
        edition,
    );
    let platform = Arc::new(crate::system::Windows::default());
    let options = Options {
        settings: profile.clone(),
        installation: reeflat_core::workspace::ApplicationSettings::open(&profile)
            .and_then(|settings| settings.installation())
            .map_err(|error| error.0)?,
        backend: "windows".into(),
        frontend: "desktop".into(),
        capabilities: crate::system::CAPABILITIES
            .iter()
            .map(|op| (*op).into())
            .collect(),
        platform: Some(platform),
        force_safe: safe,
    };
    let host = Host::with_account(
        root,
        options,
        reeflat_core::workspace::catalog::builtin_packages().map_err(|e| e.0)?,
        Some(Arc::new(AccountHttp::default())),
    )
    .map_err(|e| e.0)?;
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    let commands = crate::supervisor::commands();
    if !crate::supervisor::await_startup(&host, &commands)? {
        crate::system::cancel_interaction();
        host.close();
        return Ok(());
    }
    crate::supervisor::report("appearance");
    set_ui_sets(vec![nsh_base::registry()]);
    let parent = create_workbench()?;
    PRIMARY.store(parent.0 as usize, Ordering::Release);
    unsafe {
        SetPropW(
            parent,
            &identity,
            Some(windows::Win32::Foundation::HANDLE(parent.0)),
        )?;
        EXPLORER.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Release,
        );
    }
    let mut tray = Tray::attach(parent).ok();
    let (sender, requests) = sync_channel::<HostCall>(8);
    let (navigation, focus) = sync_channel::<HostCall>(0);
    let scan = Arc::new(std::sync::Mutex::new(None));
    let start_worker = |requests: std::sync::mpsc::Receiver<HostCall>| {
        let service = host.clone();
        let session = scan.clone();
        std::thread::spawn(move || {
            let ctx = Context::default();

            for request in requests {
                if let Some(packet) = request.data().as_str() {
                    let receipt = service.api().handle_frame(&ctx, packet.as_bytes());
                    let mut reply = serde_json::json!(receipt);
                    if let Ok(frame) = serde_json::from_str::<serde_json::Value>(packet) {
                        settings::filter(
                            frame["operationId"].as_str().unwrap_or_default(),
                            &mut reply,
                            &session,
                        );
                    } else {
                        request.reject("invalid_argument");
                        continue;
                    }
                    request.resolve(reply.to_string().into())
                } else {
                    request.reject("invalid_argument")
                }
            }
        })
    };
    let worker = start_worker(requests);
    let navigator = start_worker(focus);
    let http = reeflat_sync::listen_local(host.clone());
    let (update_requests, pending) = sync_channel::<(&'static str, HostCall)>(1);
    let controller = updater.clone();
    let transfer = std::thread::spawn(move || {
        for (action, call) in pending {
            answer_update(&controller, action, call);
            if action == "update.install" {
                notify(INSTALL_RESULT);
            }
        }
    });
    let mut appearance = host
        .appearance_seed()
        .unwrap_or_else(|_| serde_json::json!({"safe":true}));
    appearance["systemLanguage"] = serde_json::json!(crate::supervisor::system_language());
    appearance["desktop"] = true.into();
    appearance["spacePath"] = serde_json::json!(directory);
    appearance["spaceName"] =
        serde_json::json!(directory.file_name().unwrap_or_default().to_string_lossy());
    let mut window = Window {
        retirement: Arc::default(),
        ready: appearance,
        controls: settings::Settings {
            host: host.clone(),
            profile: profile.clone(),
            space: directory.clone(),
            bindings: http.bindings.clone(),
            scan,
            transfer: Arc::default(),
        },
        settings: profile.clone(),
        updater: updater.clone(),
        update_requests,
        edition,
        logs: updates.clone(),
        parent,
        view: None,
        requests: sender,
        navigation,
        directory: profile.join("view").join(&generation.space_id),
    };
    window.restore("restore")?;
    boot.finish(
        &updates,
        reeflat_contract::APP_VERSION,
        if safe { "safe_mode_manual" } else { "verified" },
        reeflat_contract::now_ms(),
        edition,
    );
    updater.enrich(&boot);
    crate::supervisor::report("ready");
    if unsafe { SetTimer(Some(parent), 1, 1000, None) } == 0 {
        return Err("retirement timer unavailable".into());
    }
    let restart = unsafe {
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => break None,
                _ => {}
            }
            if message.hwnd == parent {
                let mut action = message.message;
                let mut supervised = false;
                if action == WM_TIMER && message.wParam.0 == 1 {
                    if crate::supervisor::guarded() {
                        crate::supervisor::report("pulse");
                        if let Ok(line) = commands.try_recv() {
                            supervised = true;
                            action = match line.as_str() {
                                "close" => EXIT,
                                "safe" => SAFE,
                                "restart" => NORMAL,
                                _ => WM_TIMER,
                            };
                        }
                    }
                    if action == WM_TIMER {
                        action = RETIRE_REPLY;
                    }
                }
                if action == SHOW
                    || action == RESTORED && window.retirement.lock().unwrap().hiding()
                {
                    window.complete_retirement(true);
                    if action == RESTORED {
                        continue;
                    }
                }
                if action == INSTALL_RESULT {
                    let mut gate = window.retirement.lock().unwrap();
                    if !gate.installing {
                        continue;
                    }
                    if updater.snapshot()["phase"] == "handoff" {
                        break None;
                    }
                    gate.installing = false;
                    drop(gate);
                    window.resume(String::new());
                    continue;
                }
                if action == HIDE
                    && (tray.is_none()
                        || !reeflat_core::workspace::ApplicationSettings::open(&profile)
                            .and_then(|prefs| prefs.window(None))
                            .is_ok_and(|prefs| prefs["minimizeToTray"] == true))
                {
                    continue;
                }
                if matches!(
                    action,
                    RETIRE_REPLY
                        | EXIT
                        | HIDE
                        | EDIT
                        | SETTINGS
                        | OPEN_REMINDER
                        | CHOOSE
                        | SAFE
                        | NORMAL
                        | INSTALL
                ) {
                    if action != RETIRE_REPLY {
                        crate::system::cancel_interaction();
                    }
                    let decision = if action == RETIRE_REPLY {
                        window.complete_retirement(false)
                    } else {
                        let install = if action == INSTALL {
                            let Some(call) = window.retirement.lock().unwrap().take_install()
                            else {
                                continue;
                            };
                            Some(call)
                        } else {
                            None
                        };
                        window.request_retirement(Destination {
                            action,
                            supervised,
                            install,
                        })
                    };
                    let Some(destination) = decision else {
                        continue;
                    };
                    if let Some(call) = destination.install {
                        if let Err(error) =
                            window.update_requests.try_send(("update.install", call))
                        {
                            let (_, call) = match error {
                                TrySendError::Full(pair) | TrySendError::Disconnected(pair) => pair,
                            };
                            call.reject("busy");
                            window.resume(String::new());
                        } else {
                            window.retirement.lock().unwrap().installing = true;
                        }
                        continue;
                    }
                    action = destination.action;
                }
                match action {
                    EXIT => break None,
                    RESIZE => {
                        window.resize();
                        continue;
                    }
                    OPEN_REMINDER => {
                        if let Some(token) = CLICK.lock().unwrap().take() {
                            let response = reeflat_sync::public::call(
                                &host.api(),
                                &Context::default(),
                                "platform.notifications.open",
                                &serde_json::json!({"token":token}),
                            );
                            if response["ok"] == true {
                                window.view = None;
                                host.suspend_views();
                                window.restore(&response["result"].to_string())?;
                                continue;
                            }
                        }
                        window.resume(String::new());
                        continue;
                    }
                    SHOW | EDIT | SETTINGS => {
                        if action != SHOW {
                            window.view = None;
                            host.suspend_views();
                        }
                        window.restore(match action {
                            EDIT => "edit",
                            SETTINGS => "settings",
                            _ => "restore",
                        })?;
                        continue;
                    }
                    CHOOSE => break Some("--choose-workspace"),
                    ZOOM => {
                        if let Some(view) = &window.view {
                            view.0.set_ui_scale(settings::scale(&profile));
                        }
                        continue;
                    }
                    HIDE => {
                        let _ = ShowWindow(parent, SW_HIDE);
                        window.view = None;
                        host.suspend_views();
                        continue;
                    }
                    TASKBAR => {
                        drop(tray.take());
                        tray = Tray::attach(parent).ok();
                        if tray.is_none() {
                            window.restore("restore")?
                        }
                        continue;
                    }
                    SAFE | NORMAL => {
                        break Some(if action == SAFE {
                            "--safe-mode"
                        } else {
                            "--normal-mode"
                        });
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    };
    crate::supervisor::report("saving");
    drop(tray);
    drop(window);
    http.shutdown();
    transfer.join().map_err(|_| "transfer failed")?;
    let commands = worker.join();
    navigator.join().map_err(|_| "navigation worker failed")?;
    commands.map_err(|_| "worker failed")?;
    crate::system::cancel_interaction();
    host.close();
    drop(host);
    updater.finish()?;
    if crate::supervisor::guarded() {
        crate::supervisor::report(match restart {
            Some("--choose-workspace") => "choose",
            Some("--safe-mode") => "safe",
            Some(_) => "restart",
            None => "close",
        });
    } else if let Some(mode) = restart {
        std::process::Command::new(exe)
            .arg(mode)
            .env("REEFLAT_SPACE", directory)
            .spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn only_capsule_note_invocation_leaves_the_command_queue() {
        let packet = |action: &str, operation: &str| {
            serde_json::json!({"operationId":action,"input":{"operationId":operation}}).to_string()
        };
        let invoke = "platform.views.invoke";
        let open = "capsules/open-note";
        assert!(opens_capsule_note(&packet(invoke, open)));
        for invalid in [
            packet("platform.views.interact", open),
            packet("platform.views.navigation.claim", open),
            packet(invoke, "capsules/open-link"),
            packet(invoke, "capsules/open-note "),
            packet(invoke, "notes/open-source-note"),
            "{".into(),
        ] {
            assert!(!opens_capsule_note(&invalid));
        }
    }

    #[test]
    fn navigation_has_no_waiting_slot_and_drains_on_disconnect() {
        let (sender, receiver) = sync_channel(0);
        let (reply, result) = sync_channel(0);
        let worker = std::thread::spawn(move || {
            receiver.recv().unwrap();
            result.recv().unwrap();
            assert!(receiver.recv().is_err());
        });
        sender.send(()).unwrap();
        assert!(matches!(sender.try_send(()), Err(TrySendError::Full(()))));
        drop(sender);
        reply.send(()).unwrap();
        worker.join().unwrap();
    }
}
