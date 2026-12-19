use crate::{accepted, native, rejected, supervisor::report, tray, Host, Workspace};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewWindow};

static AUTOMATIC: AtomicBool = AtomicBool::new(false);
static SILENT: AtomicBool = AtomicBool::new(false);

pub fn monitor(app: &AppHandle, host: &Arc<Host>) {
    if std::env::args_os().any(|argument| argument == "--silent") {
        SILENT.store(
            tray::prepare(app, native::system_language()).is_ok(),
            Ordering::Release,
        );
    }
    let commands = app.clone();
    let owner = host.clone();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(packet) = line.strip_prefix("boot ") {
                let Ok(input) = serde_json::from_str::<Value>(packet) else {
                    continue;
                };
                let app = commands.clone();
                let host = owner.clone();
                let spaces: Vec<_> = owner.windows.lock().unwrap().values().cloned().collect();
                tauri::async_runtime::spawn(async move {
                    for scope in spaces {
                        if scope.open.load(Ordering::Acquire)
                            && !scope.ready.load(Ordering::Acquire)
                        {
                            let current =
                                scope.kernel.invoke("platform.safety.read", json!({})).await;
                            if current["result"]["spaceContext"] == input["spaceContext"] {
                                let choose = input["action"] == "choose";
                                let reply =
                                    scope.kernel.invoke("platform.safety.startup", input).await;
                                if choose && reply["result"]["stage"] == "choosing" {
                                    request(app, host, "choose");
                                }
                                break;
                            }
                        }
                    }
                });
                continue;
            }
            let action = match line.as_str() {
                "safe" => "safe",
                "restart" => "restart",
                "close" => "close",
                _ => continue,
            };
            request(commands.clone(), owner.clone(), action);
        }
    });
    let dispatcher = app.clone();
    let owner = Arc::downgrade(host);
    tauri::async_runtime::spawn(async move {
        let outstanding = Arc::new(AtomicBool::new(false));
        while let Some(host) = owner.upgrade() {
            if host.quitting.load(Ordering::Acquire) {
                break;
            }
            if !outstanding.swap(true, Ordering::AcqRel) {
                let pending = outstanding.clone();
                if dispatcher
                    .run_on_main_thread(move || {
                        report("pulse");
                        pending.store(false, Ordering::Release);
                    })
                    .is_err()
                {
                    break;
                }
            }
            if !host.updates.draining() {
                let spaces: Vec<_> = host.windows.lock().unwrap().values().cloned().collect();
                if host.index.exited()
                    || spaces.iter().any(|scope| {
                        scope.open.load(Ordering::Acquire)
                            && scope.kernel.exited()
                            && scope.kernel.workspace_error().is_none()
                    })
                {
                    report("failed");
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

pub fn reveal(host: &Host, window: &WebviewWindow) {
    if !SILENT.swap(false, Ordering::AcqRel) && window.is_visible().ok() == Some(false) {
        if window.show().is_err() {
            report("failed");
            return;
        }
        let _ = window.set_focus();
        tray::trace(&host.installation, "workbench.visible", None);
    }
    report("ready");
}

pub fn observe(scope: Arc<Workspace>) {
    if !crate::supervisor::guarded() {
        return;
    }
    let kernel = scope.kernel.clone();
    tauri::async_runtime::spawn(async move {
        while scope.open.load(Ordering::Acquire) && !scope.ready.load(Ordering::Acquire) {
            let snapshot = kernel.invoke("platform.safety.read", json!({})).await;
            if kernel.workspace_error().is_some() {
                break;
            }
            let state = &snapshot["result"];
            let space = &state["spaceContext"];
            match state["stage"].as_str() {
                Some("kernel" | "extensions" | "builtins") => {
                    report(state["stage"].as_str().unwrap())
                }
                Some(
                    "probe" | "sync" | "verify" | "publish" | "draining" | "resuming"
                    | "syncFailed" | "joinFailed",
                ) => {
                    let progress = json!({
                        "instance":state["instance"],"spaceContext":space,"attempt":state["attempt"],
                        "stage":state["stage"],"slow":state["slow"],"actions":state["actions"],
                        "receivedBytes":state["receivedBytes"],"appliedRecords":state["appliedRecords"]
                    });
                    report(&format!("boot {progress}"));
                }
                Some("choosing") => break,
                Some("ready") => {
                    report("appearance");
                    break;
                }
                _ => {
                    report("failed");
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}

pub async fn event(
    host: &Arc<Host>,
    scope: &Arc<Workspace>,
    window: &WebviewWindow,
    input: &Value,
) -> Value {
    let action = input["action"].as_str().unwrap_or_default();
    if host.updates.draining() {
        return rejected("busy");
    }
    if action == "failed" {
        report("failed");
        return accepted(Value::Null);
    }
    let status = scope.kernel.invoke("platform.safety.read", json!({})).await;
    let state = &status["result"];
    if status["ok"] != true
        || !state["instance"].is_string()
        || state["instance"] != input["instance"]
        || state["attempt"] != input["attempt"]
        || !scope.open.load(Ordering::Acquire)
    {
        return rejected("conflict");
    }
    match action {
        "stage" => {
            if state["safeMode"] == true
                && !host.installation.safe_mode
                && !AUTOMATIC.swap(true, Ordering::AcqRel)
            {
                report("automatic");
                if host
                    .windows
                    .lock()
                    .unwrap()
                    .values()
                    .any(|other| !other.root.as_os_str().is_empty() && !Arc::ptr_eq(other, scope))
                {
                    request(window.app_handle().clone(), host.clone(), "safe");
                    return rejected("restart_required");
                }
            }
            if state["safeMode"] != true
                && (host.installation.safe_mode || AUTOMATIC.load(Ordering::Acquire))
            {
                report("failed");
                return rejected("restart_required");
            }
        }
        "ready" if state["stage"] == "ready" => {
            if scope.ready.load(Ordering::Acquire) {
                return accepted(Value::Null);
            }
            tray::interactive(host, scope);
            reveal(host, window);
        }
        "safe" | "restart" if state["stage"] == "ready" => {
            let target = if action == "safe" { "safe" } else { "restart" };
            if !retire(window.app_handle(), host, target, false).await {
                return rejected("busy");
            }
        }
        _ => return rejected("invalid_argument"),
    }
    accepted(Value::Null)
}

pub fn request(app: AppHandle, host: Arc<Host>, target: &'static str) {
    tauri::async_runtime::spawn(async move {
        if !retire(&app, &host, target, true).await {
            report("denied");
        }
    });
}

async fn retire(app: &AppHandle, host: &Arc<Host>, target: &str, recovery: bool) -> bool {
    if host.quitting.load(Ordering::Acquire) || host.updates.draining.swap(true, Ordering::AcqRel) {
        return false;
    }
    let mut windows = match tray::UpdateWindows::confirm(app, host, recovery).await {
        Ok(windows) => windows,
        Err(_) => {
            host.updates.draining.store(false, Ordering::Release);
            return false;
        }
    };
    report("saving");
    if windows.shutdown(host).await.is_err() {
        host.updates.draining.store(false, Ordering::Release);
        report("failed");
        return false;
    }
    host.quitting.store(true, Ordering::Release);
    report(target);
    if recovery {
        std::process::exit(0);
    }
    app.exit(0);
    true
}
