use nsh_platform_windows::{AppOptions, AppView, Bundle, set_ui_sets};
use reeflat_core::Space;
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

unsafe extern "system" fn window(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            TRAY_EVENT if lparam.0 as u32 == WM_LBUTTONUP => {
                let _ = ShowWindow(parent, SW_RESTORE);
                let _ = SetForegroundWindow(parent);
                LRESULT(0)
            }
            WM_SIZE => {
                if let Ok(child) = GetWindow(parent, GW_CHILD) {
                    let mut bounds = RECT::default();
                    if GetClientRect(parent, &mut bounds).is_ok() {
                        let _ = MoveWindow(child, 0, 0, bounds.right, bounds.bottom, true);
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(parent, message, wparam, lparam),
        }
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

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(std::env::var_os("REEFLAT_SPACE").ok_or("Set REEFLAT_SPACE")?);
    let probe = std::env::args().any(|arg| arg == "--smoke");
    unsafe { OleInitialize(None)? };
    let startup = Startup::open()?;
    let mut space = Space::open(&directory).map_err(|fault| format!("Open space: {fault:?}"))?;
    set_ui_sets(vec![nsh_base::registry()]);
    let parent = create_workbench()?;
    let _tray = Tray::attach(parent).ok();
    let view = AppView::new(
        Some(parent),
        AppOptions {
            app_id: "app.reeflat.workbench".into(),
            title: "Reeflat".into(),
            data_dir: Some(directory.join("view")),
            ..Default::default()
        },
    )?;
    let (sender, receiver) = sync_channel(8);
    view.host().handle("reading", move |call| {
        if let Err(error) = sender.try_send(call) {
            match error {
                std::sync::mpsc::TrySendError::Full(call)
                | std::sync::mpsc::TrySendError::Disconnected(call) => call.reject("Busy"),
            }
        }
    });
    let ready = Arc::new(AtomicBool::new(false));
    let confirmed = ready.clone();
    let worker = std::thread::spawn(move || {
        for call in receiver {
            let Some(message) = call.data().as_str().filter(|message| message.len() <= 4096) else {
                call.reject("Invalid request");
                continue;
            };
            let result = space.dispatch(message);
            confirmed.store(result.starts_with(r#"{"Ok":"#), Ordering::Release);
            call.resolve(result.into());
        }
    });
    let bundle = Bundle::source(include_str!("../../ui/dist/native/bundle.js").into())
        .with_capabilities_json(Some(include_str!("../../ui/dist/native/capabilities.json")))?;
    view.load(bundle.into());
    drop(startup);
    unsafe {
        let _ = ShowWindow(parent, SW_SHOW);
        let _ = ShowWindow(view.hwnd(), SW_SHOW);
        SendMessageW(parent, WM_SIZE, None, None);
        if probe && SetTimer(Some(parent), 1, 3500, None) == 0 {
            return Err("Probe timer unavailable".into());
        }
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => break,
                _ => {}
            }
            if probe
                && message.hwnd == parent
                && message.message == WM_TIMER
                && message.wParam.0 == 1
            {
                DestroyWindow(parent)?;
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    view.host().remove_handler("reading");
    view.stop();
    worker.join().map_err(|_| "Core worker failed")?;
    if probe {
        if !ready.load(Ordering::Acquire) {
            return Err("No successful reading request".into());
        }
        println!("AppView reading request completed");
    }
    Ok(())
}
