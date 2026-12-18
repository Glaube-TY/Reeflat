use crate::{accepted, desktop, native, rejected, Host, Installation, Launch, Workspace};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::Write,
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WebviewWindow,
};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Tray,
    Close,
    Update,
}

pub struct Departure {
    id: String,
    destination: Destination,
    prepared: Option<oneshot::Sender<()>>,
}

pub fn trace(installation: &Installation, event: &str, elapsed: Option<Duration>) {
    if !installation.trace {
        return;
    }
    let logs = installation.profile.join("logs");
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    let path = logs.join("lifecycle.jsonl");
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    if file.metadata().is_ok_and(|entry| entry.len() < 1024 * 1024) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let line = json!({"event": event, "pid": std::process::id(), "unixMs": now as u64, "elapsedMs": elapsed.map(|span| span.as_secs_f64() * 1000.0)});
        let _ = writeln!(file, "{line}");
    }
}

pub fn prepare(app: &AppHandle, language: &str) -> tauri::Result<()> {
    let resource = if language == "zh" {
        include_str!("../../../../packages/i18n/zh.json")
    } else {
        include_str!("../../../../packages/i18n/en.json")
    };
    let messages: Value = serde_json::from_str(resource).expect("application translations");
    let item = |id, key| {
        MenuItem::with_id(
            app,
            id,
            messages[key].as_str().unwrap_or("Reeflat"),
            true,
            None::<&str>,
        )
    };
    let restore = item("restore", "desktop.restoreApplication")?;
    let edit = item("edit", "workbench.editWorkbench")?;
    let settings = item("settings", "workbench.workbenchSettings")?;
    let quit = item("quit", "desktop.quitApplication")?;
    let menu = Menu::with_items(app, &[&restore, &edit, &settings, &quit])?;
    if let Some(tray) = app.tray_by_id("spaces") {
        return tray.set_menu(Some(menu));
    }
    let tooltip = if app.state::<Arc<Host>>().installation.trace {
        format!("{} {}", crate::application_name(), std::process::id())
    } else {
        crate::application_name().to_owned()
    };
    let mut tray = TrayIconBuilder::with_id("spaces")
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                wake_focused(tray.app_handle(), None);
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "restore" => wake_focused(app, None),
            "edit" => wake_focused(app, Some("edit")),
            "settings" => wake_focused(app, Some("settings")),
            "quit" => close_all(app),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app).map(|_| ())
}

