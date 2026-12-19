mod desktop;
mod loopback;
mod native;
mod sidecar;
mod startup;
mod supervisor;
mod tray;
mod updates;
mod views;
mod windows_child;

use serde_json::{json, Value};
use sidecar::Sidecar;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env,
    error::Error,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use tauri::{
    ipc::Channel, webview::Color, AppHandle, Manager, RunEvent, UriSchemeResponder, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::{oneshot, RwLock};
use uuid::Uuid;
use views::Views;

type Failure = Box<dyn Error>;
const WORKBENCH: &str = "http://tauri.localhost";
const APP_ID: &str = "app.reeflat.desktop";
const DEV_APP_ID: &str = "app.reeflat.desktop.dev";
static IDENTITY: OnceLock<String> = OnceLock::new();

fn app_id() -> &'static str {
    IDENTITY.get().map(String::as_str).unwrap_or(DEV_APP_ID)
}

fn application_name() -> &'static str {
    if app_id() == APP_ID {
        "Reeflat"
    } else {
        "Reeflat Dev"
    }
}

#[derive(Clone)]
struct Installation {
    profile: PathBuf,
    trace: bool,
    safe_mode: bool,
}

impl Installation {
    fn read(trace: bool, safe_mode: bool) -> Result<Self, Failure> {
        let roaming = PathBuf::from(env::var_os("APPDATA").ok_or("APPDATA is unavailable")?);
        let profile = roaming.join(if app_id() == APP_ID {
            "Reeflat"
        } else {
            "ReeflatDev"
        });
        std::fs::create_dir_all(&profile)?;
        Ok(Self {
            profile: checked_directory(&profile)?,
            trace,
            safe_mode,
        })
    }
}

#[derive(Default)]
struct Launch {
    workspace: Option<PathBuf>,
    choose: bool,
    silent: bool,
    trace: bool,
    safe_mode: bool,
}

impl Launch {
    fn read(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Self, Failure> {
        let mut launch = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--workspace") if launch.workspace.is_none() => {
                    let path = PathBuf::from(arguments.next().ok_or("workspace path is missing")?);
                    if !path.is_absolute() {
                        return Err("expected an absolute workspace path".into());
                    }
                    launch.workspace = Some(path);
                }
                Some("--choose-workspace") => launch.choose = true,
                Some("--trace-lifecycle") => launch.trace = true,
                Some("--safe-mode") => launch.safe_mode = true,
                Some("--silent") => launch.silent = true,
                Some("-Embedding") => (),
                _ => return Err("invalid Reeflat launch option".into()),
            }
        }
        Ok(launch)
    }
}

fn overlaps(first: &Path, second: &Path) -> bool {
    let first = PathBuf::from(first.as_os_str().to_ascii_lowercase());
    let second = PathBuf::from(second.as_os_str().to_ascii_lowercase());
    first.starts_with(&second) || second.starts_with(&first)
}

fn checked_directory(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        let directory = path.canonicalize()?;
        let mut components = directory.components();
        if directory.is_dir() {
            if let Some(Component::Prefix(prefix)) = components.next() {
                if let Prefix::VerbatimDisk(drive) = prefix.kind() {
                    let mut normalized = PathBuf::from(format!("{}:\\", char::from(drive)));
                    normalized.extend(components.skip(1));
                    return Ok(normalized);
                }
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected an absolute local directory",
    ))
}

struct Host {
    installation: Installation,
    executable: PathBuf,
    index: Arc<Sidecar>,
    windows: Mutex<HashMap<String, Arc<Workspace>>>,
    policy: Mutex<Value>,
    focused: Mutex<Option<String>>,
    notification_shortcut: Mutex<Option<native::NotificationShortcut>>,
    quitting: AtomicBool,
    updates: updates::Updates,
}

