use crate::{
    accepted, app_id, application_name, checked_directory, desktop, overlaps, rejected, Host,
    Sidecar, Workspace, APP_ID,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{atomic::Ordering, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use tokio::sync::oneshot;
use uuid::Uuid;
use windows::{
    core::{implement, IInspectable, IUnknown, Interface, Ref, BOOL, GUID, HSTRING, PCWSTR},
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    Win32::{
        Foundation::CLASS_E_NOAGGREGATION,
        System::Com::{
            CoRegisterClassObject, CoRevokeClassObject, IClassFactory, IClassFactory_Impl,
            CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE,
        },
        UI::Notifications::{
            INotificationActivationCallback, INotificationActivationCallback_Impl,
            NOTIFICATION_USER_INPUT_DATA,
        },
    },
    UI::Notifications::{
        NotificationSetting, ToastFailedEventArgs, ToastNotification, ToastNotificationManager,
        ToastNotifier,
    },
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, ERROR_FILE_NOT_FOUND},
    Globalization::GetUserDefaultLocaleName,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        Registry::{
            RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
        },
    },
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const LOGIN_ENTRY: &str = "Reeflat";

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

pub fn open_shell(owner: Option<isize>, target: &str) -> bool {
    if target.is_empty() || target.contains('\0') {
        return false;
    }
    unsafe {
        ShellExecuteW(
            owner.unwrap_or_default() as _,
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

pub fn set_identity() {
    unsafe {
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(
            wide(app_id()).as_ptr(),
        );
    }
}

fn registry_text(
    key: windows_sys::Win32::System::Registry::HKEY,
    path: &str,
    name: &str,
) -> Result<Option<String>, u32> {
    let mut text = [0u16; 8192];
    let mut bytes = (text.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            key,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        0 => Ok(Some(
            String::from_utf16_lossy(&text[..bytes as usize / 2])
                .trim_end_matches('\0')
                .to_owned(),
        )),
        ERROR_FILE_NOT_FOUND => Ok(None),
        error => Err(error),
    }
}

fn set_registry_text(path: &str, name: &str, value: &str) -> bool {
    let value = wide(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        ) == 0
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

pub fn system_version() -> String {
    let path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    registry_text(HKEY_LOCAL_MACHINE, path, "CurrentBuildNumber")
        .ok()
        .flatten()
        .unwrap_or_default()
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

pub fn installed() -> bool {
    app_id() == APP_ID
        && registry_text(
            HKEY_CURRENT_USER,
            r"Software\Reeflat\Installer",
            "Directory",
        )
        .ok()
        .flatten()
        .and_then(|path| checked_directory(&PathBuf::from(path)).ok())
        .zip(std::env::current_exe().ok())
        .is_some_and(|(directory, executable)| {
            directory
                .join("Reeflat.exe")
                .as_os_str()
                .eq_ignore_ascii_case(executable.as_os_str())
        })
}

pub fn login(change: Option<bool>) -> Value {
    if !installed() {
        return accepted(json!({"supported":false,"requested":false,"enabled":false}));
    }
    let Ok(exe) = std::env::current_exe() else {
        return rejected("capability_unavailable");
    };
    let expected = format!("\"{}\" --silent", exe.display());
    let Ok(saved) = registry_text(HKEY_CURRENT_USER, RUN, LOGIN_ENTRY) else {
        return rejected("capability_unavailable");
    };
    if let Some(enabled) = change {
        if saved.as_ref().is_some_and(|value| {
            !value.eq_ignore_ascii_case(&expected)
                && !value.eq_ignore_ascii_case(&format!("\"{}\"", exe.display()))
        }) {
            return rejected("conflict");
        }
        let changed = if enabled {
            set_registry_text(RUN, LOGIN_ENTRY, &expected)
        } else {
            let status = unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    wide(RUN).as_ptr(),
                    wide(LOGIN_ENTRY).as_ptr(),
                )
            };
            status == 0 || status == ERROR_FILE_NOT_FOUND
        };
        if !changed {
            return rejected("capability_unavailable");
        }
    }
    let Ok(saved) = registry_text(HKEY_CURRENT_USER, RUN, LOGIN_ENTRY) else {
        return rejected("capability_unavailable");
    };
    accepted(
        json!({"supported":true,"requested":saved.is_some(),"enabled":saved.as_ref().is_some_and(|value| value.eq_ignore_ascii_case(&expected))}),
    )
}

pub fn clipboard(window: &WebviewWindow, text: &str) -> Value {
    let Ok(owner) = window.hwnd() else {
        return rejected("clipboard_unavailable");
    };
    copy_text(owner.0 as _, text)
}

pub fn copy_text(owner: windows_sys::Win32::Foundation::HWND, text: &str) -> Value {
    let text = wide(text);
    if unsafe { OpenClipboard(owner) } == 0 {
        return rejected("clipboard_unavailable");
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
    if ok {
        accepted(Value::Null)
    } else {
        rejected("clipboard_unavailable")
    }
}

fn worker(host: &Host) -> Option<Arc<Sidecar>> {
    Sidecar::spawn(&host.executable, &[OsStr::new("--system-worker")])
        .ok()
        .map(Arc::new)
}

fn owner(window: &WebviewWindow, title: &str) -> Option<Value> {
    let handle = window.hwnd().ok()?;
    Some(
        json!({"ownerWindow":format!("{:x}",handle.0 as usize),"ownerProcessId":std::process::id(),"title":title}),
    )
}

pub async fn choose(host: &Host, window: &WebviewWindow, operation: &str, title: &str) -> Value {
    let Some(input) = owner(window, title) else {
        return rejected("capability_unavailable");
    };
    let Some(worker) = worker(host) else {
        return rejected("capability_unavailable");
    };
    let reply = worker.invoke(operation, input).await;
    desktop::wait_for_kernel(worker).await;
    reply
}

pub(super) async fn confirm(scope: &Workspace, prompt: Value) -> bool {
    let id = Uuid::new_v4().to_string();
    let (sender, receiver) = oneshot::channel();
    {
        let mut confirmations = scope.confirmations.lock().unwrap();
        if !confirmations.is_empty() || !scope.open.load(Ordering::Acquire) {
            return false;
        }
        let mut prompt = prompt;
        prompt["id"] = json!(id);
        confirmations.insert(id.clone(), (prompt, sender));
        scope.emit(
            "dialogs.confirmations",
            json!(confirmations
                .values()
                .map(|(prompt, _)| prompt)
                .collect::<Vec<_>>()),
        );
    }
    let allowed = tokio::time::timeout(Duration::from_secs(120), receiver)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
    let mut confirmations = scope.confirmations.lock().unwrap();
    if confirmations.remove(&id).is_some() {
        scope.emit("dialogs.confirmations", json!([]));
    }
    allowed && scope.open.load(Ordering::Acquire)
}

async fn protected_paths(host: &Host) -> Option<Vec<std::path::PathBuf>> {
    let indexed = host
        .index
        .invoke("platform.data-spaces.list", json!({}))
        .await;
    if indexed["ok"] != true {
        return None;
    }
    let mut paths = host
        .windows
        .lock()
        .unwrap()
        .values()
        .filter(|scope| !scope.root.as_os_str().is_empty())
        .map(|scope| scope.root.clone())
        .collect::<Vec<_>>();
    paths.push(host.installation.profile.clone());
    if let Some(items) = indexed["result"].as_array() {
        for item in items {
            if let Some(path) = item["path"].as_str() {
                let path = std::path::PathBuf::from(path);
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    if let Some(candidate) = host.executable.parent() {
        paths.push(candidate.to_path_buf());
    }
    Some(paths)
}

fn selected_path(
    host: &Host,
    path: &str,
    protected: &[std::path::PathBuf],
) -> Option<std::path::PathBuf> {
    let path = checked_directory(Path::new(path)).ok()?;
    if !host.root_allowed(&path) || protected.iter().any(|root| overlaps(&path, root)) {
        return None;
    }
    Some(path)
}

struct Interaction<'a>(&'a Workspace);
impl<'a> Interaction<'a> {
    fn begin(scope: &'a Workspace) -> Option<Self> {
        if !scope.ready.load(Ordering::Acquire) || scope.native_busy.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Self(scope))
    }
}
impl Drop for Interaction<'_> {
    fn drop(&mut self) {
        self.0.native_busy.store(false, Ordering::Release);
    }
}

async fn select_resource(
    host: &Host,
    scope: &Workspace,
    window: &WebviewWindow,
    selection: &Value,
    write: Option<bool>,
    programs: bool,
) -> Value {
    let Some(_interaction) = Interaction::begin(scope) else {
        return rejected("plugin_ui_unavailable");
    };
    let Some(plugin) = selection["pluginKey"]
        .as_str()
        .filter(|key| !key.is_empty() && key.len() <= 128)
    else {
        return rejected("invalid_argument");
    };
    let language = host
        .index
        .invoke("platform.application.language.read", json!({}))
        .await;
    let zh =
        language["result"] == "zh" || language["result"] == "system" && system_language() == "zh";
    let name = selection[if zh { "nameZH" } else { "nameEN" }]
        .as_str()
        .unwrap_or(plugin);
    let title = if zh {
        format!(
            "Reeflat · {name} · 选择{}",
            if programs { "程序" } else { "目录" }
        )
    } else {
        format!(
            "Reeflat · {name} · Select {}",
            if programs { "programs" } else { "folder" }
        )
    };
    let Some(owner) = owner(window, &title) else {
        return rejected("capability_unavailable");
    };
    let Some(paths) = protected_paths(host).await else {
        return rejected("index_unavailable");
    };
    let Some(worker) = worker(host) else {
        return rejected("capability_unavailable");
    };
    let result = async {
        let choice = worker
            .invoke(
                if programs {
                    "native.programs.choose"
                } else {
                    "native.resources.choose"
                },
                owner,
            )
            .await;
        if choice["ok"] != true || choice["result"].is_null() {
            return choice;
        }
        if programs {
            let Some(selected) = choice["result"]
                .as_array()
                .filter(|paths| !paths.is_empty() && paths.len() <= 20)
            else {
                return rejected("invalid_argument");
            };
            if !selected.iter().all(|value| {
                value
                    .as_str()
                    .and_then(|file| Path::new(file).parent())
                    .and_then(|path| checked_directory(path).ok())
                    .is_some_and(|path| host.root_allowed(&path))
            }) {
                return rejected("forbidden");
            }
            return worker
                .invoke(
                    "native.programs.inspect",
                    json!({"paths":selected,"protectedRoots":paths}),
                )
                .await;
        }
        let Some(path) = choice["result"]
            .as_str()
            .and_then(|path| selected_path(host, path, &paths))
        else {
            return rejected("forbidden");
        };
        let input = json!({"path":path,"protectedRoots":paths});
        let checked = worker
            .invoke("native.resources.inspect", input.clone())
            .await;
        if checked["ok"] != true {
            return checked;
        }
        let access = match (zh, write) {
            (true, Some(true)) => "读取和写入",
            (true, _) => "读取",
            (false, Some(true)) => "Read and write",
            _ => "Read",
        };
        let mut access = vec![access];
        if selection["open"] == true {
            access.push(if zh {
                "用系统应用打开"
            } else {
                "Open in system apps"
            });
        }
        if selection["contextMenu"] == true {
            access.push(if zh {
                "使用系统资源菜单"
            } else {
                "Use the system context menu"
            });
        }
        let message = format!(
            "{name} ({plugin})\n{}\n{}",
            path.display(),
            access.join("\n")
        );
        if !confirm(
            scope,
            json!({"title":if zh{"目录访问授权"}else{"Folder access"},"message":message,
            "confirmLabel":if zh{"允许"}else{"Allow"},"cancelLabel":if zh{"取消"}else{"Cancel"}}),
        )
        .await
        {
            return accepted(Value::Null);
        }
        let verified = worker.invoke("native.resources.inspect", input).await;
        if verified["ok"] != true {
            return verified;
        }
        if verified["result"] != checked["result"] {
            return rejected("forbidden");
        }
        checked
    }
    .await;
    desktop::wait_for_kernel(worker).await;
    result
}

pub async fn grant(host: &Host, scope: &Workspace, window: &WebviewWindow, input: &Value) -> Value {
    let (Some(plugin), Some(write)) = (input["plugin"].as_str(), input["write"].as_bool()) else {
        return rejected("invalid_argument");
    };
    let mut cursor = Value::Null;
    for _ in 0..32 {
        let input = if cursor.is_null() {
            json!({"limit":16})
        } else {
            json!({"limit":16,"cursor":cursor})
        };
        let reply = scope.kernel.invoke("platform.plugins.list", input).await;
        if reply["ok"] != true {
            return reply;
        }
        if let Some(row) = reply["result"]["items"].as_array().and_then(|items| {
            items.iter().find(|item| {
                item["key"] == plugin
                    && item["installed"] == true
                    && item["enabled"] == true
                    && item["registered"] == true
            })
        }) {
            let choice = select_resource(
                host,
                scope,
                window,
                &json!({"pluginKey":plugin,"nameZH":row["name"]["zh"],"nameEN":row["name"]["en"],
                "open":false,"contextMenu":false}),
                Some(write),
                false,
            )
            .await;
            if choice["ok"] != true || choice["result"].is_null() {
                return choice;
            }
            return scope
                .kernel
                .invoke(
                    "platform.storage.grant",
                    json!({"pluginKey":plugin,"directory":choice["result"],"write":write}),
                )
                .await;
        }
        cursor = reply["result"]["nextCursor"].clone();
        if cursor.as_str().is_none_or(str::is_empty) {
            break;
        }
    }
    rejected("not_found")
}

pub fn receive(host: Arc<Host>, scope: Arc<Workspace>, app: tauri::AppHandle) {
    let Some(mut frames) = scope.kernel.native_frames() else {
        return;
    };
    let scope = Arc::downgrade(&scope);
    tauri::async_runtime::spawn(async move {
        let mut running: HashMap<String, tauri::async_runtime::JoinHandle<()>> = HashMap::new();
        let (done, mut completed) = tokio::sync::mpsc::unbounded_channel();
        loop {
            tokio::select! {
                Some(id)=completed.recv()=>{running.remove(&id);}
                packet=frames.recv()=>{
                    let Some(packet)=packet else{break;};
                    let Some(scope)=scope.upgrade()else{break;};
                    if let Some(id)=packet["nativeCancel"]["id"].as_str(){
                        if let Some(task)=running.remove(id){task.abort();}
                    }else{
                        let request=packet["nativeCall"].clone();
                        let Some(id)=request["id"].as_str().map(str::to_owned)else{continue;};
                        if !scope.open.load(Ordering::Acquire)||running.len()>=16||running.contains_key(&id){
                            finish(&scope,&id,rejected("capability_unavailable"));continue;
                        }
                        let completed=done.clone();
                        let key=id.clone();
                        let (host,app)=(host.clone(),app.clone());
                        let task=tauri::async_runtime::spawn(async move{
                            let reply=dispatch(&host,&scope,&app,&id,request).await;
                            finish(&scope,&id,reply);
                            let _=completed.send(id);
                        });
                        running.insert(key,task);
                    }
                }
            }
        }
        for (_, task) in running {
            task.abort();
        }
    });
}

fn finish(scope: &Workspace, id: &str, response: Value) {
    let ok = response["ok"] == true;
    let reply = if ok {
        json!({"id":id,"ok":true,"result":response["result"]})
    } else {
        json!({"id":id,"ok":false,"code":response["code"].as_str().unwrap_or("plugin_outcome_unknown")})
    };
    scope
        .kernel
        .control(&json!({"format":1,"nativeReply":reply}));
}

async fn dispatch(
    host: &Host,
    scope: &Arc<Workspace>,
    app: &tauri::AppHandle,
    id: &str,
    request: Value,
) -> Value {
    let Some(method) = request["method"].as_str() else {
        return rejected("invalid_argument");
    };
    let mut input = request["input"].clone();
    if !input.is_object() {
        return rejected("invalid_argument");
    }
    if method == "native.notifications.show" {
        return notify(host, scope, app, id, &input).await;
    }
    if matches!(
        method,
        "native.programs.select" | "native.resources.select" | "native.resources.menu"
    ) && !request["requestId"]
        .as_str()
        .is_some_and(|id| scope.kernel.pending(id))
    {
        return rejected("forbidden");
    }
    if matches!(method, "native.programs.select" | "native.resources.select") {
        let (Ok(_admission), Some(window)) = (
            scope.ui_calls.try_read(),
            app.get_webview_window(&scope.label),
        ) else {
            return rejected("plugin_ui_unavailable");
        };
        return select_resource(
            host,
            scope,
            &window,
            &input,
            None,
            method == "native.programs.select",
        )
        .await;
    }
    let write = match method {
        "native.files.open"
        | "system.desktop.open"
        | "system.applications.open"
        | "system.links.open"
        | "native.resources.open"
        | "native.resources.menu" => true,
        "system.applications.list"
        | "system.applications.icon"
        | "native.resources.list"
        | "native.resources.icon"
        | "system.desktop.list"
        | "system.desktop.icon" => false,
        _ => return rejected("forbidden"),
    };
    let ui_call = if method == "native.resources.menu" {
        let Ok(admission) = scope.ui_calls.try_read() else {
            return rejected("plugin_ui_unavailable");
        };
        Some(admission)
    } else {
        None
    };
    let _interaction = if ui_call.is_some() {
        let Some(interaction) = Interaction::begin(scope) else {
            return rejected("plugin_ui_unavailable");
        };
        let Some(owner) = app
            .get_webview_window(&scope.label)
            .as_ref()
            .and_then(|window| owner(window, "Reeflat"))
        else {
            return rejected("capability_unavailable");
        };
        input["ownerWindow"] = owner["ownerWindow"].clone();
        input["ownerProcessId"] = owner["ownerProcessId"].clone();
        Some(interaction)
    } else {
        None
    };
    if method == "native.files.open" {
        input["dataRoot"] = json!(scope.root);
    }
    if method.starts_with("native.resources.") || method == "system.desktop.open" {
        let Some(paths) = protected_paths(host).await else {
            return rejected("index_unavailable");
        };
        input["protectedRoots"] = json!(paths);
    }
    let Some(worker) = worker(host) else {
        return rejected("capability_unavailable");
    };
    let reply = if write {
        let Some(mut frames) = worker.native_frames() else {
            return rejected("capability_unavailable");
        };
        let call = worker.invoke(method, input);
        tokio::pin!(call);
        let mut claimed = false;
        loop {
            tokio::select! {
                reply=&mut call=>break reply,
                Some(frame)=frames.recv()=>{
                    let call=&frame["nativeCall"];
                    let Some(worker_id)=call["id"].as_str()else{break rejected("plugin_outcome_unknown");};
                    let approved=!claimed && call["method"]=="system.execution.claim"
                        && call["input"]["requestId"].as_str().is_some_and(|id|worker.pending(id))
                        && scope.kernel.claim(id).await["ok"]==true;
                    claimed|=approved;
                    let reply=if approved{json!({"id":worker_id,"ok":true,"result":null})}else{
                        json!({"id":worker_id,"ok":false,"code":"forbidden"})
                    };
                    if !worker.control(&json!({"format":1,"nativeReply":reply})){break rejected("plugin_outcome_unknown");}
                }
            }
        }
    } else {
        worker.invoke(method, input).await
    };
    desktop::wait_for_kernel(worker).await;
    reply
}

#[implement(INotificationActivationCallback)]
struct NotificationActivation(tauri::AppHandle);

#[allow(non_snake_case)]
impl INotificationActivationCallback_Impl for NotificationActivation_Impl {
    fn Activate(
        &self,
        id: &PCWSTR,
        arguments: &PCWSTR,
        _: *const NOTIFICATION_USER_INPUT_DATA,
        _: u32,
    ) -> windows::core::Result<()> {
        if !id.is_null()
            && !arguments.is_null()
            && unsafe { id.to_string() }.is_ok_and(|id| id == app_id())
        {
            if let Ok(key) = unsafe { arguments.to_string() } {
                activate_notice(&self.0, &key);
            }
        }
        Ok(())
    }
}

#[implement(IClassFactory)]
struct NotificationFactory(tauri::AppHandle);

#[allow(non_snake_case)]
impl IClassFactory_Impl for NotificationFactory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        interface: *const GUID,
        result: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let callback: INotificationActivationCallback =
            NotificationActivation(self.0.clone()).into();
        unsafe { callback.query(interface, result).ok() }
    }

    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

pub struct NotificationShortcut {
    path: PathBuf,
    class_name: String,
    cookie: u32,
}

impl Drop for NotificationShortcut {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let app_key = format!(r"Software\Classes\AppUserModelId\{}", app_id());
        unsafe {
            let _ = CoRevokeClassObject(self.cookie);
            if registry_text(HKEY_CURRENT_USER, &app_key, "CustomActivator")
                .ok()
                .flatten()
                .as_deref()
                == Some(&self.class_name)
            {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    wide(&app_key).as_ptr(),
                    wide("CustomActivator").as_ptr(),
                );
            }
            RegDeleteTreeW(
                HKEY_CURRENT_USER,
                wide(&format!(r"Software\Classes\CLSID\{}", self.class_name)).as_ptr(),
            );
        }
    }
}

pub fn prepare_notifications(app: &tauri::AppHandle, host: &Host) -> bool {
    let mut shortcut = host.notification_shortcut.lock().unwrap();
    if shortcut.is_some() {
        return true;
    }
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    if !set_registry_text(
        &format!(r"Software\Classes\AppUserModelId\{}", app_id()),
        "DisplayName",
        application_name(),
    ) {
        return false;
    }
    match register_notification_shortcut(app, &executable) {
        Ok(link) => {
            *shortcut = Some(link);
            crate::tray::trace(&host.installation, "toast.registered", None);
            true
        }
        Err(error) => {
            crate::tray::trace(
                &host.installation,
                &format!("toast.registration.{:08x}", error.code().0),
                None,
            );
            false
        }
    }
}

fn register_notification_shortcut(
    app: &tauri::AppHandle,
    executable: &Path,
) -> windows::core::Result<NotificationShortcut> {
    use std::{
        mem::ManuallyDrop,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };
    use windows::{
        core::{Interface, PCWSTR},
        Win32::{
            Storage::EnhancedStorage::{
                PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID,
            },
            System::{
                Com::{
                    CoCreateInstance, CoTaskMemFree, IPersistFile,
                    StructuredStorage::{
                        InitPropVariantFromCLSID, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0,
                        PROPVARIANT_0_0_0,
                    },
                    CLSCTX_INPROC_SERVER,
                },
                Variant::VT_LPWSTR,
            },
            UI::Shell::{
                FOLDERID_Programs, IShellLinkW, PropertiesSystem::IPropertyStore, SHChangeNotify,
                SHGetKnownFolderPath, SHStrDupW, ShellLink, KF_FLAG_DEFAULT, SHCNE_CREATE,
                SHCNF_FLUSH, SHCNF_PATHW,
            },
        },
    };
    let command = format!("\"{}\"", executable.display());
    let executable: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let programs = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)?;
        let directory = PathBuf::from(std::ffi::OsString::from_wide(programs.as_wide()));
        CoTaskMemFree(Some(programs.0.cast()));
        let filename = directory.join(format!(
            "{}-{}.lnk",
            application_name(),
            Uuid::new_v4().simple()
        ));
        let filename_wide: Vec<_> = filename.as_os_str().encode_wide().chain([0]).collect();
        let class = Uuid::new_v4();
        let clsid = GUID::from_u128(class.as_u128());
        let factory: IClassFactory = NotificationFactory(app.clone()).into();
        let cookie =
            CoRegisterClassObject(&clsid, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)?;
        let registration = NotificationShortcut {
            path: filename,
            class_name: format!("{{{class}}}"),
            cookie,
        };
        let app_key = format!(r"Software\Classes\AppUserModelId\{}", app_id());
        let server_key = format!(
            r"Software\Classes\CLSID\{}\LocalServer32",
            registration.class_name
        );
        if !set_registry_text(&server_key, "", &command)
            || !set_registry_text(&app_key, "CustomActivator", &registration.class_name)
        {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_ACCESSDENIED,
            ));
        }
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(executable.as_ptr()))?;
        let properties: IPropertyStore = link.cast()?;
        let id = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: SHStrDupW(&HSTRING::from(app_id()))?,
                    },
                    ..Default::default()
                }),
            },
        };
        properties.SetValue(&PKEY_AppUserModel_ID, &id)?;
        properties.SetValue(
            &PKEY_AppUserModel_ToastActivatorCLSID,
            &InitPropVariantFromCLSID(&clsid)?,
        )?;
        properties.Commit()?;
        let persistent: IPersistFile = link.cast()?;
        persistent.Save(PCWSTR(filename_wide.as_ptr()), true)?;
        SHChangeNotify(
            SHCNE_CREATE,
            SHCNF_PATHW | SHCNF_FLUSH,
            Some(filename_wide.as_ptr().cast()),
            None,
        );
        Ok(registration)
    }
}

