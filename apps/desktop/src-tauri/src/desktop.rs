use crate::{accepted, checked_directory, native, rejected, tray, Host, Workspace};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Theme, WebviewWindow, WindowEvent,
};
use tokio::sync::oneshot;

pub struct Startup {
    pub appearance: String,
    pub zoom: f64,
    pub geometry: Value,
}

impl Startup {
    pub async fn read(index: &crate::Sidecar) -> Self {
        let (appearance, zoom, geometry) = tokio::join!(
            index.invoke("platform.application.appearance-mode.read", json!({})),
            index.invoke("platform.application.ui-zoom.read", json!({})),
            index.invoke("platform.application.window-geometry.read", json!({})),
        );
        Self {
            appearance: appearance["result"].as_str().unwrap_or("system").to_owned(),
            zoom: zoom["result"]["value"].as_f64().unwrap_or(100.0) / 100.0,
            geometry: geometry["result"].clone(),
        }
    }

    pub fn dark(&self) -> bool {
        self.appearance == "dark" || self.appearance == "system" && native::system_dark()
    }
}

pub fn theme(mode: &str) -> Option<Theme> {
    match mode {
        "dark" => Some(Theme::Dark),
        "light" => Some(Theme::Light),
        _ => None,
    }
}

pub fn restore(window: &WebviewWindow, geometry: &Value, cascade: usize) {
    let Some(primary) = window.primary_monitor().ok().flatten() else {
        return;
    };
    let monitors = window.available_monitors().unwrap_or_default();
    let old = &geometry["bounds"];
    let match_monitor = monitors.iter().find(|monitor| {
        let area = monitor.work_area();
        let x = old["x"].as_i64().unwrap_or(i64::MIN);
        let y = old["y"].as_i64().unwrap_or(i64::MIN);
        x >= i64::from(area.position.x)
            && y >= i64::from(area.position.y)
            && x < i64::from(area.position.x) + i64::from(area.size.width)
            && y < i64::from(area.position.y) + i64::from(area.size.height)
    });
    let monitor = match_monitor.unwrap_or(&primary);
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let previous_scale = geometry["scale"]
        .as_f64()
        .filter(|value| (0.5..=5.0).contains(value))
        .unwrap_or(scale);
    let width = (old["width"].as_f64().unwrap_or(1280.0 * previous_scale) * scale / previous_scale)
        .round() as u32;
    let height = (old["height"].as_f64().unwrap_or(800.0 * previous_scale) * scale / previous_scale)
        .round() as u32;
    let width = width.max((360.0 * scale) as u32).min(area.size.width);
    let height = height.max((480.0 * scale) as u32).min(area.size.height);
    let shift = (28.0 * scale * cascade as f64).round() as i64;
    let x = clamp_axis(
        match_monitor.and_then(|_| old["x"].as_i64()),
        area.position.x,
        area.size.width,
        width,
        shift,
    );
    let y = clamp_axis(
        match_monitor.and_then(|_| old["y"].as_i64()),
        area.position.y,
        area.size.height,
        height,
        shift,
    );
    let _ = window.set_size(PhysicalSize::new(width, height));
    let _ = window.set_position(PhysicalPosition::new(x, y));
    if cascade == 0 && geometry["maximized"] == true {
        let _ = window.maximize();
    }
}

fn clamp_axis(preferred: Option<i64>, start: i32, available: u32, size: u32, shift: i64) -> i32 {
    let start = i64::from(start);
    let remaining = i64::from(available.saturating_sub(size));
    let preferred = preferred.unwrap_or(start + remaining / 2);
    preferred
        .saturating_add(shift)
        .clamp(start, start + remaining) as i32
}

fn current_geometry(window: &WebviewWindow) -> Option<Value> {
    if window.is_maximized().ok()? || window.is_minimized().ok()? || window.is_fullscreen().ok()? {
        return None;
    }
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let monitor = window.current_monitor().ok().flatten()?;
    let area = monitor.work_area();
    Some(json!({
        "format":1,
        "bounds":{"x":position.x,"y":position.y,"width":size.width,"height":size.height},
        "workArea":{"x":area.position.x,"y":area.position.y,"width":area.size.width,"height":area.size.height},
        "maximized":false,
        "scale":monitor.scale_factor(),
    }))
}