struct Workspace {
    root: PathBuf,
    label: String,
    key: Mutex<Option<String>>,
    detaching: Mutex<Option<bool>>,
    kernel: Arc<Sidecar>,
    api: tokio::sync::Mutex<loopback::LocalApi>,
    ui_calls: RwLock<()>,
    views: Views,
    subscriptions: Mutex<HashSet<String>>,
    open: AtomicBool,
    ready: AtomicBool,
    events: Mutex<Option<Channel<Value>>>,
    close_check: Mutex<Option<tray::Departure>>,
    confirmations: Mutex<HashMap<String, (Value, oneshot::Sender<bool>)>>,
    update_frozen: AtomicBool,
    ui_notices: Mutex<HashMap<String, native::NoticeReceipt>>,
    pending_events: Mutex<VecDeque<(&'static str, String)>>,
    presentation: Mutex<Value>,
    wake_time: Mutex<Option<std::time::Instant>>,
    receipts: Mutex<HashMap<String, Vec<Value>>>,
    normal_geometry: Mutex<Option<Value>>,
    native_busy: AtomicBool,
    startup_error: Option<&'static str>,
}

impl Workspace {
    fn emit(&self, kind: &str, value: Value) {
        if let Some(channel) = self.events.lock().unwrap().as_ref() {
            let _ = channel.send(json!({"kind":kind,"value":value}));
        }
    }

    fn queue_event(&self, kind: &'static str, value: &str) {
        let mut queue = self.pending_events.lock().unwrap();
        if self.ready.load(Ordering::Acquire) {
            self.emit(kind, json!(value));
        } else if queue.len() < 24 && !queue.iter().any(|item| item.0 == kind && item.1 == value) {
            queue.push_back((kind, value.to_owned()));
        }
    }

    fn workbench_action(&self, action: &str) {
        self.queue_event("workbench.action", action);
    }

    fn clear_view(&self, surface: &str) {
        self.views.revoke(surface);
        self.ui_notices
            .lock()
            .unwrap()
            .retain(|_, receipt| receipt.surface != surface);
        self.emit(
            "notifications.message",
            json!({"surfaceId":surface,"action":"clear","key":""}),
        );
    }

    async fn broker(&self, window_key: &str, request: &Value) -> Value {
        let Some(operation) = request["operationId"]
            .as_str()
            .filter(|name| !name.is_empty() && name.len() <= 128)
        else {
            return rejected("invalid_argument");
        };
        if operation.starts_with("native.")
            || matches!(
                operation,
                "platform.system.actions.observe"
                    | "platform.local-api.read"
                    | "platform.local-api.configure"
            )
        {
            return rejected("forbidden");
        }
        let input = &request["input"];
        let surface = input["surfaceId"].as_str();
        if operation.starts_with("platform.views.") && operation != "platform.views.open"
            || operation.starts_with("platform.dialogs.")
        {
            if !surface
                .zip(request["generation"].as_u64())
                .is_some_and(|(surface, generation)| self.views.valid(surface, generation))
            {
                return rejected("view_unavailable");
            }
        }
        if operation == "platform.views.close" {
            self.clear_view(surface.unwrap());
        }
        let search = if operation == "platform.search.query" {
            request["id"].as_str().map(|id| (window_key, id))
        } else {
            None
        };
        let mut reply = self
            .kernel
            .invoke_owned(operation, input.clone(), search)
            .await;
        if reply["ok"] == true {
            if operation == "platform.events.subscribe" {
                if let Some(id) = reply["result"]["subscriptionId"].as_str() {
                    self.subscriptions.lock().unwrap().insert(id.to_owned());
                }
            } else if operation == "platform.events.close" {
                if let Some(id) = input["subscriptionId"].as_str() {
                    self.subscriptions.lock().unwrap().remove(id);
                }
            }
        }
        if operation == "platform.views.open"
            && reply["ok"] == true
            && !self.views.register(&reply["result"])
        {
            let closing = self
                .kernel
                .invoke(
                    "platform.views.close",
                    json!({"surfaceId":reply["result"]["surfaceId"]}),
                )
                .await;
            return rejected(if closing["ok"] == true {
                "capability_unavailable"
            } else {
                "unknown"
            });
        }
        if reply["code"] == "view_unavailable"
            || operation == "platform.views.describe" && reply["code"] == "not_found"
        {
            if let Some(surface) = surface {
                self.clear_view(surface);
            }
        }
        if matches!(
            operation,
            "platform.account.browser.start" | "platform.account.portal"
        ) && reply["ok"] == true
        {
            desktop::open_account(operation, &mut reply);
        }
        self.retain_receipts(&mut reply)
    }

