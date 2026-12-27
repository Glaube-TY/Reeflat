use serde_json::{Value, json};
use std::{
    cell::Cell,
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
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

static GUARDED: OnceLock<bool> = OnceLock::new();
const ROLE: &str = "REEFLAT_WORKBENCH_PARENT";
thread_local! { static COMMAND: Cell<usize> = const {Cell::new(0)}; }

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
        match message {
            WM_COMMAND => COMMAND.set(key & 0xffff),
            WM_CLOSE => COMMAND.set(3),
            WM_CTLCOLORSTATIC => {
                let dark = GetWindowLongPtrW(window, GWLP_USERDATA) != 0;
                let text = if dark {
                    crate::theme::DARK_TEXT
                } else {
                    crate::theme::LIGHT_TEXT
                };
                SetTextColor(key as _, text);
                SetBkMode(key as _, TRANSPARENT as i32);
                return GetClassLongPtrW(window, GCLP_HBRBACKGROUND) as isize;
            }
            _ => return DefWindowProcW(window, message, key, value),
        }
        0
    }
}

struct Screen {
    window: HWND,
    detail: HWND,
    buttons: [HWND; 4],
    bar: HWND,
    scale: i32,
    zh: bool,
    fonts: [HFONT; 2],
    background: HBRUSH,
}