fn state(window: &WebviewWindow) -> Value {
    json!({"title":window.title().unwrap_or_else(|_|"Reeflat".to_owned()),
        "maximized":window.is_maximized().unwrap_or(false),"fullscreen":window.is_fullscreen().unwrap_or(false),
        "focused":window.is_focused().unwrap_or(false)})
}

pub fn window_event(window: &WebviewWindow, scope: &Workspace, event: &WindowEvent) {
    match event {
        WindowEvent::Moved(_)
        | WindowEvent::Resized(_)
        | WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(geometry) = current_geometry(window) {
                *scope.normal_geometry.lock().unwrap() = Some(geometry);
            }
            scope.emit("window.state", state(window));
        }
        WindowEvent::Focused(_) => scope.emit("window.state", state(window)),
        WindowEvent::ThemeChanged(theme) => apply_background(window, *theme == Theme::Dark),
        _ => {}
    }
}

pub fn snapshot_geometry(window: &WebviewWindow, scope: &Workspace) -> Option<Value> {
    let mut geometry =
        current_geometry(window).or_else(|| scope.normal_geometry.lock().unwrap().clone())?;
    geometry["maximized"] = json!(window.is_maximized().unwrap_or(false));
    Some(geometry)
}

pub async fn wait_for_kernel(kernel: Arc<crate::Sidecar>) {
    let _ = tauri::async_runtime::spawn_blocking(move || kernel.shutdown()).await;
}

fn apply_background(window: &WebviewWindow, dark: bool) {
    let color = if dark {
        tauri::webview::Color(17, 19, 23, 255)
    } else {
        tauri::webview::Color(244, 244, 245, 255)
    };
    let _ = window.set_background_color(Some(color));
}

fn language(value: &Value) -> Value {
    let preference = value.as_str().unwrap_or("system");
    let resolved = match preference {
        "en" => "en",
        "zh" => "zh",
        _ => native::system_language(),
    };
    json!({"preference":preference,"resolved":resolved})
}

pub fn open_account(operation: &str, reply: &mut Value) {
    let result = &reply["result"];
    let path = if operation.ends_with(".start") {
        "/api/reeflat/browser"
    } else {
        "/api/reeflat/portal"
    };
    let uri = result["uri"]
        .as_str()
        .and_then(|uri| tauri::Url::parse(uri).ok());
    if result["state"] != "client-required"
        || !uri.as_ref().is_some_and(|uri| {
            uri.scheme() == "https"
                && uri.host_str() == Some("reeflat.glaube-ty.top")
                && uri.port().is_none()
                && uri.username().is_empty()
                && uri.password().is_none()
                && uri.fragment().is_none()
                && uri.path() == path
        })
    {
        *reply = rejected("forbidden");
    } else if native::open_shell(None, uri.unwrap().as_str()) {
        reply["result"] = if operation.ends_with(".start") {
            json!({"state":"requested","code":result["code"],"expiresAt":result["expiresAt"]})
        } else {
            json!({"state":"requested"})
        };
    } else {
        *reply = rejected("capability_unavailable");
    }
}