struct Notice {
    owner: String,
    notifier: ToastNotifier,
    toast: ToastNotification,
    token: String,
    expires: Instant,
}

fn notices() -> &'static Mutex<HashMap<String, Notice>> {
    static NOTICES: OnceLock<Mutex<HashMap<String, Notice>>> = OnceLock::new();
    NOTICES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn retire_notifications(owner: &str) {
    let mut notices = notices().lock().unwrap();
    notices.retain(|_, notice| {
        if notice.owner != owner {
            return true;
        }
        let _ = notice.notifier.Hide(&notice.toast);
        false
    });
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

async fn notify(
    host: &Host,
    scope: &Arc<Workspace>,
    app: &tauri::AppHandle,
    id: &str,
    input: &Value,
) -> Value {
    let (Some(token), Some(count), Some(version), Some(preview), Some(key)) = (
        input["token"].as_str().filter(|value| {
            value.len() == 32
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }),
        input["count"]
            .as_u64()
            .filter(|count| (1..=12).contains(count)),
        input["version"].as_u64(),
        input["preview"].as_bool(),
        input["key"]
            .as_str()
            .filter(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())),
    ) else {
        return rejected("invalid_argument");
    };
    let allowed = || {
        let policy = host.policy.lock().unwrap();
        scope.open.load(Ordering::Acquire)
            && policy["enabled"] == true
            && policy["version"].as_u64() == Some(version)
            && policy["showPreview"].as_bool() == Some(preview)
    };
    if !allowed() {
        return rejected("notification_policy_changed");
    }
    let preference = host
        .index
        .invoke("platform.application.language.read", json!({}))
        .await;
    let zh = preference["result"] == "zh"
        || preference["result"] == "system" && system_language() == "zh";
    let title = if preview {
        let Some(title) = input["title"][if zh { "zh" } else { "en" }]
            .as_str()
            .filter(|title| title.chars().count() <= 512 && !title.contains('\0'))
        else {
            return rejected("invalid_argument");
        };
        title
    } else {
        "Reeflat"
    };
    let body = if zh {
        format!("有 {count} 条到期提醒")
    } else {
        format!("Due reminders: {count}")
    };
    if scope.kernel.claim(id).await["ok"] != true {
        return rejected("notification_policy_changed");
    }
    if !allowed() {
        return rejected("notification_policy_changed");
    }
    let key = key.to_owned();
    let token = token.to_owned();
    let title = title.to_owned();
    let scope = Arc::downgrade(scope);
    let (send, result) = oneshot::channel();
    let dispatcher = app.clone();
    let app = app.clone();
    if dispatcher
        .run_on_main_thread(move || {
            let host = app.state::<Arc<Host>>();
            let policy_is_current = {
                let policy = host.policy.lock().unwrap();
                policy["enabled"] == true
                    && policy["version"].as_u64() == Some(version)
                    && policy["showPreview"].as_bool() == Some(preview)
            };
            let shown = policy_is_current && show_notice(&app, scope, key, token, &title, &body);
            if shown {
                crate::tray::trace(&host.installation, "toast.shown", None);
            }
            let _ = send.send(shown);
        })
        .is_err()
    {
        return rejected("capability_unavailable");
    }
    match result.await {
        Ok(true) => accepted(Value::Null),
        Ok(false) => rejected("capability_unavailable"),
        Err(_) => rejected("plugin_outcome_unknown"),
    }
}