pub fn open_instance(app: &AppHandle, arguments: &[String]) {
    let Some(host) = app.try_state::<Arc<Host>>() else {
        return;
    };
    let Ok(launch) = Launch::read(arguments.iter().skip(1).map(std::ffi::OsString::from)) else {
        return;
    };
    if launch.safe_mode && !host.installation.safe_mode {
        crate::startup::request(app.clone(), host.inner().clone(), "safe");
        return;
    }
    if launch.silent {
        return;
    }
    if !launch.choose && launch.workspace.is_none() {
        wake_focused(app, None);
        return;
    }
    let host = host.inner().clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let startup = desktop::Startup::read(&host.index).await;
        let dispatcher = app.clone();
        let _ = dispatcher.run_on_main_thread(move || {
            let error = if !launch.choose {
                if let Some(root) = launch.workspace {
                    match host.open(&app, root, None, &startup) {
                        Ok(_) => return,
                        Err(error) => Some(desktop::workspace_error(error.as_ref())),
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let _ = host.picker(&app, &startup, error);
        });
    });
}

pub fn wake_focused(app: &AppHandle, action: Option<&str>) {
    let host = app.state::<Arc<Host>>();
    let focused = host.focused.lock().unwrap().clone();
    let scope = focused
        .as_deref()
        .and_then(|label| host.scope(label))
        .or_else(|| {
            host.windows
                .lock()
                .unwrap()
                .values()
                .find(|scope| scope.open.load(Ordering::Acquire))
                .cloned()
        });
    if let Some(scope) = scope {
        if let Some(action) = action {
            scope.workbench_action(action);
        }
        resume(app, &scope.label);
    }
}

pub fn resume(app: &AppHandle, label: &str) {
    let host = app.state::<Arc<Host>>();
    if host.updates.draining() {
        return;
    }
    let Some(scope) = host
        .scope(label)
        .filter(|scope| scope.open.load(Ordering::Acquire))
    else {
        return;
    };
    {
        let mut detach = scope.detaching.lock().unwrap();
        if let Some(wake) = detach.as_mut() {
            *wake = true;
            return;
        }
    }
    if let Some(window) = app
        .get_webview_window(label)
        .filter(|_| scope.key.lock().unwrap().is_some())
    {
        if !scope.ready.load(Ordering::Acquire)
            && !scope.root.as_os_str().is_empty()
            && scope.kernel.workspace_error().is_none()
        {
            return;
        }
        if let Some(departure) = scope.close_check.lock().unwrap().take() {
            scope.emit("lifecycle.resume", json!(departure.id));
        }
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    {
        let mut wake = scope.wake_time.lock().unwrap();
        if wake.is_some() {
            return;
        }
        *wake = Some(Instant::now());
    }
    trace(&host.installation, "tray.restore", None);
    let host = host.inner().clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let startup = desktop::Startup::read(&host.index).await;
        let dispatcher = app.clone();
        let waking = scope.clone();
        let sent = dispatcher.run_on_main_thread(move || {
            if !scope.open.load(Ordering::Acquire) || scope.wake_time.lock().unwrap().is_none() {
                return;
            }
            if let Err(error) = host.mount(&app, &scope, &startup, 0) {
                scope.wake_time.lock().unwrap().take();
                trace(&host.installation, "tray.restore_failed", None);
                eprintln!("Reeflat Tauri restore: {error}");
            } else {
                *host.focused.lock().unwrap() = Some(scope.label.clone());
            }
        });
        if sent.is_err() {
            waking.wake_time.lock().unwrap().take();
        }
    });
}

pub fn close_all(app: &AppHandle) {
    let host = app.state::<Arc<Host>>();
    let scopes: Vec<_> = host.windows.lock().unwrap().values().cloned().collect();
    for scope in scopes {
        depart(app, scope, Destination::Close);
    }
}

pub fn depart(app: &AppHandle, scope: Arc<Workspace>, destination: Destination) {
    if destination == Destination::Close && app.state::<Arc<Host>>().updates.exit_only() {
        let window = app.get_webview_window(&scope.label);
        close_root(app, scope, window);
        return;
    }
    if app.state::<Arc<Host>>().updates.draining() || !scope.open.load(Ordering::Acquire) {
        return;
    }
    let window = app.get_webview_window(&scope.label);
    if scope.root.as_os_str().is_empty() || window.is_none() || !scope.ready.load(Ordering::Acquire)
    {
        if destination == Destination::Close {
            close_root(app, scope, window);
        }
        return;
    }
    let mut current = scope.close_check.lock().unwrap();
    if current.is_none() {
        let id = Uuid::new_v4().to_string();
        *current = Some(Departure {
            id: id.clone(),
            destination,
            prepared: None,
        });
        scope.emit(
            "lifecycle.close",
            json!({"id":id,"tray":destination==Destination::Tray}),
        );
        drop(current);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut pending = scope.close_check.lock().unwrap();
            if pending.as_ref().is_some_and(|request| request.id == id) {
                pending.take();
                scope.emit("lifecycle.resume", json!(id));
            }
        });
    }
}