pub async fn dispatch(
    host: Arc<Host>,
    scope: Arc<Workspace>,
    window: WebviewWindow,
    action: &str,
    input: Value,
) -> Value {
    match action {
        "language.read" | "language.write" => {
            let mut reply = if action.ends_with("read") {
                host.index
                    .invoke("platform.application.language.read", json!({}))
                    .await
            } else {
                host.index
                    .invoke(
                        "platform.application.language.configure",
                        json!({"language":input["preference"]}),
                    )
                    .await
            };
            if reply["ok"] == true {
                reply["result"] = language(&reply["result"]);
                if action.ends_with("write") {
                    host.publish("language", reply["result"].clone());
                    if window.app_handle().tray_by_id("spaces").is_some() {
                        let language = reply["result"]["resolved"]
                            .as_str()
                            .unwrap_or_else(|| native::system_language());
                        let _ = tray::prepare(window.app_handle(), language);
                    }
                }
            }
            reply
        }
        "appearance.read" => {
            host.index
                .invoke("platform.application.appearance-mode.read", json!({}))
                .await
        }
        "appearance.write" => {
            let reply = host
                .index
                .invoke("platform.application.appearance-mode.configure", input)
                .await;
            if reply["ok"] == true {
                let mode = reply["result"].as_str().unwrap_or("system");
                for view in window.app_handle().webview_windows().into_values() {
                    let _ = view.set_theme(theme(mode));
                    apply_background(
                        &view,
                        mode == "dark" || mode == "system" && native::system_dark(),
                    );
                }
                host.publish("appearance", reply["result"].clone());
            }
            reply
        }
        "network.proxy.read" => {
            host.index
                .invoke("platform.application.network-proxy.read", json!({}))
                .await
        }
        "network.proxy.write" => {
            host.index
                .invoke(
                    "platform.application.network-proxy.configure",
                    json!({"mode":input["mode"]}),
                )
                .await
        }
        "application.diagnostics" => accepted(
            json!({"version":window.app_handle().package_info().version.to_string(),
            "tauri":tauri::VERSION,"webview2":tauri::webview_version().unwrap_or_default(),"system":native::system_version(),
            "network":host.updates.diagnostic(),
            "edition":if crate::app_id()==crate::DEV_APP_ID {"development"} else if native::installed() {"installed"} else {"portable"}}),
        ),
        "update.reportBoot" => host.updates.report_boot(&host, &scope).await,
        "update.check" | "update.download" | "update.install" | "update.open" | "update.auto"
        | "update.snapshot" | "update.configure" | "update.logs" | "update.cancel" => {
            crate::updates::dispatch(&host, &window, action, &input).await
        }
        "application.open-product-link" => {
            crate::updates::open_product_link(&window, input["target"].as_str().unwrap_or_default())
        }
        "application.open-logs" => {
            let logs = host.installation.profile.join("logs");
            if std::fs::create_dir_all(&logs).is_ok()
                && checked_directory(&logs)
                    .as_ref()
                    .is_ok_and(|path| path == &logs)
                && native::open_shell(
                    window.hwnd().ok().map(|handle| handle.0 as isize),
                    &logs.to_string_lossy(),
                )
            {
                accepted(Value::Null)
            } else {
                rejected("capability_unavailable")
            }
        }
        "window.state" => accepted(state(&window)),
        "window.settings" => {
            host.index
                .invoke("platform.application.window.read", json!({}))
                .await
        }
        "window.configure" => {
            host.index
                .invoke("platform.application.window.configure", input)
                .await
        }
        "window.zoom" => {
            host.index
                .invoke("platform.application.ui-zoom.read", json!({}))
                .await
        }
        "window.configure-zoom" => {
            let reply = host
                .index
                .invoke("platform.application.ui-zoom.configure", input)
                .await;
            if let Some(zoom) = reply["result"]["value"].as_f64() {
                for view in window.app_handle().webview_windows().into_values() {
                    let _ = view.set_zoom(zoom / 100.0);
                }
                host.publish("window.zoom", reply["result"].clone());
            }
            reply
        }
        "window.login" => native::login(None),
        "window.configure-login" => match input["enabled"].as_bool() {
            Some(enabled) => native::login(Some(enabled)),
            None => rejected("invalid_argument"),
        },
        "window.drag" => {
            if window.start_dragging().is_ok() {
                accepted(Value::Null)
            } else {
                rejected("capability_unavailable")
            }
        }
        "window.action" => {
            let result = match input["action"].as_str() {
                Some("minimize") if scope.root.as_os_str().is_empty() => window.minimize(),
                Some("minimize") => {
                    let preferences = host
                        .index
                        .invoke("platform.application.window.read", json!({}))
                        .await;
                    if preferences["result"]["minimizeToTray"] == true {
                        let preference = host
                            .index
                            .invoke("platform.application.language.read", json!({}))
                            .await;
                        let language = preference["result"]
                            .as_str()
                            .filter(|lang| matches!(*lang, "zh" | "en"))
                            .unwrap_or_else(|| native::system_language());
                        if tray::prepare(window.app_handle(), language).is_ok() {
                            tray::depart(
                                window.app_handle(),
                                scope.clone(),
                                tray::Destination::Tray,
                            );
                            Ok(())
                        } else {
                            window.minimize()
                        }
                    } else {
                        window.minimize()
                    }
                }
                Some("toggle-maximize") => window.is_maximized().and_then(|maximized| {
                    if maximized {
                        window.unmaximize()
                    } else {
                        window.maximize()
                    }
                }),
                Some("close") => window.close(),
                _ => return rejected("invalid_argument"),
            };
            if result.is_ok() {
                accepted(Value::Null)
            } else {
                rejected("capability_unavailable")
            }
        }
        "lifecycle.ready" => {
            if window.is_visible().ok() == Some(false) {
                let _ = window.show();
                let _ = window.set_focus();
                tray::trace(&host.installation, "workbench.visible", None);
            }
            accepted(Value::Null)
        }
        "lifecycle.interactive" => {
            tray::interactive(&host, &scope);
            accepted(Value::Null)
        }
        "lifecycle.closed" => tray::finish(&host, &scope, &window, &input).await,
        "dialogs.confirm" => {
            let (Some(id), Some(confirmed)) = (input["id"].as_str(), input["confirmed"].as_bool())
            else {
                return rejected("invalid_argument");
            };
            let mut confirmations = scope.confirmations.lock().unwrap();
            let Some((_, waiter)) = confirmations.remove(id) else {
                return rejected("forbidden");
            };
            scope.emit(
                "dialogs.confirmations",
                json!(confirmations
                    .values()
                    .map(|(prompt, _)| prompt)
                    .collect::<Vec<_>>()),
            );
            let _ = waiter.send(confirmed);
            accepted(Value::Null)
        }
        "notifications.policy" => {
            host.index
                .invoke("platform.application.notifications.read", json!({}))
                .await
        }
        "notifications.configure" => {
            let reply = host
                .index
                .invoke("platform.application.notifications.configure", input)
                .await;
            if reply["ok"] == true {
                let next = &reply["result"];
                if next["enabled"] == true {
                    let app = window.app_handle().clone();
                    let notifications = host.clone();
                    let dispatcher = app.clone();
                    let _ = dispatcher.run_on_main_thread(move || {
                        native::prepare_notifications(&app, &notifications);
                    });
                }
                let mut policy = host.policy.lock().unwrap();
                if next["version"].as_u64() > policy["version"].as_u64() {
                    *policy = next.clone();
                    for (label, view) in host.windows.lock().unwrap().iter() {
                        view.kernel
                            .control(&json!({"format":1,"notificationPolicy":next}));
                        native::retire_notifications(label);
                        view.emit("notifications.policy", next.clone());
                    }
                }
            }
            reply
        }
        "notifications.result" => native::notification_result(&scope, &input),
        "notifications.view" => native::view_notice(&scope, input).await,
        "file.grant" => native::grant(&host, &scope, &window, &input).await,
        "clipboard.text" => match input["text"]
            .as_str()
            .filter(|text| text.len() <= 1024 * 1024 && !text.contains('\0'))
        {
            Some(text) => native::clipboard(&window, text),
            None => rejected("invalid_argument"),
        },
        "clipboard.local-token" => {
            let reply = scope
                .kernel
                .invoke("platform.local-api.read", json!({}))
                .await;
            match reply["result"]["token"]
                .as_str()
                .filter(|token| !token.is_empty())
            {
                Some(token) => native::clipboard(&window, token),
                None => rejected("forbidden"),
            }
        }
        "api.state" | "api.configure" => {
            local_api(window.app_handle(), &scope, action, input).await
        }
        "api.docs" => {
            let origin = scope.api.lock().await.origin().to_owned();
            if origin.is_empty() {
                return rejected("api_unavailable");
            }
            let language = host
                .index
                .invoke("platform.application.language.read", json!({}))
                .await;
            let language = language["result"]
                .as_str()
                .filter(|lang| matches!(*lang, "zh" | "en"))
                .unwrap_or_else(|| native::system_language());
            let url = format!("{origin}/api/docs/?lang={language}");
            if native::open_shell(window.hwnd().ok().map(|hwnd| hwnd.0 as isize), &url) {
                accepted(Value::Null)
            } else {
                rejected("capability_unavailable")
            }
        }
        "spaces.state" => spaces_state(&host, &scope).await,
        "spaces.action" => spaces_action(host, scope, window, input).await,
        _ => rejected("invalid_argument"),
    }
}