fn show_notice(
    app: &tauri::AppHandle,
    scope: std::sync::Weak<Workspace>,
    key: String,
    token: String,
    title: &str,
    body: &str,
) -> bool {
    let Some(workspace) = scope
        .upgrade()
        .filter(|scope| scope.open.load(Ordering::Acquire))
    else {
        return false;
    };
    let mut active = notices().lock().unwrap();
    let now = Instant::now();
    active.retain(|_, notice| {
        if now < notice.expires {
            return true;
        }
        let _ = notice.notifier.Hide(&notice.toast);
        false
    });
    if active.len() >= 12 || active.contains_key(&key) {
        return false;
    }
    let host = app.state::<Arc<Host>>();
    if !prepare_notifications(app, &host) {
        return false;
    }
    let notifier =
        match ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id())) {
            Ok(notifier) => notifier,
            Err(error) => {
                crate::tray::trace(
                    &host.installation,
                    &format!("toast.notifier.{:08x}", error.code().0),
                    None,
                );
                return false;
            }
        };
    match notifier.Setting() {
        Ok(NotificationSetting::Enabled) => {}
        Ok(setting) => {
            crate::tray::trace(
                &host.installation,
                &format!("toast.disabled.{}", setting.0),
                None,
            );
            return false;
        }
        Err(error) => {
            crate::tray::trace(
                &host.installation,
                &format!("toast.permission.{:08x}", error.code().0),
                None,
            );
        }
    }
    let Ok(document) = XmlDocument::new() else {
        return false;
    };
    let source=format!("<toast launch=\"{key}\" duration=\"long\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",xml(title),xml(body));
    if document.LoadXml(&HSTRING::from(source)).is_err() {
        return false;
    }
    let Ok(toast) = ToastNotification::CreateToastNotification(&document) else {
        return false;
    };
    let tag = HSTRING::from(&key[..16]);
    let _ = toast.SetTag(&tag);
    let trace_app = app.clone();
    let label = workspace.label.clone();
    let failure_installation = host.installation.clone();
    let failed =
        TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, args| {
            if let Some(code) = args.as_ref().and_then(|args| args.ErrorCode().ok()) {
                crate::tray::trace(
                    &failure_installation,
                    &format!("toast.rejected.{:08x}", code.0),
                    None,
                );
            }
            Ok(())
        });
    let _ = toast.Failed(&failed);
    let app = app.clone();
    let activation = key.clone();
    let click = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
        activate_notice(&app, &activation);
        Ok(())
    });
    if let Err(error) = toast.Activated(&click).and_then(|_| notifier.Show(&toast)) {
        crate::tray::trace(
            &host.installation,
            &format!("toast.delivery.{:08x}", error.code().0),
            None,
        );
        return false;
    }
    if host.installation.trace {
        let installation = host.installation.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = trace_app.run_on_main_thread(move || {
                let admitted = ToastNotificationManager::History()
                    .and_then(|history| history.GetHistoryWithId(&HSTRING::from(app_id())))
                    .is_ok_and(|history| {
                        history
                            .into_iter()
                            .any(|notice| notice.Tag().is_ok_and(|value| value == tag))
                    });
                if admitted {
                    crate::tray::trace(&installation, "toast.shell_history", None);
                }
            });
        });
    }
    active.insert(
        key,
        Notice {
            owner: label,
            notifier,
            toast,
            token,
            expires: now + Duration::from_secs(600),
        },
    );
    true
}

