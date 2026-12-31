use nsh_platform_windows::{AppOptions, AppView, Appearance, Bundle, set_ui_sets};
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
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, HBRUSH, HDC},
        System::{LibraryLoader::GetModuleHandleW, Ole::OleInitialize},
        UI::{
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const APP_CLASS: windows::core::PCWSTR = if cfg!(reeflat_release) {
    w!("ReeflatReleaseWorkbench")
} else {
    w!("ReeflatWorkbench")
};
const WORKBENCH_ID: &str = if cfg!(reeflat_release) {
    "app.reeflat.desktop"
} else {
    "app.reeflat.desktop.dev"
};
const TRAY_EVENT: u32 = WM_APP + 1;
const DRAG_TITLE: u32 = WM_APP + 36;
const UPDATE_BACKGROUND: u32 = WM_APP + 37;
const REFRESH_SYSTEM: u32 = WM_APP + 38;
static SYSTEM_BACKGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

struct Tray(NOTIFYICONDATAW);
const OPEN_REMINDER: u32 = WM_APP + 12;
mod notifications;
pub(crate) use notifications::reminder;

impl Tray {
    fn attach(parent: HWND, name: &str) -> windows::core::Result<Self> {
        unsafe {
            let mut icon = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: parent,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: TRAY_EVENT,
                hIcon: HICON(GetClassLongPtrW(parent, GCLP_HICONSM) as *mut _),
                ..Default::default()
            };
            for (slot, unit) in icon.szTip.iter_mut().zip(name.encode_utf16()) {
                *slot = unit;
            }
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
const TRAY_MENU: u32 = WM_APP + 7;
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
const REMEMBER_PLACEMENT: u32 = WM_APP + 20;
const REFIT_PLACEMENT: u32 = WM_APP + 21;
mod placement;
use placement::WindowPlacement;
mod retirement;
use retirement::{Destination, Retirement};
mod settings;
static EXPLORER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PRIMARY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PRIMARY_SURFACE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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

fn canvas_color(mode: &str) -> COLORREF {
    let dark = match mode {
        "dark" => true,
        "light" => false,
        _ => crate::supervisor::system_dark(),
    };
    COLORREF(if dark {
        crate::theme::DARK_CANVAS
    } else {
        crate::theme::LIGHT_CANVAS
    })
}

fn update_background(parent: HWND, mode: &str) {
    SYSTEM_BACKGROUND.store(mode == "system", Ordering::Release);
    unsafe {
        let brush = CreateSolidBrush(canvas_color(mode));
        if !brush.is_invalid() {
            let previous = SetClassLongPtrW(parent, GCLP_HBRBACKGROUND, brush.0 as isize);
            if previous != 0 {
                let _ = DeleteObject(HBRUSH(previous as *mut _).into());
            }
        }
    }
}

fn paint_canvas(parent: HWND, dc: HDC, area: &RECT) -> i32 {
    unsafe {
        let brush = HBRUSH(GetClassLongPtrW(parent, GCLP_HBRBACKGROUND) as *mut _);
        if brush.is_invalid() {
            return 0;
        }
        FillRect(dc, area, brush)
    }
}

fn fit_surface(parent: HWND) {
    let mut client = RECT::default();
    if unsafe { GetClientRect(parent, &mut client) }.is_ok() {
        resize_surface(parent, client, false);
    }
}

fn resize_surface(parent: HWND, client: RECT, preparing: bool) {
    let surface = HWND(PRIMARY_SURFACE.load(Ordering::Acquire) as *mut _);
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if surface.0.is_null() || width < 1 || height < 1 {
        return;
    }
    unsafe {
        let mut view = RECT::default();
        if GetParent(surface).ok() != Some(parent) || GetClientRect(surface, &mut view).is_err() {
            return;
        }
        if preparing && (width < view.right || height < view.bottom) {
            return;
        }
        if width != view.right || height != view.bottom {
            let _ = SetWindowPos(
                surface,
                None,
                0,
                0,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
        }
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
            WM_ACTIVATE if main && (wparam.0 & 0xffff) == WA_INACTIVE as usize => {
                let captured = windows::Win32::UI::Input::KeyboardAndMouse::GetCapture();
                if captured == parent || IsChild(parent, captured).as_bool() {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                }
                return DefWindowProcW(parent, message, wparam, lparam);
            }
            WM_CLOSE if main => notify(EXIT),
            WM_ACTIVATE if main && (wparam.0 & 0xffff) != WA_INACTIVE as usize => {
                placement::resume_background_maximize(parent);
                return DefWindowProcW(parent, message, wparam, lparam);
            }
            UPDATE_BACKGROUND if main => {
                update_background(
                    parent,
                    match wparam.0 {
                        1 => "light",
                        2 => "dark",
                        _ => "system",
                    },
                );
            }
            WM_ERASEBKGND if wparam.0 != 0 => {
                let mut area = RECT::default();
                if GetClientRect(parent, &mut area).is_ok()
                    && paint_canvas(parent, HDC(wparam.0 as *mut _), &area) != 0
                {
                    return LRESULT(1);
                }
                return DefWindowProcW(parent, message, wparam, lparam);
            }
            WM_WINDOWPOSCHANGING if main && lparam.0 != 0 => {
                let position = &mut *(lparam.0 as *mut WINDOWPOS);
                if !position.flags.contains(SWP_NOSIZE) {
                    position.flags |= SWP_NOCOPYBITS;
                }
                return DefWindowProcW(parent, message, wparam, lparam);
            }
            WM_GETMINMAXINFO if lparam.0 != 0 => {
                let result = DefWindowProcW(parent, message, wparam, lparam);
                placement::track_limits(parent, &mut *(lparam.0 as *mut MINMAXINFO));
                return result;
            }
            WM_NCCALCSIZE if lparam.0 != 0 => {
                if !IsZoomed(parent).as_bool() {
                    let bounds = lparam.0 as *mut RECT;
                    let top = (*bounds).top;
                    DefWindowProcW(parent, message, wparam, lparam);
                    (*bounds).top = top;
                }
                if main && wparam.0 != 0 && !IsIconic(parent).as_bool() {
                    resize_surface(parent, *(lparam.0 as *const RECT), true);
                }
                return LRESULT(0);
            }
            WM_NCHITTEST if !IsZoomed(parent).as_bool() => {
                let hit = DefWindowProcW(parent, message, wparam, lparam);
                let mut bounds = RECT::default();
                if hit.0 == HTCLIENT as isize && GetWindowRect(parent, &mut bounds).is_ok() {
                    let dpi = GetDpiForWindow(parent);
                    let border = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let y = (lparam.0 >> 16) as i16 as i32;
                    if (bounds.top..bounds.top + border).contains(&y) {
                        return LRESULT(HTTOP as isize);
                    }
                }
                return hit;
            }
            WM_MOVE if main && IsZoomed(parent).as_bool() => notify(REFIT_PLACEMENT),
            WM_SIZE if main && wparam.0 == SIZE_RESTORED as usize => {
                fit_surface(parent);
                notify(RESTORED);
                notify(RESIZE);
            }
            DRAG_TITLE if main => {
                let mut cursor = windows::Win32::Foundation::POINT::default();
                if GetCursorPos(&mut cursor).is_ok()
                    && windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(1) < 0
                {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    let result = DefWindowProcW(
                        parent,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        LPARAM(((cursor.y as u16 as u32) << 16 | cursor.x as u16 as u32) as isize),
                    );
                    fit_surface(parent);
                    notify(RESIZE);
                    return result;
                }
            }
            WM_COPYDATA if main => {
                if notifications::queue(lparam) {
                    notify(OPEN_REMINDER);
                    return LRESULT(1);
                }
                return LRESULT(0);
            }
            TRAY_EVENT if lparam.0 as u32 == WM_LBUTTONUP => notify(SHOW),
            TRAY_EVENT if lparam.0 as u32 == WM_RBUTTONUP => notify(TRAY_MENU),
            WM_SIZE if main && wparam.0 == SIZE_MINIMIZED as usize => notify(HIDE),
            WM_SIZE if main => {
                fit_surface(parent);
                notify(RESIZE);
            }
            WM_EXITSIZEMOVE if main => {
                fit_surface(parent);
                notify(REMEMBER_PLACEMENT);
            }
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
                fit_surface(parent);
                notify(REFIT_PLACEMENT);
                notify(RESIZE);
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED if main => {
                if message != WM_DISPLAYCHANGE {
                    notify(REFRESH_SYSTEM);
                }
                if SYSTEM_BACKGROUND.load(Ordering::Acquire) {
                    update_background(parent, "system");
                }
                notify(REFIT_PLACEMENT);
                return DefWindowProcW(parent, message, wparam, lparam);
            }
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
        let load_icon = |width, height| {
            LoadImageW(
                Some(instance),
                windows::core::PCWSTR(std::ptr::without_provenance(101)),
                IMAGE_ICON,
                GetSystemMetrics(width),
                GetSystemMetrics(height),
                LR_SHARED,
            )
            .map(|image| HICON(image.0))
        };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            hIcon: load_icon(SM_CXICON, SM_CYICON)?,
            hIconSm: load_icon(SM_CXSMICON, SM_CYSMICON)?,
            hbrBackground: CreateSolidBrush(canvas_color("system")),
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: APP_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            let error = windows::core::Error::from_thread();
            let _ = DeleteObject(class.hbrBackground.into());
            return Err(error);
        }
        let parent = CreateWindowExW(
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
        )?;
        for (kind, icon) in [(ICON_BIG, class.hIcon), (ICON_SMALL, class.hIconSm)] {
            SendMessageW(
                parent,
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
        Ok(parent)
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
        if PRIMARY_SURFACE
            .compare_exchange(
                self.0.hwnd().0 as usize,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            placement::clear_minimum();
        }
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
    let registered = |key| {
        registry_text(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            key,
            "Directory",
        )
        .map(PathBuf::from)
        .is_some_and(|dir| {
            dir.is_absolute()
                && dir
                    .join("Reeflat.exe")
                    .as_os_str()
                    .eq_ignore_ascii_case(exe.as_os_str())
                && dir
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && !m.is_symlink())
        })
    };
    if !registered(r"Software\ReeflatIsolated\Installer")
        && registered(r"Software\Reeflat\Installer")
    {
        "installed"
    } else {
        "portable"
    }
}
enum Work {
    Command(HostCall),
    Open(u64, String),
}
struct Window {
    reminders_ready: Arc<std::sync::atomic::AtomicBool>,
    retirement: Arc<std::sync::Mutex<Retirement>>,
    edition: &'static str,
    logs: PathBuf,
    parent: HWND,
    placement: WindowPlacement,
    view: Option<Surface>,
    requests: SyncSender<Work>,
    navigation: SyncSender<Work>,
    thumbnails: SyncSender<Work>,
    updater: Arc<crate::updates::Updates>,
    update_requests: SyncSender<(&'static str, HostCall)>,
    controls: settings::Settings,
    ready: serde_json::Value,
    settings: PathBuf,
    directory: PathBuf,
}
impl Window {
    fn restore(&mut self, action: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.show_workbench(action, true)
    }

    fn show_workbench(
        &mut self,
        action: &str,
        activate: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if self.view.is_none() {
            let assets = std::env::current_exe()?
                .parent()
                .ok_or("Executable directory")?
                .join(option_env!("REEFLAT_DESKTOP_ASSET_DIRECTORY").unwrap_or("assets"));
            let view = AppView::new(
                Some(self.parent),
                AppOptions {
                    app_id: WORKBENCH_ID.into(),
                    title: "Reeflat".into(),
                    asset_base: Some(AssetBase::Directory(assets)),
                    data_dir: Some(self.directory.clone()),
                    ..Default::default()
                },
            )?;
            let scale = settings::scale(&self.settings);
            placement::set_zoom(scale);
            view.set_ui_scale(scale);
            let channel = view.host();
            self.retirement = Arc::default();
            Retirement::register(&self.retirement, &channel);
            self.reminders_ready = Arc::default();
            notifications::register_activation(
                &channel,
                self.reminders_ready.clone(),
                self.requests.clone(),
            );
            for &action in settings::ACTIONS {
                let controls = self.controls.clone();
                let parent = self.parent.0 as usize;
                channel.handle(action, move |call| controls.answer(action, parent, call));
            }
            let touch = unsafe {
                GetSystemMetrics(SM_MAXIMUMTOUCHES) > 0 && GetSystemMetrics(SM_MOUSEPRESENT) == 0
            };
            let mut initial_appearance = self.ready.clone();
            if let Ok(profile) = reeflat_core::workspace::ApplicationSettings::open(&self.settings)
                && let Ok(mode) = profile.appearance_mode(None)
            {
                initial_appearance["mode"] = mode.into();
                if let Ok(language) = profile.language(None) {
                    initial_appearance["language"] = language.into();
                }
            }
            channel.set_params(serde_json::Map::from_iter([
                (
                    "appearanceMode".to_string(),
                    initial_appearance["mode"].clone(),
                ),
                ("action".to_string(), action.into()),
                ("touch".to_string(), touch.into()),
            ]));
            let queue = self.requests.clone();
            let navigation = self.navigation.clone();
            let thumbnails = self.thumbnails.clone();
            let parent = self.parent.0 as usize;
            let surface = view.hwnd().0 as usize;
            channel.handle("window.control", move |call| window_control(parent, call));
            channel.handle("window.minimum", move |call| {
                placement::request_minimum(parent, surface, call)
            });
            channel.handle("command", move |call| {
                let target = match call.data().as_str().map(command_queue) {
                    Some(CommandQueue::Navigation) => &navigation,
                    Some(CommandQueue::Thumbnail) => &thumbnails,
                    _ => &queue,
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
            channel.handle("ready", move |call| {
                call.resolve(initial_appearance.to_string().into());
            });
            let settings = self.settings.clone();
            channel.handle("appearance.preference", move |call| {
                answer_appearance(&settings, call);
            });
            let bundle = embedded_ui()?;
            PRIMARY_SURFACE.store(surface, Ordering::Release);
            view.load(bundle.into());
            self.view = Some(Surface(view));
            fit_surface(self.parent);
        }
        unsafe {
            let surface = self.view.as_ref().unwrap().0.hwnd();
            if activate {
                self.placement.show(self.parent);
                fit_surface(self.parent);
                if !SetForegroundWindow(self.parent).as_bool()
                    && GetForegroundWindow() != self.parent
                {
                    let _ = FlashWindowEx(&FLASHWINFO {
                        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                        hwnd: self.parent,
                        dwFlags: FLASHW_TRAY,
                        uCount: 3,
                        dwTimeout: 0,
                    });
                }
                let _ = ShowWindow(surface, SW_SHOW);
                if GetForegroundWindow() == self.parent && GetFocus() == self.parent {
                    let _ = SetFocus(Some(surface));
                }
            } else {
                self.placement.show_in_background(self.parent)?;
                fit_surface(self.parent);
                SetWindowPos(
                    surface,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                )?;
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
        Ok(value) => {
            if preference.0 == "reeflat.appearanceMode" {
                let mode = match value.as_str() {
                    "light" => 1,
                    "dark" => 2,
                    _ => 0,
                };
                unsafe {
                    let parent = HWND(PRIMARY.load(Ordering::Acquire) as *mut _);
                    let _ = PostMessageW(Some(parent), UPDATE_BACKGROUND, WPARAM(mode), LPARAM(0));
                }
            }
            call.resolve(value.into());
        }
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
#[derive(Debug, PartialEq)]
enum CommandQueue {
    Serial,
    Navigation,
    Thumbnail,
}

fn command_queue(packet: &str) -> CommandQueue {
    if let Ok(frame) = serde_json::from_str::<serde_json::Value>(packet)
        && frame["operationId"] == "platform.views.invoke"
    {
        match frame["input"]["operationId"].as_str() {
            Some("capsules/open-note") => return CommandQueue::Navigation,
            Some("launcher/icon" | "files/icon") => return CommandQueue::Thumbnail,
            _ => {}
        }
    }
    CommandQueue::Serial
}

fn enqueue(queue: &SyncSender<Work>, call: HostCall) {
    if let Err(
        TrySendError::Full(Work::Command(call)) | TrySendError::Disconnected(Work::Command(call)),
    ) = queue.try_send(Work::Command(call))
    {
        call.reject("Busy");
    }
}

fn tray_labels(language: &str) -> [&'static str; 4] {
    if language == "zh" || language == "system" && crate::supervisor::system_language() == "zh" {
        [
            "恢复 Reeflat",
            "编辑工作台界面",
            "工作台设置",
            "退出 Reeflat",
        ]
    } else {
        [
            "Restore Reeflat",
            "Edit workbench",
            "Workbench settings",
            "Quit Reeflat",
        ]
    }
}
fn finish_tray(parent: HWND, command: i32) {
    unsafe {
        let _ = PostMessageW(Some(parent), WM_NULL, WPARAM(0), LPARAM(0));
    }
    match command {
        1 => notify(SHOW),
        2 => notify(EDIT),
        3 => notify(SETTINGS),
        4 => notify(WM_CLOSE),
        _ => {}
    }
}

fn tray_menu(parent: HWND, language: &str) -> windows::core::Result<()> {
    unsafe {
        let menu = CreatePopupMenu()?;
        let result = (|| {
            for (index, label) in tray_labels(language).into_iter().enumerate() {
                AppendMenuW(menu, MF_STRING, index + 1, &HSTRING::from(label))?
            }
            let mut point = windows::Win32::Foundation::POINT::default();
            GetCursorPos(&mut point)?;
            let _ = SetForegroundWindow(parent);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                parent,
                None,
            )
            .0;
            finish_tray(parent, command);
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
        let fullscreen = placement::fullscreen(hwnd);
        call.resolve(serde_json::json!({"maximized":maximized,"fullscreen":fullscreen,"focused":GetForegroundWindow()==hwnd}).to_string().into());
    }
}
fn admission(path: &std::path::Path) -> reeflat_core::workspace::Result<()> {
    if !path.is_absolute() || path.join("manifest.json").try_exists()? {
        return Err(Error("incompatible_root"));
    }
    if !path.join("database/format-workspace-2").is_file() {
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

fn selection_failure(path: &std::path::Path, reason: Error) -> &'static str {
    use std::io::ErrorKind;
    match path.read_dir().and_then(|mut rows| rows.next().transpose()) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => "permission_denied",
        Err(error) if error.kind() == ErrorKind::NotFound => "directory_unavailable",
        Ok(Some(_))
            if reason.0 == "unsupported_format"
                && matches!(path.join("reeflat.json").try_exists(), Ok(false)) =>
        {
            "non_empty_directory"
        }
        _ => "incompatible_root",
    }
}

fn prepare_space(
    path: &std::path::Path,
    index: &WorkspaceIndex,
) -> reeflat_core::workspace::Result<()> {
    if path.is_absolute() && path.is_dir() && path.read_dir()?.next().is_none() {
        let root = Root::open(path, Intent::Blank, Arc::new(WindowsCredentials))?;
        index.remember(path, &root.generation().space_id)
    } else {
        admission(path)
    }
}

fn pick_space(
    profile: &std::path::Path,
    selected: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    unsafe {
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
    let first = serde_json::json!({"picker":recent,"desktop":true,"safe":true,"mode":settings.appearance_mode(None).map_err(|e|e.0)?,"language":settings.language(None).map_err(|e|e.0)?,"spaceName":selected.and_then(|p|p.file_name()).unwrap_or_default().to_string_lossy(),"systemLanguage":crate::supervisor::system_language()});
    set_ui_sets(vec![nsh_base::registry()]);
    let parent = create_workbench()?;
    PRIMARY.store(parent.0 as usize, Ordering::Release);
    update_background(parent, first["mode"].as_str().unwrap_or("system"));
    let exe = std::env::current_exe()?;
    let view = Surface(AppView::new(
        Some(parent),
        AppOptions {
            app_id: WORKBENCH_ID.into(),
            title: "Reeflat".into(),
            asset_base: Some(AssetBase::Directory(exe.parent().ok_or("directory")?.join(
                option_env!("REEFLAT_DESKTOP_ASSET_DIRECTORY").unwrap_or("assets"),
            ))),
            data_dir: Some(profile.to_path_buf()),
            ..Default::default()
        },
    )?);
    view.0.set_ui_scale(settings::scale(profile));
    let channel = view.0.host();
    channel.set_params(serde_json::Map::from_iter([(
        "appearanceMode".to_string(),
        first["mode"].clone(),
    )]));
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
    let bundle = embedded_ui()?;
    view.0.load(bundle.into());
    PRIMARY_SURFACE.store(view.0.hwnd().0 as usize, Ordering::Release);
    unsafe {
        let _ = ShowWindow(parent, SW_SHOW);
        let _ = ShowWindow(view.0.hwnd(), SW_SHOW);
        notify(RESIZE);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.hwnd == parent && message.message == REFRESH_SYSTEM {
                view.0.set_appearance(Appearance::System);
                continue;
            }
            if message.hwnd == parent && message.message == RESIZE {
                fit_surface(parent);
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
                    _ => recent
                        .iter()
                        .find(|p| p.to_string_lossy() == action)
                        .cloned(),
                };
                let Some(path) = choice else {
                    call.resolve("".into());
                    continue;
                };
                if let Err(reason) = prepare_space(&path, &index) {
                    call.reject(selection_failure(&path, reason));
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
fn embedded_ui() -> Result<Bundle, String> {
    Bundle::source(include_str!("../../ui/dist/native/bundle.js").into())
        .with_capabilities_json(Some(include_str!("../../ui/dist/native/capabilities.json")))
}

fn verify_assets(root: &std::path::Path, digest: &str) -> std::io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    fn collect(
        root: &std::path::Path,
        dir: &std::path::Path,
        bytes: &mut Vec<u8>,
    ) -> std::io::Result<()> {
        let invalid = std::io::ErrorKind::InvalidData;
        if dir.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(invalid.into());
        }
        let mut entries = dir.read_dir()?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let meta = path.symlink_metadata()?;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(invalid.into());
            }
            if meta.is_dir() {
                collect(root, &path, bytes)?;
                continue;
            }
            let key = path
                .strip_prefix(root)
                .map_err(|_| invalid)?
                .to_str()
                .ok_or(invalid)?
                .replace('\\', "/");
            if key == ".reeflat-complete" {
                continue;
            }
            if !meta.is_file() || meta.len() > 64 << 20 || bytes.len() > 128 << 20 {
                return Err(invalid.into());
            }
            serde_json::to_writer(&mut *bytes, &(key, meta.len()))?;
            std::io::Read::read_to_end(
                &mut std::io::Read::take(std::fs::File::open(path)?, meta.len() + 1),
                bytes,
            )?;
        }
        Ok(())
    }
    let mut bytes = Vec::new();
    collect(root, root, &mut bytes)?;
    if reeflat_contract::sha256(bytes.as_slice()).ok().as_deref() != Some(digest)
        || std::fs::read_to_string(root.join(".reeflat-complete"))? != digest
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let dev = !cfg!(reeflat_release);
    if !dev
        && std::env::vars_os().any(|(name, _)| {
            let key = name.to_string_lossy().to_ascii_uppercase();
            key == "REEFLAT_SPACE"
                || key.starts_with("REEFLAT_PREVIEW_")
                || key.starts_with("REEFLAT_MARKET_PREVIEW_")
        })
    {
        return Err("development override in release".into());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--verify-assets")) {
        let root = std::env::args_os().nth(2).ok_or("assets")?;
        verify_assets(
            std::path::Path::new(&root),
            &std::env::args().nth(3).ok_or("digest")?,
        )?;
        return Ok(());
    }
    let edition = edition(&exe, dev);
    let profile =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("profile")?).join(match edition {
            "development" => "ReeflatDev",
            "installed" => "Reeflat",
            _ => "ReeflatPortable",
        });
    let notification_identity = notifications::Identity::for_edition(edition);
    let mut arguments = std::env::args_os().skip(1);
    let mut explicit = None;
    let mut choose = false;
    let mut click = None;
    while let Some(arg) = arguments.next() {
        if arg == "--workspace" {
            explicit = arguments.next().map(PathBuf::from)
        }
        if arg == "--choose-workspace" {
            choose = true
        }
        if arg == "--notification-server" {
            if let Some(identity) = &notification_identity {
                notifications::serve(&exe, &profile, identity)?;
            }
            return Ok(());
        }
        if arg == "--notification-token" {
            let Some(token) = arguments.next().and_then(|value| value.into_string().ok()) else {
                return Ok(());
            };
            click = Some(token);
        }
    }
    if let Some(token) = &click {
        let Some(directory) = notifications::workspace(&profile, token) else {
            return Ok(());
        };
        explicit = Some(directory);
        choose = false;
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
        WorkspaceIndex::open(&profile)
            .and_then(|index| prepare_space(&directory, &index))
            .map_err(|e| e.0)?;
    }
    if let Err(reason) = admission(&directory) {
        println!("admission {} {}", reason.0, reason.workspace_code());
        return Ok(());
    }
    std::fs::create_dir_all(&profile)?;
    let safe = std::env::args_os().any(|a| a == "--safe-mode");
    if crate::supervisor::dispatch(&directory, &profile, safe, click.as_deref())? {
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
        edition,
        directory.canonicalize()?.display()
    ));
    let root = match opened {
        Ok(root) => Arc::new(root),
        Err(reason) => {
            if reason.0 == "root_in_use" {
                let started = std::time::Instant::now();
                loop {
                    unsafe {
                        let mut after = None;
                        while let Ok(parent) = FindWindowExW(None, after, APP_CLASS, None) {
                            if !GetPropW(parent, &identity).is_invalid() {
                                if let Some(token) = &click {
                                    if !notifications::forward(parent, token) {
                                        return Err("notification activation busy".into());
                                    }
                                } else {
                                    PostMessageW(Some(parent), SHOW, WPARAM(0), LPARAM(0))?;
                                }
                                println!("activation forwarded");
                                return Ok(());
                            }
                            after = Some(parent);
                        }
                    }
                    if click.is_none() || started.elapsed() >= std::time::Duration::from_secs(6) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(75));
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
    let _ = reeflat_core::update::record_installation(&profile, 0);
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
    unsafe {
        OleInitialize(None)?;
    }
    if let Some(identity) = &notification_identity {
        notifications::enable(identity, &exe, &profile);
    }
    let host = Host::with_account(
        root,
        options,
        reeflat_core::workspace::catalog::builtin_packages().map_err(|e| e.0)?,
        Some(Arc::new(AccountHttp::default())),
    )
    .map_err(|e| e.0)?;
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
    let tray_name = notification_identity
        .as_ref()
        .map_or("Reeflat", |identity| identity.name);
    let mut tray = Tray::attach(parent, tray_name).ok();
    let (sender, requests) = sync_channel::<Work>(8);
    let (navigation, focus) = sync_channel::<Work>(0);
    let (thumbnails, icons) = sync_channel::<Work>(4);
    let scan = Arc::new(std::sync::Mutex::new(None));
    let start_worker = |requests: std::sync::mpsc::Receiver<Work>, read_only| {
        let service = host.clone();
        let session = scan.clone();
        std::thread::spawn(move || {
            let mut ctx = Context::default();
            ctx.read_only = read_only;

            for work in requests {
                let request = match work {
                    Work::Open(id, token) => {
                        notifications::resolve(&service, id, token);
                        continue;
                    }
                    Work::Command(call) => call,
                };
                if request.name() == "claimToast" {
                    let allowed = request
                        .data()
                        .as_str()
                        .is_some_and(|key| service.claim_desktop_toast(key).unwrap_or(false));
                    request.resolve(allowed.into());
                    continue;
                }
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
    let worker = start_worker(requests, false);
    let navigator = start_worker(focus, false);
    let thumbnail_worker = start_worker(icons, true);
    let http = reeflat_sync::listen_local(host.clone());
    let (update_requests, pending) = sync_channel::<(&'static str, HostCall)>(1);
    let controller = updater.clone();
    updater.enrich(&boot);
    let startup = Arc::downgrade(&host);
    let journal = updates.clone();
    let transfer = std::thread::spawn(move || {
        use std::time::{Duration, Instant};
        let mut confirmed = false;
        let mut next_check = Instant::now();
        loop {
            let delay = if confirmed {
                next_check.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(1)
            };
            match pending.recv_timeout(delay) {
                Ok((action, call)) => {
                    answer_update(&controller, action, call);
                    if action == "update.install" {
                        notify(INSTALL_RESULT)
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            if !confirmed
                && let Some((outcome, protection)) = startup
                    .upgrade()
                    .and_then(|service| service.confirm_update())
            {
                boot.finish(
                    &journal,
                    reeflat_contract::APP_VERSION,
                    outcome,
                    reeflat_contract::now_ms(),
                    edition,
                );
                controller.enrich(&boot);
                controller.protection(protection);
                confirmed = true;
            }
            if confirmed && Instant::now() >= next_check {
                next_check = Instant::now() + Duration::from_secs(60);
                if edition == "installed" {
                    let _ = controller.dispatch("update.auto", &serde_json::json!({}));
                }
            }
        }
    });
    let mut appearance = host
        .appearance_seed()
        .unwrap_or_else(|_| serde_json::json!({"safe":true}));
    update_background(parent, appearance["mode"].as_str().unwrap_or("system"));
    appearance["systemLanguage"] = serde_json::json!(crate::supervisor::system_language());
    appearance["desktop"] = true.into();
    appearance["spacePath"] = serde_json::json!(directory);
    appearance["spaceName"] =
        serde_json::json!(directory.file_name().unwrap_or_default().to_string_lossy());
    let mut window = Window {
        reminders_ready: Arc::default(),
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
        placement: WindowPlacement::prepare(parent, &profile),
        view: None,
        requests: sender,
        navigation,
        thumbnails,
        directory: profile.join("view").join(&generation.space_id),
    };
    let requested = click.as_deref().is_some_and(notifications::accept);
    let activate = activate_on_startup(
        requested,
        std::env::args_os().any(|arg| arg == "--background"),
    );
    window.show_workbench("restore", activate)?;
    if requested {
        notify(OPEN_REMINDER);
    }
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
                        window.deliver_reminder()?;
                        action = RETIRE_REPLY;
                    }
                }
                if matches!(action, SHOW | RESTORED) {
                    let gate = window.retirement.lock().unwrap();
                    if gate.busy() && !gate.hiding() {
                        continue;
                    }
                    let hiding = gate.hiding();
                    drop(gate);
                    if hiding {
                        window.complete_retirement(true);
                        continue;
                    }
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
                if action == OPEN_REMINDER {
                    window.deliver_reminder()?;
                    continue;
                }
                if matches!(
                    action,
                    RETIRE_REPLY | EXIT | HIDE | EDIT | SETTINGS | CHOOSE | SAFE | NORMAL | INSTALL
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
                        if window.placement.observe(parent) {
                            window.placement.save(&profile);
                        }
                        continue;
                    }
                    REMEMBER_PLACEMENT => {
                        window.placement.observe(parent);
                        window.placement.save(&profile);
                        continue;
                    }
                    REFRESH_SYSTEM => {
                        if let Some(view) = &window.view {
                            view.0.set_appearance(Appearance::System);
                        }
                        continue;
                    }
                    REFIT_PLACEMENT => {
                        window.placement.refit(parent);
                        window.placement.observe(parent);
                        window.placement.save(&profile);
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
                            let scale = settings::scale(&profile);
                            placement::set_zoom(scale);
                            view.0.set_ui_scale(scale);
                            notify(RESIZE);
                        }
                        continue;
                    }
                    HIDE => {
                        let _ = ShowWindow(parent, SW_HIDE);
                        window.view = None;
                        host.suspend_views();
                        continue;
                    }
                    TRAY_MENU => {
                        let language = reeflat_core::workspace::ApplicationSettings::open(&profile)
                            .and_then(|settings| settings.language(None))
                            .unwrap_or_else(|_| "system".into());
                        let _ = tray_menu(parent, &language);
                        continue;
                    }
                    TASKBAR => {
                        drop(tray.take());
                        tray = Tray::attach(parent, tray_name).ok();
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
    window.placement.observe(parent);
    window.placement.save(&profile);
    drop(tray);
    drop(window);
    http.shutdown();
    transfer.join().map_err(|_| "transfer failed")?;
    let commands = worker.join();
    thumbnail_worker.join().map_err(|_| "icon worker failed")?;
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
            .env_remove("REEFLAT_SPACE")
            .arg("--workspace")
            .arg(directory)
            .spawn()?;
    }
    Ok(())
}

fn activate_on_startup(has_requested_notification: bool, background: bool) -> bool {
    has_requested_notification || !background
}

#[cfg(test)]
mod navigation_tests {
    #[test]
    fn embedded_ui_has_no_update_source_and_rejects_extra_assets() {
        use super::*;
        let bundle = embedded_ui().unwrap();
        assert!(bundle.updater_config.is_none());
        assert!(bundle.package.is_none());
        assert!(bundle.extensions.is_empty());
        assert!(bundle.trial.is_none());
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let digest = reeflat_contract::sha256(std::io::empty()).unwrap();
        std::fs::write(root.join(".reeflat-complete"), &digest).unwrap();
        verify_assets(root, &digest).unwrap();
        for name in ["bundle.js", "nsh-updater.json", "staged.nshpkg"] {
            let path = root.join(name);
            std::fs::write(&path, b"{}").unwrap();
            assert!(verify_assets(root, &digest).is_err());
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn directory_errors_require_positive_evidence() {
        use super::*;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let classify =
            |root: &std::path::Path| selection_failure(root, Error("unsupported_format"));
        assert_eq!(classify(path), "incompatible_root");
        assert_eq!(classify(&path.join("missing")), "directory_unavailable");
        std::fs::write(path.join("notes.txt"), b"notes").unwrap();
        assert_eq!(classify(path), "non_empty_directory");
        std::fs::write(path.join("reeflat.json"), b"").unwrap();
        assert_eq!(classify(path), "incompatible_root");
    }

    #[test]
    fn workbench_frame_and_icons() {
        use super::*;
        unsafe {
            let parent = create_workbench().unwrap();
            let mut bounds = RECT::default();
            GetWindowRect(parent, &mut bounds).unwrap();
            let mut limits = MINMAXINFO::default();
            SendMessageW(
                parent,
                WM_GETMINMAXINFO,
                None,
                Some(LPARAM(std::ptr::from_mut(&mut limits) as isize)),
            );
            let dpi = GetDpiForWindow(parent).max(96);
            assert_eq!(limits.ptMinTrackSize.x, (760 * dpi).div_ceil(96) as i32);
            assert_eq!(limits.ptMinTrackSize.y, (540 * dpi).div_ceil(96) as i32);
            assert_ne!(GetClassLongPtrW(parent, GCLP_HBRBACKGROUND), 0);
            let mut origin = windows::Win32::Foundation::POINT::default();
            assert!(windows::Win32::Graphics::Gdi::ClientToScreen(parent, &mut origin).as_bool());
            assert_eq!(origin.y, bounds.top);
            let point = |y: i32| {
                let x = (bounds.left + bounds.right) / 2;
                LPARAM((((y as u16 as u32) << 16) | x as u16 as u32) as isize)
            };
            let hit = |y| SendMessageW(parent, WM_NCHITTEST, None, Some(point(y))).0;
            assert_eq!(hit(bounds.top + 1), HTTOP as isize);
            assert_eq!(hit(bounds.top + 48), HTCLIENT as isize);
            for (kind, index) in [(ICON_BIG, GCLP_HICON), (ICON_SMALL, GCLP_HICONSM)] {
                let class_icon = GetClassLongPtrW(parent, index);
                let instance_icon =
                    SendMessageW(parent, WM_GETICON, Some(WPARAM(kind as usize)), None);
                assert_ne!(class_icon, 0);
                assert_eq!(instance_icon.0 as usize, class_icon);
            }
            let child = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                WS_CHILD,
                0,
                0,
                900,
                700,
                Some(parent),
                None,
                None,
                None,
            )
            .unwrap();
            PRIMARY.store(parent.0 as usize, Ordering::Release);
            PRIMARY_SURFACE.store(child.0 as usize, Ordering::Release);
            let propose = |width, height| {
                let mut proposal = NCCALCSIZE_PARAMS::default();
                proposal.rgrc[0] = RECT {
                    left: 100,
                    top: 100,
                    right: 100 + width,
                    bottom: 100 + height,
                };
                let mut position = WINDOWPOS::default();
                proposal.lppos = &mut position;
                SendMessageW(
                    parent,
                    WM_NCCALCSIZE,
                    Some(WPARAM(1)),
                    Some(LPARAM(std::ptr::from_mut(&mut proposal) as isize)),
                );
                let mut client = RECT::default();
                GetClientRect(child, &mut client).unwrap();
                (client.right, client.bottom)
            };
            let grown = propose(1200, 840);
            assert!(grown.0 > 1100 && grown.1 > 800);
            assert_eq!(propose(800, 600), grown);
            fit_surface(parent);
            let mut actual = RECT::default();
            let mut client = RECT::default();
            GetClientRect(child, &mut actual).unwrap();
            GetClientRect(parent, &mut client).unwrap();
            assert_eq!(actual, client);
            use windows::Win32::Graphics::Gdi::{
                CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, GetDC, GetPixel, ReleaseDC,
                SelectObject,
            };
            let screen = GetDC(None);
            let sample = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, 2, 2);
            let original = SelectObject(sample, bitmap.into());
            for (mode, sample_color) in [("dark", 0x161414), ("light", 0xf7f5f5)] {
                assert_eq!(canvas_color(mode), COLORREF(sample_color));
                update_background(parent, mode);
                assert_ne!(paint_canvas(parent, sample, &client), 0);
                assert_eq!(GetPixel(sample, 1, 1), canvas_color(mode));
            }
            let _ = SelectObject(sample, original);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(sample);
            let _ = ReleaseDC(None, screen);
            for command in [0, 1] {
                finish_tray(parent, command);
                let mut message = MSG::default();
                let mut wake = false;
                while PeekMessageW(&mut message, Some(parent), 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_NULL {
                        wake = true;
                        break;
                    }
                }
                assert!(wake);
                assert_eq!(
                    PeekMessageW(&mut message, Some(parent), SHOW, SHOW, PM_REMOVE).as_bool(),
                    command == 1
                );
            }
            PRIMARY_SURFACE.store(0, Ordering::Release);
            PRIMARY.store(0, Ordering::Release);
            DestroyWindow(parent).unwrap();
        }
    }

    #[test]
    fn localized_tray_commands_keep_the_same_order() {
        assert_eq!(
            super::tray_labels("en"),
            [
                "Restore Reeflat",
                "Edit workbench",
                "Workbench settings",
                "Quit Reeflat"
            ]
        );
        assert_eq!(
            super::tray_labels("zh"),
            [
                "恢复 Reeflat",
                "编辑工作台界面",
                "工作台设置",
                "退出 Reeflat"
            ]
        );
    }
    #[test]
    fn only_an_explicit_background_open_without_a_notification_defers_focus() {
        assert!(!super::activate_on_startup(false, true));
        assert!(super::activate_on_startup(false, false));
        assert!(super::activate_on_startup(true, true));
        assert!(super::activate_on_startup(true, false));
    }

    use super::*;

    #[test]
    fn separate_thumbnail_reads_and_capsule_navigation_only() {
        let packet = |action: &str, operation: &str| {
            serde_json::json!({"operationId":action,"input":{"operationId":operation}}).to_string()
        };
        let invoke = "platform.views.invoke";
        let open = "capsules/open-note";
        assert_eq!(
            command_queue(&packet(invoke, open)),
            CommandQueue::Navigation
        );
        for icon in ["launcher/icon", "files/icon"] {
            assert_eq!(
                command_queue(&packet(invoke, icon)),
                CommandQueue::Thumbnail
            );
        }
        for invalid in [
            packet("platform.views.interact", open),
            packet("platform.views.navigation.claim", open),
            packet(invoke, "capsules/open-link"),
            packet(invoke, "launcher/set-icon"),
            packet("platform.views.interact", "files/icon"),
            packet(invoke, "capsules/open-note "),
            packet(invoke, "notes/open-source-note"),
            "{".into(),
        ] {
            assert_eq!(command_queue(&invalid), CommandQueue::Serial);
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