pub async fn local_api(app: &AppHandle, scope: &Workspace, action: &str, input: Value) -> Value {
    let mut service = scope.api.lock().await;
    let mut reply = scope
        .kernel
        .invoke("platform.local-api.read", json!({}))
        .await;
    if reply["ok"] != true {
        return reply;
    }
    if action == "api.configure" {
        let Some(changes) = input.as_object().filter(|changes| !changes.is_empty()) else {
            return rejected("invalid_argument");
        };
        if !changes.iter().all(|(key, value)| match key.as_str() {
            "port" => value.as_u64().is_some_and(|port| port <= 65535),
            "enabled" | "remoteEnabled" | "rotate" => value.is_boolean(),
            _ => false,
        }) {
            return rejected("invalid_argument");
        }
        let current = &reply["result"];
        reply=scope.kernel.invoke("platform.local-api.configure",json!({
            "state":current["state"],"enabled":changes.get("enabled").unwrap_or(&current["enabled"]),
            "remoteEnabled":changes.get("remoteEnabled").unwrap_or(&current["remoteEnabled"]),
            "port":changes.get("port").unwrap_or(&current["port"]),"rotate":input["rotate"]==true
        })).await;
    }
    if reply["ok"] == true {
        return service
            .reconcile(app, &scope.kernel, &reply["result"])
            .await;
    }
    reply
}