pub async fn finish(
    host: &Host,
    scope: &Arc<Workspace>,
    window: &WebviewWindow,
    reply: &Value,
) -> Value {
    let Some(id) = reply["id"].as_str() else {
        return rejected("invalid_argument");
    };
    let destination = {
        let mut pending = scope.close_check.lock().unwrap();
        let Some(request) = pending.as_ref().filter(|request| request.id == id) else {
            return rejected("forbidden");
        };
        if reply["allowed"] != true {
            pending.take();
            return accepted(Value::Null);
        }
        request.destination
    };
    let write = tokio::time::timeout(Duration::from_secs(8), scope.ui_calls.write()).await;
    let request = {
        let mut pending = scope.close_check.lock().unwrap();
        if !pending.as_ref().is_some_and(|request| request.id == id) {
            return rejected("busy");
        }
        pending.take().unwrap()
    };
    let Ok(_admission) = write else {
        return rejected("busy");
    };
    if scope.native_busy.load(Ordering::Acquire) || !scope.confirmations.lock().unwrap().is_empty()
    {
        return rejected("busy");
    }
    if destination == Destination::Update {
        scope.update_frozen.store(true, Ordering::Release);
        return if request
            .prepared
            .is_some_and(|prepared| prepared.send(()).is_ok())
        {
            accepted(Value::Null)
        } else {
            scope.update_frozen.store(false, Ordering::Release);
            rejected("busy")
        };
    }
    if destination == Destination::Close {
        close_root(window.app_handle(), scope.clone(), Some(window.clone()));
        return accepted(Value::Null);
    }
    *scope.detaching.lock().unwrap() = Some(false);
    {
        let _queue = scope.pending_events.lock().unwrap();
        scope.ready.store(false, Ordering::Release);
    }
    let presentation = &reply["presentation"];
    *scope.presentation.lock().unwrap() = json!({
        "panel": presentation["panel"].as_str().filter(|panel| Uuid::parse_str(panel).is_ok()),
        "x": presentation["x"].as_u64().unwrap_or(0).min(1_000_000),
        "y": presentation["y"].as_u64().unwrap_or(0).min(1_000_000),
    });
    if let Some(geometry) = desktop::snapshot_geometry(window, scope) {
        *scope.normal_geometry.lock().unwrap() = Some(geometry);
    }
    let subscriptions: Vec<_> = scope.subscriptions.lock().unwrap().drain().collect();
    for id in subscriptions {
        let _ = scope
            .kernel
            .invoke("platform.events.close", json!({"subscriptionId":id}))
            .await;
    }
    for surface in scope.views.surfaces() {
        let _ = scope
            .kernel
            .invoke("platform.views.close", json!({"surfaceId":surface}))
            .await;
    }
    if window.destroy().is_err() {
        scope.detaching.lock().unwrap().take();
        interactive(host, scope);
        return rejected("capability_unavailable");
    }
    scope.key.lock().unwrap().take();
    scope.events.lock().unwrap().take();
    scope.views.clear();
    scope.ui_notices.lock().unwrap().clear();
    let wake = scope.detaching.lock().unwrap().take() == Some(true);
    trace(&host.installation, "tray.unloaded", None);
    if wake {
        resume(window.app_handle(), &scope.label);
    } else {
        let kernel = scope.kernel.clone();
        tauri::async_runtime::spawn(async move {
            kernel.background().await;
        });
    }
    accepted(Value::Null)
}

pub fn interactive(host: &Host, scope: &Workspace) {
    let mut queue = scope.pending_events.lock().unwrap();
    if scope.ready.swap(true, Ordering::AcqRel) {
        return;
    }
    let elapsed = scope
        .wake_time
        .lock()
        .unwrap()
        .take()
        .map(|start| start.elapsed());
    trace(&host.installation, "workbench.interactive", elapsed);
    for (kind, value) in queue.drain(..) {
        scope.emit(kind, json!(value));
    }
}

pub fn close_root(app: &AppHandle, scope: Arc<Workspace>, window: Option<WebviewWindow>) {
    let host = app.state::<Arc<Host>>();
    if host.updates.draining() && !host.updates.exit_only() {
        return;
    }
    if !scope.open.swap(false, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    let host = app.state::<Arc<Host>>().inner().clone();
    let geometry = window
        .as_ref()
        .and_then(|window| desktop::snapshot_geometry(window, &scope))
        .or_else(|| scope.normal_geometry.lock().unwrap().clone());
    scope.views.clear();
    scope.confirmations.lock().unwrap().clear();
    scope.ui_notices.lock().unwrap().clear();
    tauri::async_runtime::spawn(async move {
        scope.api.lock().await.stop();
        if !scope.root.as_os_str().is_empty() {
            scope.kernel.stop_accepting();
            if let Some(mut geometry) = geometry.filter(|_| !host.updates.exit_only()) {
                if let Some(fields) = geometry.as_object_mut() {
                    fields.remove("scale");
                }
                host.index
                    .invoke("platform.application.window-geometry.save", geometry)
                    .await;
            }
            scope.kernel.control(&json!({"format":1,"nativeExit":true}));
            desktop::wait_for_kernel(scope.kernel.clone()).await;
        }
        native::retire_notifications(&scope.label);
        let empty = {
            let mut windows = host.windows.lock().unwrap();
            windows.remove(&scope.label);
            if windows.is_empty() {
                host.quitting.store(true, Ordering::Release);
            }
            windows.is_empty()
        };
        if let Some(window) = window {
            let _ = window.destroy();
        }
        if empty {
            let dispatcher = app.clone();
            let closing = host.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || host.index.shutdown()).await;
            let _ = dispatcher.run_on_main_thread(move || {
                closing.notification_shortcut.lock().unwrap().take();
                app.exit(0);
            });
        } else {
            host.publish("spaces", Value::Null);
        }
    });
}