    fn retain_receipts(&self, reply: &mut Value) -> Value {
        let Some(fields) = reply.as_object_mut() else {
            return rejected("unknown");
        };
        if let Some(receipts) = fields.remove("systemReceipts") {
            let Some(delivery) = fields.get("id").and_then(Value::as_str).map(str::to_owned) else {
                return rejected("plugin_outcome_unknown");
            };
            let Some(receipts) = receipts.as_array().filter(|items| {
                items.len() <= 64
                    && items.iter().all(|item| {
                        ["installationId", "requestId"].iter().all(|key| {
                            item[key].as_str().is_some_and(|id| {
                                Uuid::parse_str(id).is_ok_and(|id| id.get_version_num() == 7)
                            })
                        })
                    })
            }) else {
                return rejected("plugin_outcome_unknown");
            };
            if !receipts.is_empty()
                && !matches!(
                    fields.get("code").and_then(Value::as_str),
                    Some("unknown" | "plugin_outcome_unknown")
                )
            {
                let mut pending = self.receipts.lock().unwrap();
                if pending.len() >= 128 {
                    return rejected("plugin_outcome_unknown");
                }
                pending.insert(delivery.clone(), receipts.to_owned());
                fields.insert("systemDelivery".into(), json!(delivery));
            }
        }
        reply.clone()
    }

    async fn observe(&self, delivery: &str) -> Value {
        let Some(receipts) = self.receipts.lock().unwrap().get(delivery).cloned() else {
            return rejected("not_found");
        };
        let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
        for receipt in &receipts {
            groups
                .entry(receipt["installationId"].as_str().unwrap())
                .or_default()
                .push(receipt["requestId"].as_str().unwrap());
        }
        for (installation, requests) in groups {
            let reply = self
                .kernel
                .invoke(
                    "platform.system.actions.observe",
                    json!({"installationId":installation,"requestIds":requests}),
                )
                .await;
            if reply["ok"] != true {
                return reply;
            }
        }
        self.receipts.lock().unwrap().remove(delivery);
        accepted(Value::Null)
    }
}

impl Host {
    fn scope(&self, label: &str) -> Option<Arc<Workspace>> {
        self.windows.lock().unwrap().get(label).cloned()
    }

    fn authorized(&self, window: &WebviewWindow, key: &str) -> Option<Arc<Workspace>> {
        self.scope(window.label()).filter(|scope| {
            scope.open.load(Ordering::Acquire) && scope.key.lock().unwrap().as_deref() == Some(key)
        })
    }

    fn publish(&self, kind: &str, value: Value) {
        for scope in self.windows.lock().unwrap().values() {
            scope.emit(kind, value.clone());
        }
    }

    fn needs_window(&self, app: &AppHandle, root: &Path) -> Result<bool, Failure> {
        if self.updates.draining() {
            return Err("update_in_progress".into());
        }
        if !self.root_allowed(root) {
            return Err("protected_path".into());
        }
        let existing = self
            .windows
            .lock()
            .unwrap()
            .iter()
            .find(|(_, scope)| {
                !scope.root.as_os_str().is_empty()
                    && overlaps(&scope.root, root)
                    && scope.kernel.workspace_error().is_none()
            })
            .map(|(label, _)| label.clone());
        if let Some(label) = existing {
            let existing = self.scope(&label).ok_or("workspace_unavailable")?;
            if !existing
                .root
                .as_os_str()
                .eq_ignore_ascii_case(root.as_os_str())
            {
                return Err("protected_path".into());
            }
            tray::resume(app, &label);
            return Ok(false);
        }
        if self.windows.lock().unwrap().len() >= 8 {
            return Err("window limit reached".into());
        }
        Ok(true)
    }