impl Screen {
    fn create() -> io::Result<Self> {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let scale = GetDpiForSystem() as i32;
            let px = |n: i32| n * scale / 96;
            let dark = system_dark();
            let zh = system_language() == "zh";
            let background = CreateSolidBrush(if dark {
                crate::theme::DARK_CANVAS
            } else {
                crate::theme::LIGHT_CANVAS
            });
            let module = GetModuleHandleW(null());
            let class = wide("ReeflatStartup");
            let definition = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                hIcon: LoadIconW(module, std::ptr::without_provenance(101)),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: background,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            if RegisterClassW(&definition) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut area = RECT::default();
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) == 0 {
                return Err(io::Error::last_os_error());
            }
            let window = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                wide("Reeflat").as_ptr(),
                WS_POPUP,
                (area.left + area.right - px(400)) / 2,
                (area.top + area.bottom - px(220)) / 2,
                px(400),
                px(220),
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            SetWindowLongPtrW(window, GWLP_USERDATA, dark as isize);
            let fonts = [15, 26].map(|size| {
                CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    if size == 26 { 600 } else { 400 },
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
            let control = |kind: &str,
                           caption: &str,
                           id: usize,
                           style: u32,
                           x: i32,
                           y: i32,
                           width: i32,
                           height: i32,
                           font: usize| {
                let child = CreateWindowExW(
                    0,
                    wide(kind).as_ptr(),
                    wide(caption).as_ptr(),
                    WS_CHILD | style,
                    px(x),
                    px(y),
                    px(width),
                    px(height),
                    window,
                    id as _,
                    module,
                    null(),
                );
                SendMessageW(child, WM_SETFONT, fonts[font] as usize, 1);
                child
            };
            let title = control("STATIC", "Reeflat", 0, WS_VISIBLE | 1, 12, 28, 376, 39, 1);
            let detail = control("STATIC", "", 0, WS_VISIBLE | 1, 10, 77, 380, 42, 0);
            let bar = control("STATIC", "", 0, WS_VISIBLE | 4, 36, 140, 50, 4, 0);
            let buttons = [
                control(
                    "BUTTON",
                    if zh { "直接重启软件" } else { "Restart" },
                    1,
                    WS_TABSTOP,
                    12,
                    119,
                    108,
                    40,
                    0,
                ),
                control(
                    "BUTTON",
                    if zh {
                        "以安全模式重启"
                    } else {
                        "Restart in safe mode"
                    },
                    2,
                    WS_TABSTOP,
                    125,
                    119,
                    172,
                    40,
                    0,
                ),
                control(
                    "BUTTON",
                    if zh { "直接关闭" } else { "Close" },
                    3,
                    WS_TABSTOP,
                    302,
                    119,
                    86,
                    40,
                    0,
                ),
                control(
                    "BUTTON",
                    if zh {
                        "复制故障摘要"
                    } else {
                        "Copy failure summary"
                    },
                    4,
                    WS_TABSTOP | BS_FLAT as u32,
                    105,
                    170,
                    190,
                    32,
                    0,
                ),
            ];
            if buttons
                .iter()
                .chain([&title, &detail, &bar])
                .any(|item| item.is_null())
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                window,
                detail,
                buttons,
                bar,
                scale,
                zh,
                fonts,
                background,
            })
        }
    }

    fn display(&self, stage: &str, recovery: bool, visible: bool) {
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
            SetWindowTextW(self.detail, wide(if self.zh { zh } else { en }).as_ptr());
            if recovery {
                let labels = if self.zh {
                    ["直接重启软件", "以安全模式重启", "直接关闭"]
                } else {
                    ["Restart", "Restart in safe mode", "Close"]
                };
                for (button, text) in self.buttons.iter().zip(labels) {
                    SetWindowTextW(*button, wide(text).as_ptr());
                }
            }
            for button in self.buttons {
                ShowWindow(button, if recovery { SW_SHOW } else { SW_HIDE });
            }
            ShowWindow(self.bar, if recovery { SW_HIDE } else { SW_SHOW });
            SetWindowPos(
                self.bar,
                null_mut(),
                0,
                0,
                progress * 46 * self.scale / 96,
                4 * self.scale / 96,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if visible {
                ShowWindow(self.window, SW_SHOWNORMAL);
                if recovery {
                    SetForegroundWindow(self.window);
                    SetFocus(self.buttons[0]);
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
        if bytes > 0 && !matches!(state["stage"].as_str(), Some("syncFailed" | "joinFailed")) {
            let unit = if self.zh { "条已应用" } else { "applied" };
            text.push_str(&format!("\n{bytes} B · {count} {unit}"));
        }
        let keys = sync_buttons(state);
        unsafe {
            SetWindowTextW(self.detail, wide(&text).as_ptr());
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
        }
    }

    fn input(&self) -> usize {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if message.message == WM_KEYDOWN
                    && message.wParam == VK_RETURN as usize
                    && let Some(index) = self.buttons.iter().position(|b| *b == GetFocus())
                {
                    COMMAND.set(index + 1);
                    continue;
                }
                if IsDialogMessageW(self.window, &message) == 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        COMMAND.replace(0)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.window);
            for font in self.fonts {
                DeleteObject(font);
            }
            DeleteObject(self.background);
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
        "Local\\{}.startup",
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
                    id @ (1 | 2) => {
                        safe = id == 2;
                        break;
                    }
                    3 => return Ok(true),
                    4 => {
                        copy_text(
                            screen.window,
                            &summary(safe, &stage, started.elapsed(), reason),
                        );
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
            command.env("REEFLAT_SPACE", directory);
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
                && (pulse.elapsed() > Duration::from_secs(15)
                    || !ready
                        && stage != "publish"
                        && !awaits_sync_choice(&stage)
                        && changed.elapsed() > Duration::from_secs(45))
            {
                reason = "stalled";
                recovery = true;
                screen.display(reason, true, true);
            }
            match screen.input() {
                id @ (1 | 2) if !ready && !pending && !recovery && !boot.is_null() => {
                    let action = sync_buttons(&boot)[id - 1];
                    if !action.is_empty() {
                        let input = json!({"action":action,"instance":boot["instance"],"attempt":boot["attempt"],"spaceContext":boot["spaceContext"]});
                        let _ = writeln!(commands, "boot {input}");
                    }
                }
                3 if stage == "publish" && !recovery => {}
                4 if recovery => {
                    copy_text(
                        screen.window,
                        &summary(safe, &stage, started.elapsed(), reason),
                    );
                }
                id @ 1..=3 if !pending && (recovery || id == 3) => {
                    let target = match id {
                        1 => "restart",
                        2 => "safe",
                        _ => "close",
                    };
                    if writeln!(commands, "{target}").is_ok() {
                        pulse = Instant::now();
                        pending = true;
                        screen.display("saving", false, true);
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
                if !state.stage.is_empty() && next != snapshot {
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