async fn spaces_state(host: &Host, scope: &Workspace) -> Value {
    let description = async {
        if scope.root.as_os_str().is_empty() {
            Value::Null
        } else {
            scope
                .kernel
                .invoke("platform.storage.describe", json!({}))
                .await
        }
    };
    let (description, locations) = tokio::join!(
        description,
        host.index.invoke("platform.data-spaces.list", json!({})),
    );
    if locations["ok"] != true {
        return rejected("index_unavailable");
    }
    let mut items = locations["result"].as_array().cloned().unwrap_or_default();
    let windows = host.windows.lock().unwrap();
    for item in &mut items {
        if let Some(path) = item["path"].as_str() {
            let name = json!(Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path));
            let running = windows.values().any(|scope| {
                scope.kernel.workspace_error().is_none()
                    && scope
                        .root
                        .as_os_str()
                        .eq_ignore_ascii_case(Path::new(path).as_os_str())
            });
            item["name"] = name;
            item["running"] = json!(running);
        }
    }
    let current = description["result"]["spaceId"].as_str().map(|space| {
        json!({"path":scope.root,"name":scope.root.file_name().and_then(|name|name.to_str()),"spaceId":space})
    });
    let error = scope
        .startup_error
        .or_else(|| scope.kernel.workspace_error())
        .or_else(|| {
            (!scope.root.as_os_str().is_empty() && current.is_none())
                .then_some("workspace_unavailable")
        });
    accepted(json!({"current":current,"items":items,"error":error}))
}

pub fn workspace_error(error: &dyn std::error::Error) -> &'static str {
    match error.to_string().as_str() {
        "protected_path" => "protected_path",
        "unsafe_path" => "unsafe_path",
        _ => "workspace_unavailable",
    }
}

async fn confirm_directory(host: &Host, scope: &Workspace, path: &Path, restore: bool) -> bool {
    let preference = host
        .index
        .invoke("platform.application.language.read", json!({}))
        .await;
    let zh = language(&preference["result"])["resolved"] == "zh";
    let (title, message, confirm) = match (zh, restore) {
        (true, true) => ("恢复空间清单？", "已核对四库和设备身份。将备份四库，再恢复原清单。", "备份并恢复"),
        (false, true) => ("Restore workspace manifest?", "The four databases and device identity match. Back up the databases and restore the original manifest.", "Back up and restore"),
        (true, false) => ("在此创建数据空间？", "将保留原文件。新建 reeflat.json、database、files、plugins、themes 和 .kernel.lock。", "创建并打开"),
        (false, false) => ("Create a workspace here?", "Existing files will stay in place. Reeflat will add reeflat.json, database, files, plugins, themes and .kernel.lock.", "Create and open"),
    };
    native::confirm(
        scope,
        json!({
            "title":title,
            "message":format!("{message}\n{}", path.display()),
            "confirmLabel":confirm,
            "cancelLabel":if zh{"取消"}else{"Cancel"}
        }),
    )
    .await
}

