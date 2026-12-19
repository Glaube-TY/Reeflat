use nsh_platform_windows::{AppOptions, AppView, Bundle, set_ui_sets};
use reeflat_contract::account::AccountSummary;
use reeflat_core::{
    Space,
    maintenance::Event,
    plugin::{Approval, Package},
};
use reeflat_desktop::issuer::AccountStore;
use reeflat_sync::{Config, Engine};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Ole::OleInitialize},
        UI::{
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

struct Tray(NOTIFYICONDATAW);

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
const DESKTOP: u32 = WM_APP + 4;
const RESIZE: u32 = WM_APP + 5;
const EXTENSION: u32 = WM_APP + 6;
const RETIRE: u32 = WM_APP + 7;
const TASKBAR: u32 = WM_APP + 8;
const SAFE: u32 = WM_APP + 9;
const NORMAL: u32 = WM_APP + 10;
static EXPLORER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PRIMARY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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
            TRAY_EVENT if lparam.0 as u32 == WM_LBUTTONUP => notify(SHOW),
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

struct Startup(HWND);

impl Startup {
    fn open() -> windows::core::Result<Self> {
        unsafe {
            let splash = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Reeflat    ·    正在打开空间"),
                WS_POPUP | WS_VISIBLE,
                100,
                100,
                300,
                64,
                None,
                None,
                None,
                None,
            )?;
            Ok(Self(splash))
        }
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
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
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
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

use nsh_engine::{HostCall, Policy, parse_capabilities};
use nsh_platform_windows::{AssetBase, Limits};
use serde_json::{Map, Value};
use std::{
    rc::Rc,
    sync::{
        Mutex,
        mpsc::{Receiver, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{Graphics::Gdi::*, UI::HiDpi::*},
    core::{HSTRING, PCWSTR},
};

fn desktop_surface(anchor: HWND) -> windows::core::Result<HWND> {
    unsafe {
        let mut top = None;
        let shell = loop {
            let next = FindWindowExW(None, top, None, None)?;
            if let Ok(folder) = FindWindowExW(Some(next), None, w!("SHELLDLL_DefView"), None) {
                let class = [w!("Progman"), w!("WorkerW")];
                let mut name = [0u16; 64];
                GetClassNameW(next, &mut name);
                if class
                    .iter()
                    .any(|item| item.as_wide() == PCWSTR(name.as_ptr()).as_wide())
                {
                    break folder;
                }
            }
            top = Some(next);
        };
        let panel = CreateWindowExW(
            WS_EX_NOACTIVATE,
            APP_CLASS,
            w!("Reeflat panel"),
            WS_CHILD | WS_CLIPCHILDREN,
            0,
            0,
            1,
            1,
            Some(shell),
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        position_panel(anchor, panel)?;
        Ok(panel)
    }
}

unsafe fn position_panel(anchor: HWND, panel: HWND) -> windows::core::Result<()> {
    unsafe {
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(
            MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
        .ok()?;
        let area = monitor.rcWork;
        let scale = GetDpiForWindow(anchor) as i32;
        let width = (480 * scale / 96).min(area.right - area.left);
        let height = (740 * scale / 96).min(area.bottom - area.top);
        let mut origin = windows::Win32::Foundation::POINT {
            x: area.right - width,
            y: area.top,
        };
        ScreenToClient(GetParent(panel)?, &mut origin).ok()?;
        SetWindowPos(
            panel,
            Some(HWND_TOP),
            origin.x,
            origin.y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    }
}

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

struct Guest {
    surface: Surface,
    reply: Arc<Mutex<Option<HostCall>>>,
    started: Instant,
}
impl Drop for Guest {
    fn drop(&mut self) {
        if let Some(call) = self.reply.lock().unwrap().take() {
            call.resolve("插件超时或异常".into());
        }
    }
}

struct Host {
    parent: HWND,
    directory: PathBuf,
    desktop: Option<HWND>,
    view: Option<Surface>,
    guest: Option<Guest>,
    session: Arc<Mutex<Map<String, Value>>>,
    commands: SyncSender<HostCall>,
    requests: SyncSender<HostCall>,
    space: Arc<Engine>,
    account: AccountSummary,
    safe: bool,
    ready: Arc<AtomicBool>,
    launched: Instant,
}

impl Host {
    fn resize(&self) {
        let Some(view) = &self.view else { return };
        let mut rect = RECT::default();
        unsafe {
            let root = self.desktop.unwrap_or(self.parent);
            if GetClientRect(root, &mut rect).is_err() {
                return;
            }
            let split = if let Some(guest) = &self.guest {
                let _ = MoveWindow(
                    guest.surface.0.hwnd(),
                    0,
                    rect.bottom - 128,
                    rect.right,
                    128,
                    true,
                );
                128
            } else {
                0
            };
            let _ = MoveWindow(
                view.0.hwnd(),
                0,
                0,
                rect.right,
                (rect.bottom - split).max(1),
                true,
            );
        }
    }

    fn release(&mut self) {
        self.guest = None;
        self.view = None;
        self.ready.store(false, Ordering::Release);
        if let Some(panel) = self.desktop.take() {
            unsafe {
                let _ = DestroyWindow(panel);
            }
        }
    }

    fn mount(&mut self, desktop: bool) -> Result<(), Box<dyn std::error::Error>> {
        self.launched = Instant::now();
        self.release();
        if desktop {
            match desktop_surface(self.parent) {
                Ok(panel) => self.desktop = Some(panel),
                Err(error) => eprintln!("Desktop surface unavailable: {error}"),
            }
        }
        let embedded = self.desktop.is_some();
        let root = self.desktop.unwrap_or(self.parent);
        let assets = std::env::current_exe()?
            .parent()
            .ok_or("Executable directory")?
            .join("assets");
        let view = AppView::new(
            Some(root),
            AppOptions {
                app_id: "app.reeflat.workbench".into(),
                title: "Reeflat".into(),
                asset_base: Some(AssetBase::Directory(assets)),
                data_dir: Some(self.directory.join("view")),
                ..Default::default()
            },
        )?;
        let channel = view.host();
        let mut params = self.session.lock().unwrap().clone();
        params.insert("desktop".into(), Value::Bool(embedded));
        params.insert("safe".into(), Value::Bool(self.safe));
        params.insert("account".into(), serde_json::json!(self.account));
        channel.set_params(params);
        let saved = self.session.clone();
        channel.handle("session", move |call| {
            if let Some(value) = call.data().as_object() {
                *saved.lock().unwrap() = value.clone();
            }
        });
        let launched = self.launched;
        self.ready = Arc::new(AtomicBool::new(false));
        let ready = self.ready.clone();
        channel.handle("ready", move |call| {
            #[cfg(feature = "adapter-proof")]
            if let Some(event) = call.data().as_str() {
                if event == "peer" {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(950));
                        call.resolve(
                            format!("\n## 预览 {}", launched.elapsed().as_millis()).into(),
                        );
                    });
                    return;
                }
                if event == "isolate" {
                    std::thread::spawn(move || {
                        call.resolve(reeflat_runner::verify_isolation().into())
                    });
                    return;
                }
                if let Some(metric) = event
                    .strip_prefix("proof:")
                    .filter(|value| value.len() <= 128)
                {
                    println!("proof {} {metric}", launched.elapsed().as_millis());
                    return;
                }
            }
            if !ready.swap(true, Ordering::AcqRel) {
                println!(
                    "ready {} {} {}",
                    launched.elapsed().as_millis(),
                    embedded,
                    call.data()
                );
            }
        });
        let requests = self.requests.clone();
        channel.handle("reading", move |call| enqueue(&requests, call));
        channel.handle("desktop", move |_| notify(DESKTOP));
        let commands = self.commands.clone();
        channel.handle("extension", move |call| {
            if call.data().as_str() == Some("close") {
                notify(RETIRE);
                return;
            }
            enqueue(&commands, call);
            notify(EXTENSION);
        });
        let bundle = Bundle::source(include_str!("../../ui/dist/native/bundle.js").into())
            .with_capabilities_json(Some(include_str!("../../ui/dist/native/capabilities.json")))?;
        view.load(bundle.into());
        self.view = Some(Surface(view));
        self.resize();
        unsafe {
            let _ = ShowWindow(self.parent, if embedded { SW_HIDE } else { SW_RESTORE });
            if !embedded {
                let _ = SetForegroundWindow(self.parent);
            }
            let _ = ShowWindow(self.view.as_ref().unwrap().0.hwnd(), SW_SHOW);
        }
        Ok(())
    }

    fn extension(&mut self, call: HostCall) -> Result<(), Box<dyn std::error::Error>> {
        if !self.space.ready() {
            call.reject("Synchronizing");
            return Ok(());
        }
        self.guest = None;
        #[cfg(feature = "adapter-proof")]
        if call.data().as_str() == Some("text-tools") && !self.safe {
            return self.attach(
                call,
                include_str!("../../ui/dist/guest/bundle.js").to_owned(),
                true,
            );
        }
        let Some(folder) = std::env::var_os("REEFLAT_PLUGIN") else {
            call.reject("Unavailable");
            return Ok(());
        };
        let plugin = {
            let space = self.space.lock()?;
            let approval = call
                .data()
                .get("fingerprint")
                .and_then(Value::as_str)
                .map(Approval::Confirm)
                .unwrap_or(Approval::Check);
            match space.plugin(std::path::Path::new(&folder), approval) {
                Ok(Package::Trusted(plugin)) => {
                    let _ = space.record_event(Event::Approved, self.account);
                    println!("guest trusted");
                    plugin
                }
                Ok(Package::Pending(fingerprint)) => {
                    let _ = space.record_event(Event::ApprovalRequired, self.account);
                    call.resolve(serde_json::json!({"fingerprint":fingerprint}));
                    return Ok(());
                }
                Err(_) if self.safe => {
                    let _ = space.record_event(Event::ThirdPartyBlocked, self.account);
                    println!("safe mode blocked guest");
                    call.resolve("安全模式已停用第三方插件".into());
                    return Ok(());
                }
                Err(_) => {
                    let _ = space.record_event(Event::InvalidSignature, self.account);
                    call.reject("Invalid signature");
                    return Ok(());
                }
            }
        };
        self.attach(call, plugin.native, false)
    }

    fn attach(
        &mut self,
        call: HostCall,
        source: String,
        specimen: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let caps = parse_capabilities(if specimen {
            r#"{"host":["result"]}"#
        } else {
            r#"{"host":["reading","result"]}"#
        })?;
        let bundle = Bundle::source(source).with_policy(Policy {
            harden: true,
            declared: Some(caps.clone()),
            granted: Some(caps),
        });
        let view = AppView::new(
            Some(self.desktop.unwrap_or(self.parent)),
            AppOptions {
                app_id: "app.reeflat.guest".into(),
                data_dir: Some(self.directory.join("guest")),
                limits: Limits {
                    memory_bytes: 24 << 20,
                    stack_bytes: 512 << 10,
                    load_budget: Duration::from_millis(450),
                    call_budget: Duration::from_millis(120),
                    max_nodes: 1500,
                    max_canvas_ops: 4096,
                    max_op_values: 65536,
                },
                ..Default::default()
            },
        )?;
        let summary = self.space.lock().unwrap().plugin_summary();
        let used = AtomicBool::new(false);
        view.host().handle("reading", move |request| {
            if specimen
                || request.data().as_str() != Some("summary")
                || used.swap(true, Ordering::AcqRel)
            {
                println!("guest denied");
                request.reject("Denied");
            } else if let Ok(total) = summary {
                request.resolve(total.into())
            } else {
                request.reject("Unavailable")
            }
        });
        let reply = Arc::new(Mutex::new(Some(call)));
        let receipt = reply.clone();
        view.host().handle("result", move |result| {
            if let Some(text) = result.data().as_str().filter(|value| value.len() <= 256)
                && let Some(request) = receipt.lock().unwrap().take()
            {
                println!("guest answered");
                request.resolve(text.into());
            }
        });
        let started = Instant::now();
        view.load(bundle.into());
        unsafe {
            let _ = ShowWindow(view.hwnd(), SW_SHOW);
        }
        self.guest = Some(Guest {
            surface: Surface(view),
            reply,
            started,
        });
        self.resize();
        Ok(())
    }

    fn tick(&mut self) {
        if let Some(guest) = &self.guest
            && guest.started.elapsed() >= Duration::from_millis(950)
            && guest.reply.lock().unwrap().is_some()
        {
            println!("guest expired");
            self.guest = None;
            self.resize();
        }
    }
}

fn enqueue(queue: &SyncSender<HostCall>, call: HostCall) {
    if let Err(TrySendError::Full(call) | TrySendError::Disconnected(call)) = queue.try_send(call) {
        call.reject("Busy");
    }
}

fn maintenance(
    engine: &Engine,
    command: &str,
    directory: &std::path::Path,
    account: AccountSummary,
) -> Result<Value, reeflat_contract::Fault> {
    if !engine.ready() {
        return Err(reeflat_contract::Fault::Busy);
    }
    let space = engine.lock()?;
    match command {
        "diagnostics" => {
            let filename = format!("diagnostics-{}.json", reeflat_contract::ordered_id()?);
            space.export_diagnostics(&directory.join(&filename), account)?;
            println!("diagnostics exported");
            Ok(Value::String(filename))
        }
        "restart-safe" | "restart-normal" => {
            notify(if command == "restart-safe" {
                SAFE
            } else {
                NORMAL
            });
            Ok(Value::Bool(true))
        }
        theme if theme.starts_with("theme:") => {
            let Some(folder) = std::env::var_os("REEFLAT_THEME") else {
                return Ok(Value::Null);
            };
            let approval = Approval::Confirm(&theme[6..]);
            match space.theme(std::path::Path::new(&folder), approval)? {
                Package::Trusted(theme) => Ok(serde_json::json!({"accent":theme.accent})),
                Package::Pending(fingerprint) => Ok(serde_json::json!({"fingerprint":fingerprint})),
            }
        }
        _ => Err(reeflat_contract::Fault::Invalid),
    }
}

fn serve(
    space: Arc<Engine>,
    requests: Receiver<HostCall>,
    directory: PathBuf,
    account: AccountSummary,
) {
    for call in requests {
        let Some(message) = call.data().as_str().filter(|message| message.len() <= 4096) else {
            call.reject("Invalid request");
            continue;
        };
        let result = if let Some(command) = message.strip_prefix("maintenance:") {
            match maintenance(&space, command, &directory, account) {
                Ok(value) => value.to_string(),
                Err(_) => {
                    call.reject("Maintenance unavailable");
                    continue;
                }
            }
        } else {
            space.dispatch(message)
        };
        call.resolve(result.into());
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(std::env::var_os("REEFLAT_SPACE").ok_or("Set REEFLAT_SPACE")?);
    let probe = std::env::args().any(|arg| arg == "--smoke");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    let opened = Space::open(&directory);
    let identity = HSTRING::from(format!("Reeflat.{}", directory.canonicalize()?.display()));
    if opened.is_err() {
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
    let opened = opened?;
    let store = AccountStore::for_space(&opened.manifest().space_id);
    if std::env::args().any(|arg| arg == "--account-login") {
        use std::io::Read;
        let login = serde_json::from_reader(std::io::stdin().lock().take(8192))
            .map_err(|_| "Invalid login input")?;
        store?.login(login)?;
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--refresh-account-keys") {
        store?.refresh_keys()?;
        return Ok(());
    }
    let account = store.map(|value| value.summary()).unwrap_or_default();
    let mode = std::env::args().find_map(|arg| match arg.as_str() {
        "--safe-mode" => Some(true),
        "--normal-mode" => Some(false),
        _ => None,
    });
    let safe = opened.begin_boot(mode)?;
    let _ = opened.record_event(Event::Startup, account);
    println!("safe-mode={safe}");
    let space = Engine::start(opened, Config::environment()?)?;
    let startup = Startup::open()?;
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
        SetTimer(Some(parent), 2, 200, None);
    }
    let mut tray = Tray::attach(parent).ok();
    let (sender, requests) = sync_channel(8);
    let active = space.clone();
    let root = directory.clone();
    let worker = std::thread::spawn(move || serve(active, requests, root, account));
    let (commands, events) = sync_channel(1);
    let mut host = Host {
        parent,
        directory,
        space,
        safe,
        account,
        view: None,
        desktop: None,
        guest: None,
        requests: sender,
        commands,
        session: Default::default(),
        ready: Default::default(),
        launched: Instant::now(),
    };
    host.mount(false)?;
    drop(startup);
    let mut last_job = Instant::now();
    let mut restart = None;
    unsafe {
        if probe {
            SetTimer(Some(parent), 1, 3500, None);
        }
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => break,
                _ => {}
            }
            if message.hwnd == parent {
                match message.message {
                    SAFE | NORMAL => {
                        restart = Some(if message.message == SAFE {
                            "--safe-mode"
                        } else {
                            "--normal-mode"
                        });
                        DestroyWindow(parent)?;
                        continue;
                    }
                    SHOW => {
                        if host.view.is_none() || host.desktop.is_some() {
                            host.mount(false)?;
                        }
                        let _ = ShowWindow(parent, SW_RESTORE);
                        let _ = SetForegroundWindow(parent);
                        continue;
                    }
                    HIDE if tray.is_some() && host.desktop.is_none() => {
                        let _ = ShowWindow(parent, SW_HIDE);
                        host.release();
                        println!("tray released");
                        continue;
                    }
                    DESKTOP => {
                        host.mount(host.desktop.is_none())?;
                        continue;
                    }
                    RESIZE => {
                        if let Some(panel) = host.desktop {
                            let _ = position_panel(parent, panel);
                        }
                        host.resize();
                        continue;
                    }
                    EXTENSION => {
                        if let Ok(call) = events.try_recv()
                            && host.view.is_some()
                            && let Err(error) = host.extension(call)
                        {
                            eprintln!("Guest failed: {error}");
                        }
                        continue;
                    }
                    RETIRE => {
                        host.guest = None;
                        host.resize();
                        continue;
                    }
                    TASKBAR => {
                        tray = None;
                        drop(tray);
                        tray = Tray::attach(parent).ok();
                        if host.desktop.is_some() {
                            host.mount(true)?;
                        }
                        if tray.is_none() && host.view.is_none() {
                            host.mount(false)?;
                        }
                        continue;
                    }
                    WM_TIMER if probe && message.wParam.0 == 1 => {
                        DestroyWindow(parent)?;
                        continue;
                    }
                    WM_TIMER if message.wParam.0 == 2 => {
                        host.tick();
                        if host.view.is_none()
                            && host.space.ready()
                            && last_job.elapsed() >= Duration::from_secs(5)
                        {
                            let result = host.space.lock().unwrap().plugin_summary();
                            println!("headless aggregate {}", result.is_ok());
                            last_job = Instant::now();
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if probe && !host.ready.load(Ordering::Acquire) {
        return Err("View not ready".into());
    }
    host.release();
    host.space.shutdown();
    let engine = host.space.clone();
    drop(host);
    worker.join().map_err(|_| "Worker failed")?;
    {
        let space = engine.lock()?;
        let _ = space.record_event(Event::Shutdown, account);
        space.clean_exit()?;
    }
    drop(engine);
    if let Some(mode) = restart {
        std::process::Command::new(std::env::current_exe()?)
            .arg(mode)
            .spawn()?;
    }
    Ok(())
}
