use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    env, fs,
    io::{self, BufRead, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    process::{Command, Stdio},
    ptr::{null, null_mut},
    sync::{OnceLock, mpsc},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::GetUserDefaultLocaleName,
    Graphics::Gdi::*,
    System::{DataExchange::*, Memory::*, Registry::*},
    System::{LibraryLoader::GetModuleHandleW, Threading::*},
    UI::{
        Accessibility::NotifyWinEvent,
        Controls::{DRAWITEMSTRUCT, WM_MOUSELEAVE},
        HiDpi::*,
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

mod paint;
use paint::Appearance;

static GUARDED: OnceLock<bool> = OnceLock::new();
const ROLE: &str = "REEFLAT_WORKBENCH_PARENT";
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Commands {
    generation: u64,
    actions: [&'static str; 4],
    closable: bool,
    selected: Option<&'static str>,
    busy: bool,
}

impl Commands {
    fn id(&self, slot: usize) -> usize {
        256 + (self.generation % 16000) as usize * 4 + slot
    }

    fn select(&mut self, slot: usize, id: usize) {
        if id == self.id(slot) && !self.actions[slot].is_empty() {
            self.accept(self.actions[slot]);
        }
    }

    fn accept(&mut self, action: &'static str) {
        if !self.busy && self.selected.is_none() && (action != "close" || self.closable) {
            self.selected = Some(action);
        }
    }

    fn take(&mut self) -> Option<&'static str> {
        let action = self.selected.take()?;
        self.busy = true;
        Some(action)
    }
}

fn transfer_text(bytes: u64, records: u64, zh: bool) -> String {
    if bytes == 0 && records == 0 {
        return String::new();
    }
    let unit = if zh { "条已应用" } else { "applied" };
    let size = match bytes {
        0..1024 => format!("{bytes} B"),
        _ => {
            let (base, name) = match bytes {
                0..1048576 => (1024, "KiB"),
                1048576..1073741824 => (1048576, "MiB"),
                _ => (1073741824, "GiB"),
            };
            let hundredths = (u128::from(bytes) * 100 + base / 2) / base;
            format!(
                "{}.{:02} {name} ({bytes} B)",
                hundredths / 100,
                hundredths % 100
            )
        }
    };
    let transfer = format!("{size} · {records} {unit}");
    if transfer.len() > 54 {
        format!("{size}\n{records} {unit}")
    } else {
        transfer
    }
}

pub fn guarded() -> bool {
    *GUARDED.get().unwrap_or(&false)
}

pub fn report(event: &str) {
    if guarded() {
        let mut pipe = io::stdout().lock();
        let _ = writeln!(pipe, "reeflat:{event}");
        let _ = pipe.flush();
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    key: WPARAM,
    value: LPARAM,
) -> LRESULT {
    unsafe {
        let Some(screen) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Screen).as_ref()
        else {
            return DefWindowProcW(window, message, key, value);
        };
        match message {
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                screen.refresh();
                return DefWindowProcW(window, message, key, value);
            }
            WM_DRAWITEM if value != 0 => {
                if screen.draw(&*(value as *const DRAWITEMSTRUCT)) {
                    return 1;
                }
                return DefWindowProcW(window, message, key, value);
            }
            WM_COMMAND => screen.clicked(key, value as HWND),
            WM_CLOSE => {
                if IsWindowVisible(window) != 0 {
                    let mut commands = screen.commands.get();
                    commands.accept("close");
                    screen.commands.set(commands);
                }
            }
            WM_DPICHANGED => {
                if let Some(suggested) = (value as *const RECT).as_ref()
                    && let Ok(area) =
                        work_area(MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST))
                {
                    let _ = screen.layout((key & 0xffff) as u32, area, Some(*suggested));
                }
            }
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                GetClientRect(window, &mut rect);
                return FillRect(key as _, &rect, screen.background(key as _)) as isize;
            }
            WM_CTLCOLORSTATIC => {
                SetTextColor(
                    key as _,
                    screen.appearance.get().text(value as HWND == screen.totals),
                );
                SetBkMode(key as _, TRANSPARENT as i32);
                return screen.background(key as _) as isize;
            }
            _ => return DefWindowProcW(window, message, key, value),
        }
        0
    }
}

const WIDTH: i32 = 520;
const HEIGHT: i32 = 264;

fn scaled(dip: i32, dpi: u32) -> i32 {
    (dip * dpi as i32 + 48) / 96
}

fn button_row(actions: [&str; 4], dpi: u32) -> [Option<(i32, i32)>; 3] {
    let mut row = [None; 3];
    let mut span = 0;
    for (slot, width) in [138, 196, 114].into_iter().enumerate() {
        if actions[slot].is_empty() {
            continue;
        }
        if span > 0 {
            span += scaled(12, dpi);
        }
        let width = scaled(width, dpi);
        row[slot] = Some((span, width));
        span += width;
    }
    let left = (scaled(WIDTH, dpi) - span) / 2;
    row.map(|bounds| bounds.map(|(x, width)| (left + x, width)))
}