fn activate_notice(app: &tauri::AppHandle, key: &str) {
    let notice = notices().lock().unwrap().remove(key);
    let Some(notice) = notice.filter(|notice| notice.expires > Instant::now()) else {
        return;
    };
    let host = app.state::<Arc<Host>>();
    if let Some(scope) = host
        .scope(&notice.owner)
        .filter(|scope| scope.open.load(Ordering::Acquire))
    {
        crate::tray::trace(&host.installation, "toast.clicked", None);
        scope.queue_event("notifications.activate", &notice.token);
        crate::tray::resume(app, &scope.label);
    }
}

pub fn notification_result(scope: &Workspace, input: &Value) -> Value {
    let (Some(surface), Some(generation), Some(request), Some(ok)) = (
        input["surfaceId"].as_str(),
        input["generation"].as_u64(),
        input["requestId"].as_str(),
        input["ok"].as_bool(),
    ) else {
        return rejected("invalid_argument");
    };
    let mut notices = scope.ui_notices.lock().unwrap();
    if !scope.views.valid(surface, generation)
        || !notices
            .get(request)
            .is_some_and(|receipt| receipt.surface == surface && receipt.generation == generation)
    {
        return rejected("forbidden");
    }
    if let Some(receipt) = notices.remove(request) {
        let _ = receipt.sender.send(ok);
    }
    accepted(Value::Null)
}