    async fn workspace_kernel(&self, root: &Path, selected: bool) -> io::Result<Arc<Sidecar>> {
        let identity = self
            .index
            .invoke("platform.data-spaces.expected", json!({"path":root}))
            .await;
        let expected = match identity["result"].as_str() {
            Some("") => "unregistered",
            Some(id) => id,
            None => return Err(io::Error::other("workspace_identity_lost")),
        };
        let policy = self.policy.lock().unwrap().to_string();
        let mut arguments = vec![
            OsStr::new("--root"),
            root.as_os_str(),
            OsStr::new("--system-bridge"),
            OsStr::new("--desktop-http"),
            OsStr::new("--indexed-space"),
            OsStr::new(expected),
            OsStr::new("--account-installation-dir"),
            self.installation.profile.as_os_str(),
        ];
        if self.installation.safe_mode {
            arguments.push(OsStr::new("--safe-mode"));
        }
        if policy != "null" {
            arguments.extend([OsStr::new("--notification-policy"), OsStr::new(&policy)]);
        }
        if selected {
            arguments.push(OsStr::new("--directory-selection=selected"));
        }
        Sidecar::spawn(&self.executable, &arguments).map(Arc::new)
    }

    fn open(
        self: &Arc<Self>,
        app: &AppHandle,
        root: PathBuf,
        prepared: Option<Arc<Sidecar>>,
        startup: &desktop::Startup,
    ) -> Result<bool, Failure> {
        let canonical = checked_directory(&root).map_err(|_| "unsafe_path")?;
        if prepared.is_some() && canonical != root {
            return Err("unsafe_path".into());
        }
        let root = canonical;
        if !self.needs_window(app, &root)? {
            return Ok(false);
        }
        let kernel = match prepared {
            Some(kernel) => kernel,
            None => tauri::async_runtime::block_on(self.workspace_kernel(&root, false))?,
        };
        let scope = self.add_window(app, root, kernel, startup, None)?;
        native::receive(self.clone(), scope.clone(), app.clone());
        crate::startup::observe(scope.clone());
        let index_host = self.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let description = scope
                .kernel
                .invoke("platform.storage.describe", json!({}))
                .await;
            if let Some(space) = description["result"]["spaceId"].as_str() {
                tray::trace(&index_host.installation, "kernel.root_ready", None);
                let _ = index_host
                    .index
                    .invoke(
                        "platform.data-spaces.remember",
                        json!({"path":scope.root,"spaceId":space}),
                    )
                    .await;
                index_host.publish("spaces", Value::Null);
                let closing = index_host.clone();
                let active = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let picker = closing
                        .windows
                        .lock()
                        .unwrap()
                        .values()
                        .find(|scope| {
                            scope.root.as_os_str().is_empty()
                                || scope.kernel.workspace_error().is_some()
                        })
                        .cloned();
                    if let Some(picker) = picker {
                        let window = active.get_webview_window(&picker.label);
                        tray::close_root(&active, picker, window);
                    }
                });
                desktop::local_api(&app, &scope, "api.state", Value::Null).await;
            }
        });
        Ok(true)
    }

    fn root_allowed(&self, root: &Path) -> bool {
        !overlaps(root, &self.installation.profile)
            && self.installation.profile.parent().is_some_and(|roaming| {
                ["Reeflat", "ReeflatDev"].iter().all(|name| {
                    let profile = roaming.join(name);
                    !overlaps(root, &profile)
                        && !checked_directory(&profile)
                            .is_ok_and(|profile| overlaps(root, &profile))
                })
            })
            && self
                .executable
                .parent()
                .is_some_and(|directory| !overlaps(root, directory))
    }

    fn picker(
        self: &Arc<Self>,
        app: &AppHandle,
        startup: &desktop::Startup,
        error: Option<&'static str>,
    ) -> Result<(), Failure> {
        if self.updates.draining() {
            return Err("update_in_progress".into());
        }
        let existing = self
            .windows
            .lock()
            .unwrap()
            .values()
            .find(|scope| scope.root.as_os_str().is_empty())
            .cloned();
        if let Some(scope) = existing {
            tray::resume(app, &scope.label);
        } else {
            self.add_window(app, PathBuf::new(), self.index.clone(), startup, error)?;
        }
        Ok(())
    }

    fn add_window(
        &self,
        app: &AppHandle,
        root: PathBuf,
        kernel: Arc<Sidecar>,
        startup: &desktop::Startup,
        startup_error: Option<&'static str>,
    ) -> Result<Arc<Workspace>, Failure> {
        let label = format!("workbench-{}", Uuid::new_v4());
        let scope = Arc::new(Workspace {
            root,
            label: label.clone(),
            key: Mutex::new(None),
            detaching: Mutex::new(None),
            kernel,
            api: tokio::sync::Mutex::new(loopback::LocalApi::default()),
            ui_calls: RwLock::new(()),
            views: Views::default(),
            subscriptions: Mutex::new(HashSet::new()),
            open: AtomicBool::new(true),
            ready: AtomicBool::new(false),
            events: Mutex::new(None),
            close_check: Mutex::new(None),
            confirmations: Mutex::new(HashMap::new()),
            update_frozen: AtomicBool::new(false),
            ui_notices: Mutex::new(HashMap::new()),
            pending_events: Mutex::new(VecDeque::new()),
            presentation: Mutex::new(Value::Null),
            wake_time: Mutex::new(None),
            receipts: Mutex::new(HashMap::new()),
            normal_geometry: Mutex::new(None),
            native_busy: AtomicBool::new(false),
            startup_error,
        });
        let cascade = {
            let mut windows = self.windows.lock().unwrap();
            let cascade = windows.len();
            windows.insert(label.clone(), scope.clone());
            cascade
        };
        if let Err(error) = self.mount(app, &scope, startup, cascade) {
            self.windows.lock().unwrap().remove(&label);
            return Err(error);
        }
        *self.focused.lock().unwrap() = Some(label.clone());
        Ok(scope)
    }

    fn mount(
        &self,
        app: &AppHandle,
        scope: &Workspace,
        startup: &desktop::Startup,
        cascade: usize,
    ) -> Result<(), Failure> {
        let key = Uuid::new_v4().simple().to_string();
        let presentation = scope.presentation.lock().unwrap().clone();
        let initial = format!("if(window===window.top&&location.origin==={}){{Object.defineProperties(window,{{__REEFLAT_TAURI_WINDOW__:{{value:{}}},__REEFLAT_TAURI_PRESENTATION__:{{value:{}}}}});document.addEventListener('DOMContentLoaded',()=>{{document.documentElement.dataset.rfMode={};}},{{once:true}});}}",
            json!(WORKBENCH),json!(key),presentation,json!(startup.appearance));

        *scope.key.lock().unwrap() = Some(key);
        let window =
            WebviewWindowBuilder::new(app, &scope.label, WebviewUrl::App("index.html".into()))
                .title(application_name())
                .decorations(false)
                .inner_size(1280.0, 800.0)
                .min_inner_size(360.0, 480.0)
                .visible(false)
                .disable_drag_drop_handler()
                .data_directory(self.installation.profile.join("webview2"))
                .additional_browser_args("--disable-gpu")
                .theme(desktop::theme(&startup.appearance))
                .background_color(if startup.dark() {
                    Color(17, 19, 23, 255)
                } else {
                    Color(244, 244, 245, 255)
                })
                .initialization_script(initial)
                .on_navigation(|url| url.origin().ascii_serialization() == WORKBENCH)
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .build();
        let window = match window {
            Ok(window) => window,
            Err(error) => {
                scope.key.lock().unwrap().take();
                return Err(error.into());
            }
        };
        let saved = scope.normal_geometry.lock().unwrap().clone();
        desktop::restore(
            &window,
            saved.as_ref().unwrap_or(&startup.geometry),
            cascade,
        );
        let _ = window.set_zoom(startup.zoom);
        Ok(())
    }
}