fn placement(work: RECT, dpi: u32, suggested: Option<RECT>) -> [i32; 4] {
    let width = scaled(WIDTH, dpi);
    let height = scaled(HEIGHT, dpi);
    let x = suggested.map_or((work.left + work.right - width) / 2, |r| r.left);
    let y = suggested.map_or((work.top + work.bottom - height) / 2, |r| r.top);
    [
        x.clamp(work.left, (work.right - width).max(work.left)),
        y.clamp(work.top, (work.bottom - height).max(work.top)),
        width,
        height,
    ]
}

fn work_area(monitor: HMONITOR) -> io::Result<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.rcWork)
}

struct Screen {
    title: HWND,
    totals: HWND,
    progress: Cell<i32>,
    window: HWND,
    detail: HWND,
    buttons: [HWND; 4],
    bar: HWND,
    scale: Cell<u32>,
    zh: bool,
    fonts: Cell<[HFONT; 2]>,
    appearance: Cell<Appearance>,
    keyboard: Cell<bool>,
    hovered: Cell<HWND>,
    description: RefCell<String>,
    commands: Cell<Commands>,
    binding: RefCell<Value>,
}

impl Screen {
    fn create() -> io::Result<Box<Self>> {
        unsafe {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let area = work_area(monitor)?;
            let appearance = Appearance::system();
            let module = GetModuleHandleW(null());
            let class = wide("ReeflatStartup");
            let definition = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                hIcon: LoadIconW(module, std::ptr::without_provenance(101)),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            if RegisterClassW(&definition) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error());
            }
            let [x, y, w, h] = placement(area, 96, None);
            let window = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                wide("Reeflat").as_ptr(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let child = |kind: &str, caption: &str, style: u32| {
                CreateWindowExW(
                    0,
                    wide(kind).as_ptr(),
                    wide(caption).as_ptr(),
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    window,
                    null_mut(),
                    module,
                    null(),
                )
            };
            let screen = Box::new(Self {
                window,
                title: child("STATIC", "Reeflat", WS_VISIBLE | 1),
                detail: child("STATIC", "", WS_VISIBLE | 1),
                totals: child("STATIC", "", WS_VISIBLE | 1),
                bar: child(
                    "STATIC",
                    "",
                    windows_sys::Win32::System::SystemServices::SS_OWNERDRAW,
                ),
                buttons: std::array::from_fn(|_| {
                    child("BUTTON", "", WS_TABSTOP | appearance.style())
                }),
                zh: system_language() == "zh",
                fonts: Cell::default(),
                scale: Cell::new(96),
                progress: Cell::new(0),
                appearance: Cell::new(appearance),
                keyboard: Cell::new(false),
                hovered: Cell::default(),
                description: RefCell::default(),
                commands: Cell::default(),
                binding: RefCell::default(),
            });
            if screen
                .buttons
                .iter()
                .copied()
                .chain([screen.title, screen.detail, screen.totals, screen.bar])
                .any(|item| item.is_null())
            {
                return Err(io::Error::last_os_error());
            }
            SetWindowLongPtrW(window, GWLP_USERDATA, std::ptr::from_ref(&*screen) as isize);
            screen.layout(GetDpiForWindow(window), area, None)?;
            Ok(screen)
        }
    }

    fn layout(&self, dpi: u32, work: RECT, suggested: Option<RECT>) -> io::Result<()> {
        if !(48..=960).contains(&dpi) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        unsafe {
            let px = |v| scaled(v, dpi);
            let fonts = [15, 25].map(|size| {
                CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    if size == 25 { 600 } else { 400 },
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5,
                    0,
                    wide("Segoe UI").as_ptr(),
                )
            });
            if fonts.iter().any(|font| font.is_null()) {
                let error = io::Error::last_os_error();
                for font in fonts {
                    if !font.is_null() {
                        DeleteObject(font);
                    }
                }
                return Err(error);
            }
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            self.scale.set(dpi);
            let [x, y, w, h] = placement(work, dpi, suggested);
            SetWindowPos(self.window, null_mut(), x, y, w, h, flags);
            for &button in &self.buttons[..3] {
                SendMessageW(button, WM_SETFONT, fonts[0] as usize, 0);
            }
            for (child, x, y, width, height) in [
                (self.title, 24, 25, 472, 38),
                (self.detail, 16, 71, 488, 44),
                (self.totals, 14, 116, 492, 44),
                (self.buttons[3], 144, 211, 232, 34),
            ] {
                SendMessageW(
                    child,
                    WM_SETFONT,
                    fonts[usize::from(child == self.title)] as usize,
                    0,
                );
                SetWindowPos(
                    child,
                    null_mut(),
                    px(x),
                    px(y),
                    px(width),
                    px(height),
                    flags,
                );
            }
            self.layout_buttons();
            self.layout_bar();
            for font in self.fonts.replace(fonts) {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
            InvalidateRect(self.window, null(), 1);
        }
        Ok(())
    }

    fn layout_buttons(&self) {
        let dpi = self.scale.get();
        let row = button_row(self.commands.get().actions, dpi);
        for (button, bounds) in self.buttons.into_iter().zip(row) {
            if let Some((x, width)) = bounds {
                unsafe {
                    SetWindowPos(
                        button,
                        null_mut(),
                        x,
                        scaled(163, dpi),
                        width,
                        scaled(40, dpi),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    fn layout_bar(&self) {
        let px = |v| scaled(v, self.scale.get());
        unsafe {
            SetWindowPos(
                self.bar,
                null_mut(),
                px(64),
                px(174),
                px(392),
                px(4),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn describe(&self, text: &str, announce: bool) {
        if self.description.borrow().as_str() == text {
            return;
        }
        self.description.replace(text.to_owned());
        unsafe {
            SetWindowTextW(self.detail, wide(text).as_ptr());
            if announce && IsWindowVisible(self.detail) != 0 {
                NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, self.detail, OBJID_CLIENT, 0);
            }
        }
    }

    fn display(&self, stage: &str, recovery: bool, visible: bool) {
        self.binding.take();
        self.bind(
            stage,
            if recovery {
                ["restart", "safe", "close", "copy"]
            } else {
                [""; 4]
            },
            &Value::Null,
        );
        let (en, zh, progress) = match stage {
            "menu" => ("Choose how to start", "选择启动方式", 0),
            "failed" => ("Startup interrupted", "启动未完成", 0),
            "denied" => ("Cannot confirm a clean shutdown", "尚未确认安全关闭", 0),
            "stalled" => ("The application is not responding", "应用暂时没有响应", 0),
            "index" => ("Reading spaces", "正在读取空间", 2),
            "space" | "kernel" => ("Opening the space", "正在打开空间", 3),
            "builtins" => ("Preparing built-in modules", "正在准备内置模块", 4),
            "extensions" => ("Loading extensions", "正在加载扩展", 5),
            "appearance" => ("Preparing the workspace", "正在准备工作台", 6),
            "saving" => ("Waiting for writes to finish", "正在等待本机保存完成", 7),
            _ => ("Starting the kernel", "正在启动内核", 1),
        };
        unsafe {
            SetWindowTextW(self.totals, wide("").as_ptr());
            self.describe(if self.zh { zh } else { en }, true);
            if recovery {
                let labels = if self.zh {
                    ["直接重启软件", "以安全模式重启", "直接关闭", "复制故障摘要"]
                } else {
                    [
                        "Restart",
                        "Restart in safe mode",
                        "Close",
                        "Copy failure summary",
                    ]
                };
                for (button, text) in self.buttons.iter().zip(labels) {
                    SetWindowTextW(*button, wide(text).as_ptr());
                }
            }
            for button in self.buttons {
                ShowWindow(button, if recovery { SW_SHOW } else { SW_HIDE });
            }
            ShowWindow(self.bar, if recovery { SW_HIDE } else { SW_SHOW });
            self.progress.set(progress);
            InvalidateRect(self.bar, null(), 0);
            if visible {
                ShowWindow(self.window, SW_SHOWNORMAL);
                if recovery {
                    SetForegroundWindow(self.window);
                    self.focus_action();
                }
            } else {
                ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    fn sync(&self, state: &Value, visible: bool) {
        let label = match state["stage"].as_str() {
            Some("probe") => ("Checking sync", "正在检查同步"),
            Some("verify") => ("Verifying", "正在验证"),
            Some("publish") => ("Finishing local save", "正在完成本机保存"),
            Some("draining") => ("Stopping sync safely", "正在安全停止同步"),
            Some("resuming") => ("Waiting to retry", "正在等待重试"),
            Some("syncFailed") => (
                "Sync failed. Local space available",
                "同步未完成，本机空间可用",
            ),
            Some("joinFailed") => ("Space not yet joined", "空间尚未加入"),
            _ => ("Syncing", "正在同步"),
        };
        let mut text = if self.zh { label.1 } else { label.0 }.to_owned();
        if state["slow"] == true {
            text.push_str(if self.zh {
                " · 连接较慢"
            } else {
                " · Slow connection"
            });
        }
        let bytes = state["receivedBytes"].as_u64().unwrap_or_default();
        let count = state["appliedRecords"].as_u64().unwrap_or_default();
        let totals = transfer_text(bytes, count, self.zh);

        let stage = state["stage"].as_str().unwrap_or_default();
        if stage == "ready" {
            self.display("ready", false, false);
            return;
        }
        let keys = sync_buttons(state);
        let changed = self.bind(stage, [keys[0], keys[1], keys[2], ""], state);
        unsafe {
            SetWindowTextW(self.totals, wide(&totals).as_ptr());
            self.describe(&text, changed);
            if !changed {
                return;
            }
            ShowWindow(self.bar, SW_HIDE);
            for (index, button) in self.buttons.iter().enumerate() {
                let pair = match keys.get(index).copied().unwrap_or_default() {
                    "retry" => ("Retry sync", "重试同步"),
                    "local" => ("Open locally", "先进入软件"),
                    "choose" => ("Choose space", "选择其他空间"),
                    "skip" => ("Skip sync and open", "跳过同步直接进入"),
                    "wait" => ("Keep waiting", "继续等"),
                    "close" => ("Close", "直接关闭"),
                    _ => {
                        ShowWindow(*button, SW_HIDE);
                        continue;
                    }
                };
                SetWindowTextW(
                    *button,
                    wide(if self.zh { pair.1 } else { pair.0 }).as_ptr(),
                );
                ShowWindow(*button, SW_SHOW);
            }
            if IsWindowVisible(self.window) == 0 {
                if visible {
                    ShowWindow(self.window, SW_SHOWNORMAL);
                } else if awaits_sync_choice(state["stage"].as_str().unwrap_or_default()) {
                    ShowWindow(self.window, SW_SHOWNOACTIVATE);
                }
            }
            self.focus_action();
        }
    }

    fn bind(&self, stage: &str, keys: [&'static str; 4], state: &Value) -> bool {
        let binding = json!([
            stage,
            keys,
            state["instance"],
            state["attempt"],
            state["spaceContext"]
        ]);
        if *self.binding.borrow() == binding {
            return false;
        }
        self.binding.replace(binding);
        self.hovered.set(null_mut());
        let generation = self.commands.get().generation + 1;
        self.commands.set(Commands {
            generation,
            busy: true,
            ..Default::default()
        });
        unsafe {
            for button in self.buttons {
                SendMessageW(button, WM_CANCELMODE, 0, 0);
                SendMessageW(button, BM_SETSTATE, 0, 0);
            }
            let mut pending = MSG::default();
            for (first, last) in [
                (WM_KEYFIRST, WM_KEYLAST),
                (WM_MOUSEFIRST, WM_MOUSELAST),
                (WM_CLOSE, WM_CLOSE),
                (WM_COMMAND, WM_COMMAND),
                (BM_CLICK, BM_CLICK),
                (WM_SYSCOMMAND, WM_SYSCOMMAND),
            ] {
                while PeekMessageW(&mut pending, self.window, first, last, PM_REMOVE) != 0 {}
            }
            let next = Commands {
                generation,
                actions: keys,
                closable: !matches!(stage, "publish" | "saving" | "ready"),
                ..Default::default()
            };
            for (slot, button) in self.buttons.iter().copied().enumerate() {
                SetWindowLongPtrW(button, GWLP_ID, next.id(slot) as isize);
                EnableWindow(button, (!keys[slot].is_empty()).into());
            }
            self.commands.set(next);
            self.layout_buttons();
        }
        true
    }

    fn clicked(&self, code: usize, source: HWND) {
        let Some(index) = self.buttons.iter().position(|&button| button == source) else {
            return;
        };
        unsafe {
            if code >> 16 != BN_CLICKED as usize
                || IsWindowVisible(source) == 0
                || IsWindowEnabled(source) == 0
                || GetDlgCtrlID(source) as usize != code
            {
                return;
            }
        }
        let mut commands = self.commands.get();
        commands.select(index, code);
        self.commands.set(commands);
    }

    fn focus_action(&self) {
        unsafe {
            if GetForegroundWindow() != self.window {
                return;
            }
            let enabled =
                |button: HWND| IsWindowVisible(button) != 0 && IsWindowEnabled(button) != 0;
            if let Some(&button) = self.buttons.iter().find(|&&b| enabled(b)) {
                if button != GetFocus() {
                    SetFocus(button);
                }
            } else if GetFocus() != self.window {
                SetFocus(self.window);
            }
        }
    }

    fn copied(&self, text: &str, write: impl FnOnce(HWND, &str) -> bool) {
        let label = match (write(self.window, text), self.zh) {
            (true, true) => "已复制",
            (true, false) => "Copied",
            (false, true) => "复制失败，点击重试",
            (false, false) => "Copy failed. Retry",
        };
        unsafe {
            SetWindowTextW(self.buttons[3], wide(label).as_ptr());
        }
        self.commands.set(Commands {
            busy: false,
            ..self.commands.get()
        });
    }

    fn input(&self) -> Option<&'static str> {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                match message.message {
                    WM_MOUSEMOVE => self.pointer(message.hwnd, true),
                    WM_MOUSELEAVE => self.pointer(message.hwnd, false),
                    WM_KEYDOWN | WM_LBUTTONDOWN => {
                        let keyboard = message.message == WM_KEYDOWN;
                        if self.keyboard.replace(keyboard) != keyboard {
                            for button in self.buttons {
                                InvalidateRect(button, null(), 0);
                            }
                        }
                    }
                    _ => {}
                }
                if matches!(
                    message.message,
                    WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
                ) {
                    let key = message.wParam as u16;
                    let down = matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN);
                    if key == VK_ESCAPE {
                        continue;
                    }
                    if down
                        && message.lParam & (1 << 30) != 0
                        && matches!(key, VK_RETURN | VK_SPACE | VK_F4)
                    {
                        continue;
                    }
                    if key == VK_F4 && matches!(message.message, WM_SYSKEYDOWN | WM_SYSKEYUP) {
                        if down {
                            SendMessageW(self.window, WM_CLOSE, 0, 0);
                        }
                        continue;
                    }
                    if matches!(key, VK_RETURN | VK_SPACE) {
                        let focus = GetFocus();
                        if message.hwnd == focus && self.buttons.contains(&focus) {
                            if key == VK_SPACE {
                                DispatchMessageW(&message);
                            } else if down {
                                SendMessageW(focus, BM_CLICK, 0, 0);
                            }
                        }
                        continue;
                    }
                }
                if IsDialogMessageW(self.window, &message) == 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        let mut commands = self.commands.get();
        let selected = commands.take();
        self.commands.set(commands);
        selected
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            DestroyWindow(self.window);
            for font in self.fonts.get() {
                DeleteObject(font);
            }
        }
    }
}

fn awaits_sync_choice(stage: &str) -> bool {
    matches!(stage, "syncFailed" | "joinFailed")
}

fn sync_buttons(state: &Value) -> [&'static str; 3] {
    let mut buttons = [""; 3];
    if let Some(actions) = state["actions"].as_array() {
        for action in actions {
            match action.as_str() {
                Some("wait") => buttons[0] = "wait",
                Some("skip") => buttons[1] = "skip",
                Some("retry") => buttons[0] = "retry",
                Some("local") => buttons[1] = "local",
                Some("choose") => buttons[1] = "choose",
                Some("close") => buttons[2] = "close",
                _ => {}
            }
        }
    }
    buttons
}

fn wait_input() {
    unsafe {
        MsgWaitForMultipleObjects(0, null(), 0, 100, QS_ALLINPUT);
    }
}

fn choose(silent: bool, shift: bool) -> bool {
    shift && !silent && !env::args_os().any(|arg| arg == "-Embedding")
}

fn summary(safe: bool, stage: &str, elapsed: Duration, reason: &str) -> String {
    format!(
        "Reeflat {} · Windows · {} · {} · {}s · {}",
        env!("CARGO_PKG_VERSION"),
        if safe { "safe" } else { "normal" },
        stage,
        elapsed.as_secs(),
        reason
    )
}

fn set_mode(profile: &Path, safe: bool) -> io::Result<()> {
    let marker = profile.join(".reeflat-safe-mode");
    if safe {
        match fs::File::create_new(marker) {
            Ok(file) => file.sync_all(),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(err) => Err(err),
        }
    } else {
        match fs::remove_file(marker) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub fn dispatch(
    directory: &Path,
    profile: &Path,
    safe_mode: bool,
    mut notification_token: Option<&str>,
) -> Result<bool, Box<dyn std::error::Error>> {
    if env::var_os(ROLE).is_some() {
        let _ = GUARDED.set(true);
        return Ok(false);
    }
    let name = wide(&format!(
        "Local\\{}.{}.startup",
        profile.file_name().ok_or("profile")?.to_string_lossy(),
        reeflat_contract::sha256(directory.canonicalize()?.as_os_str().as_encoded_bytes())?
    ));
    let mutex = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let duplicate = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _owner = unsafe { OwnedHandle::from_raw_handle(mutex) };
    if duplicate {
        return Ok(false);
    }
    let screen = Screen::create()?;
    let mut choose_space = false;
    let background = env::args_os().any(|arg| arg == "--background");
    let mut silent = background
        || env::args_os().any(|arg| arg == "--silent")
        || env::args_os().any(|arg| arg == "-Embedding");
    let mut safe = safe_mode
        || (!env::args_os().any(|a| a == "--normal-mode")
            && profile.join(".reeflat-safe-mode").exists());
    let mut menu = choose(silent, unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0);
    let mut reason = "menu";
    let mut stage = String::from("kernel");
    let mut started = Instant::now();
    loop {
        if menu {
            screen.display(reason, true, true);
            loop {
                match screen.input() {
                    Some(action @ ("restart" | "safe")) => {
                        safe = action == "safe";
                        break;
                    }
                    Some("close") => return Ok(true),
                    Some("copy") => {
                        screen.copied(&summary(safe, &stage, started.elapsed(), reason), copy_text)
                    }
                    _ => wait_input(),
                }
            }
            silent = false;
        }
        if set_mode(profile, safe).is_err() {
            reason = "denied";
            menu = true;
            continue;
        }
        screen.display("start", false, !silent);
        let mut command = Command::new(env::current_exe()?);
        command
            .env(ROLE, std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if choose_space {
            command
                .env_remove(ROLE)
                .env_remove("REEFLAT_SPACE")
                .arg("--choose-workspace");
            command.spawn()?;
            return Ok(true);
        } else {
            command
                .env_remove("REEFLAT_SPACE")
                .arg("--workspace")
                .arg(directory);
        }
        if silent {
            command.arg("--silent");
        }
        if background && silent {
            command.arg("--background");
        }
        if env::args_os().any(|arg| arg == "-Embedding") {
            command.arg("-Embedding");
        }
        if safe {
            command.arg("--safe-mode");
        }
        if let Some(token) = notification_token {
            command.args(["--notification-token", token]);
        }
        let Ok(mut child) = command.spawn() else {
            reason = "failed";
            menu = true;
            continue;
        };
        notification_token = None;
        let mut commands = child.stdin.take().ok_or("startup input")?;
        let output = child.stdout.take().ok_or("startup output")?;
        let (send, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in io::BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(event) = line.strip_prefix("reeflat:")
                    && send.send(event.to_owned()).is_err()
                {
                    break;
                }
            }
        });

        started = Instant::now();
        let mut pulse = started;
        let mut changed = started;
        let mut ready = false;
        let mut recovery = false;
        let mut pending = false;
        let mut outcome = None;
        stage = "kernel".into();
        let mut exited = None;
        let mut disconnected = false;
        let mut boot = Value::Null;
        loop {
            loop {
                let event = match events.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(_) => break,
                };
                match event.as_str() {
                    "pulse" => pulse = Instant::now(),
                    "automatic" => safe = true,
                    "choose" => {
                        choose_space = true;
                        outcome = Some(1);
                    }
                    "restart" => outcome = Some(1),
                    "safe" => outcome = Some(2),
                    "close" => outcome = Some(3),
                    "ready" => {
                        ready = true;
                        stage = event;
                        if !pending && !recovery {
                            screen.display("ready", false, false);
                        }
                    }
                    "denied" | "failed" => {
                        if !recovery || pending {
                            reason = if event == "denied" {
                                "denied"
                            } else {
                                "failed"
                            };
                            recovery = true;
                            pending = false;
                            screen.display(reason, true, true);
                        }
                    }
                    "saving" => {
                        pulse = Instant::now();
                        pending = true;
                        screen.display("saving", false, true);
                    }
                    line if line.starts_with("boot ") && !ready && !pending && !recovery => {
                        if let Ok(snapshot) = serde_json::from_str::<Value>(&line[5..])
                            && snapshot != boot
                        {
                            changed = Instant::now();
                            stage = snapshot["stage"].as_str().unwrap_or("sync").to_owned();
                            screen.sync(&snapshot, !silent);
                            boot = snapshot;
                        }
                    }
                    "index" | "space" | "kernel" | "builtins" | "extensions" | "appearance"
                        if !ready && !pending && !recovery && stage != event =>
                    {
                        changed = Instant::now();
                        boot = Value::Null;
                        stage = event;
                        screen.display(&stage, false, !silent);
                    }
                    _ => {}
                }
            }
            if exited.is_none() {
                exited = child.try_wait()?;
            }
            if let Some(status) = exited
                && disconnected
            {
                if !status.success() {
                    menu = true;
                    reason = "failed";
                } else {
                    match outcome {
                        Some(id @ (1 | 2)) => {
                            safe = id == 2;
                            menu = false;
                            silent = false;
                        }
                        _ => return Ok(true),
                    }
                }
                break;
            }
            if pending && pulse.elapsed() > Duration::from_secs(60) {
                recovery = true;
                pending = false;
                reason = "denied";
                screen.display(reason, true, true);
            }
            if !pending
                && !recovery
                && stage != "publish"
                && (pulse.elapsed() > Duration::from_secs(15)
                    || !ready
                        && !awaits_sync_choice(&stage)
                        && changed.elapsed() > Duration::from_secs(45))
            {
                reason = "stalled";
                recovery = true;
                screen.display(reason, true, true);
            }
            match screen.input() {
                Some(action @ ("retry" | "local" | "choose" | "wait" | "skip"))
                    if !ready && !pending && !recovery && sync_buttons(&boot).contains(&action) =>
                {
                    let input = json!({"action":action,"instance":boot["instance"],"attempt":boot["attempt"],"spaceContext":boot["spaceContext"]});
                    if writeln!(commands, "boot {input}").is_err() {
                        reason = "denied";
                        recovery = true;
                        screen.display(reason, true, true);
                    }
                }
                Some("copy") if recovery => {
                    screen.copied(&summary(safe, &stage, started.elapsed(), reason), copy_text)
                }
                Some(target @ ("restart" | "safe" | "close"))
                    if !pending && (recovery || (target == "close" && stage != "publish")) =>
                {
                    if writeln!(commands, "{target}").is_ok() {
                        pulse = Instant::now();
                        pending = true;
                        screen.display("saving", false, true);
                    } else {
                        reason = "denied";
                        recovery = true;
                        screen.display(reason, true, true);
                    }
                }
                _ => {}
            }
            wait_input();
        }
    }
}

pub fn system_language() -> &'static str {
    let mut value = [0u16; 85];
    let count = unsafe { GetUserDefaultLocaleName(value.as_mut_ptr(), value.len() as i32) };
    if count >= 2 && value[..2] == [b'z' as u16, b'h' as u16] {
        "zh"
    } else {
        "en"
    }
}
pub fn system_dark() -> bool {
    let path = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let mut value = 1u32;
    let mut size = 4;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            wide("AppsUseLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    result == 0 && value == 0
}
pub fn copy_text(owner: windows_sys::Win32::Foundation::HWND, text: &str) -> bool {
    let text = wide(text);
    if unsafe { OpenClipboard(owner) } == 0 {
        return false;
    }
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) };
    let ok = if memory.is_null() {
        false
    } else {
        let body = unsafe { GlobalLock(memory) };
        if body.is_null() {
            false
        } else {
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), body.cast(), text.len());
                GlobalUnlock(memory);
            }
            unsafe { EmptyClipboard() != 0 && !SetClipboardData(13, memory).is_null() }
        }
    };
    unsafe {
        if !memory.is_null() && !ok {
            GlobalFree(memory);
        }
        CloseClipboard();
    }
    ok
}

pub fn commands() -> mpsc::Receiver<String> {
    let (send, incoming) = mpsc::channel();
    if guarded() {
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
    }
    incoming
}
pub fn await_startup(
    host: &std::sync::Arc<reeflat_core::workspace::catalog::Host>,
    incoming: &mpsc::Receiver<String>,
) -> io::Result<bool> {
    if let Some(local) = host.start_local() {
        report(&format!("boot {}", json!(local)));
        return Ok(true);
    }
    let mut snapshot = Value::Null;
    loop {
        let mut outcome = None;
        std::thread::scope(|scope| {
            let turn = scope.spawn(|| host.start_replication());
            loop {
                let state = host.startup_snapshot();
                let next = json!(state);
                if !state.stage.is_empty()
                    && !awaits_sync_choice(&state.stage)
                    && state.stage != "ready"
                    && next != snapshot
                {
                    report(&format!("boot {next}"));
                    snapshot = next;
                }
                if turn.is_finished() {
                    break;
                }
                if let Ok(line) = incoming.recv_timeout(Duration::from_millis(150)) {
                    if let Some(input) = line.strip_prefix("boot ") {
                        let _ = apply(host, input);
                    } else if matches!(line.as_str(), "close" | "safe" | "restart") {
                        outcome = Some(line);
                        break;
                    }
                } else if !guarded() {
                    std::thread::sleep(Duration::from_millis(150))
                }
                report("pulse");
            }
            let _ = turn
                .join()
                .map_err(|_| io::Error::other("startup thread"))?;
            Ok::<(), io::Error>(())
        })?;
        if let Some(action) = outcome {
            report(&action);
            return Ok(false);
        }
        let state = host.startup_snapshot();
        if state.stage == "ready" {
            return Ok(true);
        }
        if !guarded() || !matches!(state.stage.as_str(), "joinFailed" | "syncFailed") {
            return Err(io::Error::other("startup failed"));
        }
        report(&format!("boot {}", json!(state)));
        loop {
            report("pulse");
            let line = match incoming.recv_timeout(Duration::from_millis(300)) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Ok(false),
            };
            if matches!(line.as_str(), "close" | "restart" | "safe") {
                report(&line);
                return Ok(false);
            }
            if let Some(input) = line.strip_prefix("boot ")
                && let Some(action) = apply(host, input)
            {
                match action.as_str() {
                    "choose" => {
                        report("choose");
                        return Ok(false);
                    }
                    "retry" => break,
                    "local" => return Ok(true),
                    _ => {}
                }
            }
        }
    }
}
fn apply(
    host: &std::sync::Arc<reeflat_core::workspace::catalog::Host>,
    input: &str,
) -> Option<String> {
    let request: Value = serde_json::from_str(input).ok()?;
    let action = request["action"].as_str()?;
    host.startup_action(
        request["instance"].as_str()?,
        request["spaceContext"].as_str()?,
        request["attempt"].as_str()?,
        action,
    )
    .ok()?;
    Some(action.to_owned())
}
#[test]
fn safe_start_choices() {
    assert!(awaits_sync_choice("joinFailed"));
    assert!(awaits_sync_choice("syncFailed"));
    assert!(!awaits_sync_choice("sync"));
    assert_eq!(
        sync_buttons(&json!({"actions":["retry","choose","close"]})),
        ["retry", "choose", "close"]
    );
    assert_eq!(
        sync_buttons(&json!({"actions":["wait","skip"]})),
        ["wait", "skip", ""]
    );
    assert_eq!(
        sync_buttons(&json!({"actions":["retry","local","close"]})),
        ["retry", "local", "close"]
    );
    assert_eq!(
        summary(true, "sync", Duration::from_secs(9), "stalled"),
        format!(
            "Reeflat {} · Windows · safe · sync · 9s · stalled",
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn startup_commands_are_bound_and_single_use() {
    let mut commands = Commands {
        generation: 31,
        actions: ["retry", "local", "close", ""],
        closable: true,
        ..Default::default()
    };
    for id in [1, 2, commands.id(0) - 4, commands.id(1)] {
        commands.select(0, id);
    }
    assert_eq!(commands.take(), None);
    commands.select(0, commands.id(0));
    commands.accept("close");
    assert_eq!(commands.take(), Some("retry"));
    commands.select(1, commands.id(1));
    assert_eq!(commands.take(), None);
    let mut publish = Commands::default();
    publish.accept("close");
    assert_eq!(publish.take(), None);
    assert_eq!(sync_buttons(&json!({"actions":["skip"]})), ["", "skip", ""]);
}

#[test]
fn transfer_units_keep_the_exact_counters() {
    assert_eq!(transfer_text(0, 0, true), "");
    assert_eq!(transfer_text(0, 25, true), "0 B · 25 条已应用");
    assert_eq!(
        transfer_text(1536, 1, false),
        "1.50 KiB (1536 B) · 1 applied"
    );
    assert!(transfer_text(1048576, 0, true).starts_with("1.00 MiB"));
    assert_eq!(
        transfer_text(u64::MAX, u64::MAX, false),
        "17179869184.00 GiB (18446744073709551615 B)\n18446744073709551615 applied"
    );
}

#[test]
fn visible_startup_buttons_center_at_each_dpi() {
    for dpi in [96, 120, 144, 192] {
        for (actions, margin) in [
            (["", "skip", "", ""], 162),
            (["wait", "skip", "", ""], 87),
            (["retry", "local", "close", ""], 24),
            (["restart", "safe", "close", "copy"], 24),
        ] {
            let row = button_row(actions, dpi);
            let window = scaled(WIDTH, dpi);
            let mut left = None;
            let mut end = 0;
            for (slot, bounds) in row.into_iter().enumerate() {
                assert_eq!(bounds.is_some(), !actions[slot].is_empty());
                if let Some((x, width)) = bounds {
                    assert_eq!(width, scaled([138, 196, 114][slot], dpi));
                    assert!(x >= end && x + width <= window);
                    if left.is_some() {
                        assert_eq!(x - end, scaled(12, dpi));
                    }
                    left.get_or_insert(x);
                    end = x + width;
                }
            }
            let left = left.unwrap();
            assert!((left - scaled(margin, dpi)).abs() <= 1);
            assert!((left - (window - end)).abs() <= 1);
        }
    }
}

#[test]
fn startup_layout_tracks_negative_work_areas_and_monitor_edges() {
    let work = RECT {
        left: -1920,
        top: -144,
        right: 0,
        bottom: 896,
    };
    for dpi in [96, 120, 144, 192] {
        let [x, y, w, h] = placement(work, dpi, None);
        assert_eq!((x * 2 + w, y * 2 + h), (-1920, 752));
        let suggested = RECT {
            left: -130,
            top: 780,
            ..Default::default()
        };
        assert_eq!(placement(work, dpi, Some(suggested)), [-w, 896 - h, w, h]);
    }
}

#[test]
fn native_activation_context() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, LoadLibraryW};
    unsafe {
        let library = LoadLibraryW(wide("comctl32.dll").as_ptr());
        assert!(!library.is_null());
        let mut path = [0u16; 512];
        let len = GetModuleFileNameW(library, path.as_mut_ptr(), path.len() as u32);
        FreeLibrary(library);
        let actual = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
        assert!(
            actual.contains("microsoft.windows.common-controls_6595b64144ccf1df_6."),
            "{actual}"
        );
        assert_ne!(
            AreDpiAwarenessContextsEqual(
                GetThreadDpiAwarenessContext(),
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
            ),
            0
        );
    }
}

#[test]
fn contrast_uses_system_buttons_in_both_palettes() {
    for dark in [false, true] {
        assert_eq!(
            Appearance {
                dark,
                contrast: true
            }
            .style(),
            BS_PUSHBUTTON as u32
        );
        assert_eq!(
            Appearance {
                dark,
                contrast: false
            }
            .style(),
            BS_OWNERDRAW as u32
        );
    }
}