fn rollback_update<T>(
    windows: &[T],
    prepared: usize,
    irreversible: bool,
    release: impl Fn(&T),
    resume: impl Fn(&T),
) {
    if irreversible {
        return;
    }
    windows.iter().take(prepared).for_each(release);
    windows.iter().for_each(resume);
}

struct UpdateWindow {
    scope: Arc<Workspace>,
    departure: Option<String>,
}

#[derive(Default)]
pub struct UpdateWindows {
    windows: Vec<UpdateWindow>,
    prepared: usize,
    irreversible: bool,
    recovery: bool,
}

impl Drop for UpdateWindows {
    fn drop(&mut self) {
        rollback_update(
            &self.windows,
            self.prepared,
            self.irreversible,
            |window| {
                if !window.scope.root.as_os_str().is_empty() {
                    window.scope.kernel.release_update();
                }
            },
            |window| {
                if let Some(id) = &window.departure {
                    let mut pending = window.scope.close_check.lock().unwrap();
                    if pending.as_ref().is_some_and(|request| request.id == *id) {
                        pending.take();
                    }
                    window.scope.emit("lifecycle.resume", json!(id));
                }
                window.scope.update_frozen.store(false, Ordering::Release);
            },
        );
    }
}

impl UpdateWindows {
    pub async fn prepare(
        app: &AppHandle,
        host: &Arc<Host>,
        target: &str,
    ) -> Result<Self, &'static str> {
        let mut windows = Self::confirm(app, host, false).await?;
        for window in &windows.windows {
            windows.prepared += 1;
            if !window.scope.root.as_os_str().is_empty() {
                window.scope.kernel.prepare_update(target).await?;
            }
        }
        Ok(windows)
    }

    pub async fn confirm(
        app: &AppHandle,
        host: &Arc<Host>,
        recovery: bool,
    ) -> Result<Self, &'static str> {
        if recovery
            && host
                .windows
                .lock()
                .unwrap()
                .values()
                .all(|scope| !scope.ready.load(Ordering::Acquire))
        {
            return Self::request(None, host, true).map(|(windows, _)| windows);
        }
        let (prepared, ready) = oneshot::channel();
        let dispatcher = app.clone();
        let host = host.clone();
        app.run_on_main_thread(move || {
            let _ = prepared.send(Self::request(Some(&dispatcher), &host, recovery));
        })
        .map_err(|_| "busy")?;
        let (windows, confirms) = tokio::time::timeout(Duration::from_secs(5), ready)
            .await
            .map_err(|_| "busy")?
            .map_err(|_| "busy")??;
        wait_for_update_departures(confirms, Duration::from_secs(35)).await?;
        Ok(windows)
    }

    fn request(
        app: Option<&AppHandle>,
        host: &Host,
        recovery: bool,
    ) -> Result<(Self, Vec<oneshot::Receiver<()>>), &'static str> {
        let mut windows = Self::default();
        windows.recovery = recovery;
        let mut confirms = Vec::new();
        let scopes: Vec<_> = host.windows.lock().unwrap().values().cloned().collect();
        for scope in scopes {
            let mounted = match app {
                Some(app) => app.get_webview_window(&scope.label).is_some(),
                None if !scope.ready.load(Ordering::Acquire) => false,
                None => return Err("busy"),
            };
            if !scope.open.load(Ordering::Acquire)
                || scope.detaching.lock().unwrap().is_some()
                || scope.wake_time.lock().unwrap().is_some()
                || scope.native_busy.load(Ordering::Acquire)
                || !scope.confirmations.lock().unwrap().is_empty()
            {
                return Err("busy");
            }
            let mut pending = scope.close_check.lock().unwrap();
            if pending.is_some() {
                return Err("busy");
            }
            let departure = if !mounted
                || scope.root.as_os_str().is_empty()
                || recovery && !scope.ready.load(Ordering::Acquire)
            {
                scope.update_frozen.store(true, Ordering::Release);
                None
            } else {
                if !scope.ready.load(Ordering::Acquire) {
                    return Err("busy");
                }
                let id = Uuid::new_v4().to_string();
                let (prepared, ready) = oneshot::channel();
                *pending = Some(Departure {
                    id: id.clone(),
                    destination: Destination::Update,
                    prepared: Some(prepared),
                });
                confirms.push(ready);
                scope.emit("lifecycle.close", json!({"id":id,"tray":false}));
                Some(id)
            };
            drop(pending);
            windows.windows.push(UpdateWindow { scope, departure });
        }
        Ok((windows, confirms))
    }

    pub async fn shutdown(&mut self, host: &Host) -> Result<(), &'static str> {
        self.irreversible = true;
        host.updates.restart_required.store(true, Ordering::Release);
        for window in &self.windows {
            window.scope.api.lock().await.stop();
        }
        for window in &self.windows {
            if window.scope.root.as_os_str().is_empty()
                || self.recovery && window.scope.kernel.exited()
            {
                continue;
            }
            let kernel = window.scope.kernel.clone();
            tauri::async_runtime::spawn_blocking(move || kernel.shutdown_clean(true))
                .await
                .map_err(|_| "update_shutdown_failed")?
                .map_err(|_| "update_shutdown_failed")?;
        }
        let index = host.index.clone();
        if self.recovery && index.exited() {
            return Ok(());
        }
        tauri::async_runtime::spawn_blocking(move || index.shutdown_clean(false))
            .await
            .map_err(|_| "update_shutdown_failed")?
            .map_err(|_| "update_shutdown_failed")
    }
}