fn accepted(result: Value) -> Value {
    json!({"ok":true,"result":result})
}
fn rejected(code: &str) -> Value {
    json!({"ok":false,"code":code})
}

#[tauri::command]
fn host_events(
    window: WebviewWindow,
    host: tauri::State<'_, Arc<Host>>,
    window_key: String,
    channel: Channel<Value>,
) -> Result<(), ()> {
    let scope = host.authorized(&window, &window_key).ok_or(())?;
    *scope.events.lock().unwrap() = Some(channel);
    Ok(())
}

#[tauri::command]
async fn host_call(
    window: WebviewWindow,
    host: tauri::State<'_, Arc<Host>>,
    window_key: String,
    action: String,
    input: Value,
) -> Result<Value, ()> {
    let Some(scope) = host.authorized(&window, &window_key) else {
        return Ok(rejected("forbidden"));
    };
    if scope.root.as_os_str().is_empty()
        && !matches!(
            action.as_str(),
            "spaces.state"
                | "spaces.action"
                | "dialogs.confirm"
                | "language.read"
                | "language.write"
                | "appearance.read"
                | "window.state"
                | "window.action"
                | "window.drag"
                | "lifecycle.picker"
                | "lifecycle.startup"
        )
    {
        return Ok(rejected("forbidden"));
    }
    let lifecycle = action.starts_with("lifecycle.");
    if !lifecycle && scope.update_frozen.load(Ordering::Acquire) {
        return Ok(rejected("update_in_progress"));
    }
    let _admission = if lifecycle || action == "update.install" {
        None
    } else {
        let Ok(admission) = scope.ui_calls.try_read() else {
            return Ok(rejected("busy"));
        };
        if host.authorized(&window, &window_key).is_none()
            || scope.update_frozen.load(Ordering::Acquire)
        {
            return Ok(rejected("forbidden"));
        }
        let polling = action == "broker" && input["operationId"] == "platform.events.next";
        (!polling).then_some(admission)
    };
    let reply = match action.as_str() {
        "broker" => scope.broker(&window_key, &input).await,
        "broker.cancel" => match input["id"].as_str() {
            Some(id) if scope.kernel.cancel_search(&window_key, id) => json!({"ok":true}),
            _ => rejected("invalid_argument"),
        },
        "broker.observed" => match input["delivery"].as_str() {
            Some(delivery) => scope.observe(delivery).await,
            None => rejected("invalid_argument"),
        },
        "views.document" => {
            let ticket = input["surfaceId"]
                .as_str()
                .zip(input["generation"].as_u64())
                .zip(input["document"].as_str())
                .and_then(|((surface, generation), document)| {
                    scope.views.prepare(surface, generation, document)
                });
            ticket
                .map(|url| accepted(json!({"url":url})))
                .unwrap_or_else(|| rejected("view_unavailable"))
        }
        _ => desktop::dispatch(host.inner().clone(), scope.clone(), window, &action, input).await,
    };
    Ok(reply)
}