pub struct NoticeReceipt {
    pub surface: String,
    generation: u64,
    sender: oneshot::Sender<bool>,
}

pub async fn view_notice(scope: &Workspace, input: Value) -> Value {
    let (Some(surface), Some(generation), Some(action), Some(key)) = (
        input["surfaceId"].as_str(),
        input["generation"].as_u64(),
        input["action"].as_str(),
        input["key"].as_str(),
    ) else {
        return rejected("invalid_argument");
    };
    if !scope.ready.load(Ordering::Acquire) || !scope.views.valid(surface, generation) {
        return rejected("view_unavailable");
    }
    if key.is_empty()
        || key.len() > 128
        || key.contains('\0')
        || !matches!(action, "show" | "update" | "close")
    {
        return rejected("invalid_argument");
    }
    let message = input["message"]
        .as_str()
        .filter(|message| !message.is_empty() && message.len() <= 2048);
    let tone = input["tone"]
        .as_str()
        .filter(|tone| matches!(*tone, "info" | "success" | "warning" | "error" | "progress"));
    let duration = input["duration"]
        .as_u64()
        .filter(|duration| *duration <= 3600000);
    if action != "close" && message.is_none() {
        return rejected("invalid_argument");
    }
    let request = Uuid::new_v4().to_string();
    let (sender, receiver) = oneshot::channel();
    {
        let mut notices = scope.ui_notices.lock().unwrap();
        if notices.len() >= 32 {
            return rejected("limit_exceeded");
        }
        notices.insert(
            request.clone(),
            NoticeReceipt {
                surface: surface.to_owned(),
                generation,
                sender,
            },
        );
    }
    scope.emit(
        "notifications.message",
        json!({"surfaceId":surface,"requestId":request,"key":key,"action":action,
        "message":message,"tone":tone,"duration":duration}),
    );
    let confirmed = tokio::time::timeout(Duration::from_secs(4), receiver).await;
    scope.ui_notices.lock().unwrap().remove(&request);
    if matches!(confirmed, Ok(Ok(true))) {
        accepted(Value::Null)
    } else {
        rejected("plugin_outcome_unknown")
    }
}