async fn spaces_action(
    host: Arc<Host>,
    scope: Arc<Workspace>,
    window: WebviewWindow,
    input: Value,
) -> Value {
    let create = match input["action"].as_str() {
        Some("open" | "manage") => false,
        Some("create") => true,
        Some("reveal") if !scope.root.as_os_str().is_empty() => {
            return if native::open_shell(
                window.hwnd().ok().map(|handle| handle.0 as isize),
                &scope.root.to_string_lossy(),
            ) {
                accepted(Value::Null)
            } else {
                rejected("capability_unavailable")
            };
        }
        Some("forget") => {
            let result = host
                .index
                .invoke(
                    "platform.data-spaces.forget",
                    json!({"path":input["value"]}),
                )
                .await;
            return if result["ok"] == true {
                host.publish("spaces", Value::Null);
                spaces_state(&host, &scope).await
            } else {
                result
            };
        }
        _ => return rejected("invalid_argument"),
    };
    if create && !input["value"].is_null() {
        return rejected("invalid_argument");
    }
    let path = match input["value"].as_str() {
        Some(path) => path.to_owned(),
        None if input["value"].is_null() => {
            let selected =
                native::choose(&host, &window, "native.resources.choose", "Reeflat").await;
            if selected["ok"] != true {
                return selected;
            }
            let Some(path) = selected["result"].as_str() else {
                return accepted(json!({"cancelled":true}));
            };
            path.to_owned()
        }
        None => return rejected("invalid_argument"),
    };
    let Ok(path) = checked_directory(Path::new(&path)) else {
        return rejected("forbidden");
    };
    let app = window.app_handle().clone();
    let selected = input["value"].is_null();
    match host.needs_window(&app, &path) {
        Ok(true) => (),
        Ok(false) => return accepted(json!({"focused":true})),
        Err(error) => return rejected(workspace_error(error.as_ref())),
    }
    let Ok(kernel) = host.workspace_kernel(&path, selected).await else {
        return rejected("workspace_unavailable");
    };
    let mut description = kernel.invoke("platform.storage.describe", json!({})).await;
    if selected && description["code"] == "directory_confirmation_required" {
        let restore = match description["reason"].as_str() {
            Some("restore_manifest") => true,
            Some("initialize") => false,
            _ => return rejected("workspace_unavailable"),
        };
        if !confirm_directory(&host, &scope, &path, restore).await {
            return accepted(json!({"cancelled":true}));
        }
        if !checked_directory(&path).is_ok_and(|canonical| canonical == path) {
            return rejected("unsafe_path");
        }
        let reply = kernel
            .invoke(
                "platform.storage.confirm",
                json!({"ticket":description["ticket"]}),
            )
            .await;
        if reply["ok"] != true {
            return rejected("workspace_changed");
        }
        description = kernel.invoke("platform.storage.describe", json!({})).await;
    }
    if !description["result"]["spaceId"].is_string() {
        return rejected(kernel.workspace_error().unwrap_or("workspace_unavailable"));
    }
    let startup = Startup::read(&host.index).await;
    let (sender, receiver) = oneshot::channel();
    if app
        .clone()
        .run_on_main_thread(move || {
            let result = host.open(&app, path, Some(kernel), &startup);
            let _ = sender.send(match result {
                Ok(true) => accepted(json!({"opened":true})),
                Ok(false) => accepted(json!({"focused":true})),
                Err(error) => rejected(workspace_error(error.as_ref())),
            });
        })
        .is_err()
    {
        return rejected("capability_unavailable");
    }
    receiver.await.unwrap_or_else(|_| rejected("unknown"))
}