fn view_resource(
    context: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let host = context.app_handle().state::<Arc<Host>>();
    let ticket = request
        .uri()
        .path()
        .strip_prefix('/')
        .filter(|path| path.len() == 36)
        .and_then(|path| Uuid::parse_str(path).ok());
    let scope = host.scope(context.webview_label());
    if request.method() != tauri::http::Method::GET
        || request.uri().query().is_some()
        || request
            .headers()
            .get("sec-fetch-dest")
            .is_some_and(|dest| dest != "iframe")
    {
        responder.respond(views::response(None));
        return;
    }
    let Some((scope, document)) = scope
        .zip(ticket)
        .and_then(|(scope, ticket)| scope.views.take(ticket).map(|document| (scope, document)))
    else {
        responder.respond(views::response(None));
        return;
    };
    tauri::async_runtime::spawn(async move {
        let reply = scope
            .kernel
            .invoke(
                "platform.views.describe",
                json!({"surfaceId":document.surface}),
            )
            .await;
        let valid = reply["ok"] == true
            && reply["result"]["generation"].as_u64() == Some(document.generation)
            && scope.open.load(Ordering::Acquire)
            && scope.views.valid(&document.surface, document.generation);
        responder.respond(views::response(valid.then_some(document)));
    });
}

fn run_desktop() -> Result<(), Failure> {
    let launch = Launch::read(env::args_os().skip(1))?;
    let context = tauri::generate_context!();
    let identifier = &context.config().identifier;
    if ![APP_ID, DEV_APP_ID].contains(&identifier.as_str()) {
        return Err("unsupported desktop identity".into());
    }
    IDENTITY
        .set(identifier.clone())
        .map_err(|_| "desktop identity already set")?;
    let mut installation = Installation::read(launch.trace, launch.safe_mode)?;
    if supervisor::dispatch(&launch, &installation.profile)? {
        return Ok(());
    }
    installation.safe_mode |= installation.profile.join(".reeflat-safe-mode").exists();
    tray::trace(&installation, "host.started", None);
    let executable = env::current_exe()?.with_file_name("reeflat-kernel.exe");
    native::set_identity();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, arguments, _| {
            tray::open_instance(app, &arguments);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("reeflat-view", view_resource)
        .invoke_handler(tauri::generate_handler![host_call, host_events])
        .setup(move |app| {
            if !supervisor::guarded() {
                return Err("startup already in progress".into());
            }
            supervisor::report("index");
            let index = Sidecar::spawn(
                &executable,
                &[
                    OsStr::new("--workspace-index"),
                    installation.profile.as_os_str(),
                ],
            )?;
            let host = Arc::new(Host {
                installation,
                executable,
                index: Arc::new(index),
                windows: Mutex::new(HashMap::new()),
                policy: Mutex::new(Value::Null),
                focused: Mutex::new(None),
                notification_shortcut: Mutex::new(None),
                quitting: AtomicBool::new(false),
                updates: updates::Updates::default(),
            });
            host.updates.read_boot(
                &host.installation.profile,
                &app.package_info().version.to_string(),
            );
            updates::cleanup(&host.installation.profile);
            app.manage(host.clone());
            startup::monitor(app.handle(), &host);
            let (startup, policy, target) = tauri::async_runtime::block_on(async {
                let startup = desktop::Startup::read(&host.index);
                let policy = host
                    .index
                    .invoke("platform.application.notifications.read", json!({}));
                let target = async {
                    if launch.choose || launch.workspace.is_some() {
                        return if launch.choose {
                            None
                        } else {
                            launch.workspace
                        };
                    }
                    let (preferences, spaces) = tokio::join!(
                        host.index
                            .invoke("platform.application.window.read", json!({})),
                        host.index.invoke("platform.data-spaces.list", json!({})),
                    );
                    if preferences["result"]["startupBehavior"] == "choose-space" {
                        return None;
                    }
                    spaces["result"][0]["path"].as_str().map(PathBuf::from)
                };
                tokio::join!(startup, policy, target)
            });
            if policy["ok"] == true {
                *host.policy.lock().unwrap() = policy["result"].clone();
                if policy["result"]["enabled"] == true {
                    native::prepare_notifications(app.handle(), &host);
                }
            }
            tray::trace(&host.installation, "host.index_ready", None);
            supervisor::report("space");
            let opened = target.map(|root| host.open(app.handle(), root, None, &startup));
            match opened {
                Some(Ok(_)) => (),
                Some(Err(error)) => host.picker(
                    app.handle(),
                    &startup,
                    Some(desktop::workspace_error(error.as_ref())),
                )?,
                None => host.picker(app.handle(), &startup, None)?,
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let Some(view) = window.app_handle().get_webview_window(window.label()) {
                let host = window.app_handle().state::<Arc<Host>>();
                if let Some(scope) = host.scope(view.label()) {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        tray::depart(view.app_handle(), scope, tray::Destination::Close);
                    } else {
                        if matches!(event, WindowEvent::Focused(true)) {
                            *host.focused.lock().unwrap() = Some(scope.label.clone());
                        }
                        desktop::window_event(&view, &scope, event);
                    }
                }
            }
        })
        .build(context)?
        .run(|app, event| {
            if let RunEvent::ExitRequested { api, code, .. } = event {
                let host = app.state::<Arc<Host>>();
                if !host.quitting.load(Ordering::Acquire) {
                    api.prevent_exit();
                    if code.is_some() {
                        tray::close_all(app);
                    }
                }
            }
        });
    Ok(())
}

pub fn run() {
    if let Err(error) = run_desktop() {
        eprintln!("Reeflat Tauri: {error}");
        std::process::exit(1);
    }
}