async fn wait_for_update_departures(
    confirms: Vec<oneshot::Receiver<()>>,
    deadline: Duration,
) -> Result<(), &'static str> {
    let mut pending = tokio::task::JoinSet::new();
    for confirm in confirms {
        pending.spawn(confirm);
    }
    tokio::time::timeout(deadline, async {
        while let Some(confirmed) = pending.join_next().await {
            if !matches!(confirmed, Ok(Ok(()))) {
                return Err("update_drafts_pending");
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| "update_drafts_pending")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_prepared_before_resume_only_while_reversible() {
        for irreversible in [false, true] {
            let events = std::cell::RefCell::new(Vec::new());
            rollback_update(
                &[1, 2, 3],
                2,
                irreversible,
                |n| events.borrow_mut().push(-*n),
                |n| events.borrow_mut().push(*n),
            );
            assert_eq!(
                events.into_inner(),
                if irreversible {
                    vec![]
                } else {
                    vec![-1, -2, 1, 2, 3]
                }
            );
        }
    }

    #[tokio::test]
    async fn update_requires_all_departures_and_stops_on_refusal() {
        let (first, first_reply) = oneshot::channel();
        let (second, second_reply) = oneshot::channel();
        first.send(()).unwrap();
        second.send(()).unwrap();
        assert!(wait_for_update_departures(
            vec![first_reply, second_reply],
            Duration::from_secs(1)
        )
        .await
        .is_ok());

        let (_waiting, waiting_reply) = oneshot::channel();
        let (refused, refused_reply) = oneshot::channel();
        drop(refused);
        assert_eq!(
            wait_for_update_departures(vec![waiting_reply, refused_reply], Duration::from_secs(1))
                .await,
            Err("update_drafts_pending")
        );
    }
}
