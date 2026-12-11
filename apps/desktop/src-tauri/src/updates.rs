use crate::{accepted, native, rejected, tray::UpdateWindows, Host};
use reqwest::redirect::Policy;
use semver::Version;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{Manager, Url, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::{oneshot, Mutex};

const RELEASES: &str = "https://github.com/Glaube-TY/Reeflat/releases";
const MAX_INSTALLER_BYTES: usize = 256 * 1024 * 1024;

struct Pending {
    update: Update,
    bytes: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct Updates {
    pending: Mutex<Option<Pending>>,
    draining: AtomicBool,
    restart_required: AtomicBool,
}

impl Updates {
    pub fn draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }
}

fn admit(current: &Version, version: &str, metadata: &Value, url: &Url) -> bool {
    Version::parse(version).is_ok_and(|version| {
        version > *current && version.pre.is_empty() && version.build.is_empty()
    }) && metadata["reeflat"]["schema"] == 1
        && metadata["reeflat"]["channel"] == "preview"
        && url.as_str() == format!("{RELEASES}/download/v{version}/Reeflat_{version}_x64-setup.exe")
}

pub async fn dispatch(host: &Arc<Host>, window: &WebviewWindow, action: &str) -> Value {
    let app = window.app_handle();
    let installed = native::installed();
    if action == "update.open" {
        let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
        return if native::open_shell(owner, RELEASES) {
            accepted(Value::Null)
        } else {
            rejected("capability_unavailable")
        };
    }
    let Ok(mut pending) = host.updates.pending.try_lock() else {
        return rejected("busy");
    };
    if host.updates.restart_required.load(Ordering::Acquire) {
        return rejected("update_shutdown_failed");
    }
    if action == "update.check" {
        pending.take();
        let updater = app
            .updater_builder()
            .timeout(Duration::from_secs(12))
            .configure_client(|client| {
                client.redirect(Policy::custom(|attempt| {
                    let url = attempt.url();
                    if attempt.previous().len() < 4
                        && url.scheme() == "https"
                        && url.host_str() == Some("release-assets.githubusercontent.com")
                        && url.port().is_none()
                        && url.username().is_empty()
                        && url.password().is_none()
                    {
                        attempt.follow()
                    } else {
                        attempt.error("untrusted update redirect")
                    }
                }))
            })
            .build();
        let Ok(updater) = updater else {
            return rejected("update_unavailable");
        };
        return match updater.check().await {
            Ok(Some(update))
                if admit(
                    &app.package_info().version,
                    &update.version,
                    &update.raw_json,
                    &update.download_url,
                ) =>
            {
                let version = update.version.clone();
                *pending = Some(Pending {
                    update,
                    bytes: None,
                });
                accepted(json!({"version":version,"installable":installed}))
            }
            Ok(Some(_)) => rejected("update_unavailable"),
            Ok(None) => accepted(json!({"version":null,"installable":installed})),
            Err(_) => rejected("update_unavailable"),
        };
    }
    if !installed {
        return rejected("capability_unavailable");
    }
    let Some(update) = pending.as_mut() else {
        return rejected("update_unavailable");
    };
    if action == "update.download" {
        update.update.timeout = Some(Duration::from_secs(300));
        let (limit, reached) = oneshot::channel();
        let mut limit = Some(limit);
        let mut size = 0;
        let transfer = update.update.download(
            |chunk, total| {
                size += chunk;
                if size > MAX_INSTALLER_BYTES
                    || total.is_some_and(|bytes| bytes > MAX_INSTALLER_BYTES as u64)
                {
                    if let Some(limit) = limit.take() {
                        let _ = limit.send(());
                    }
                }
            },
            || {},
        );
        let downloaded = tokio::select! {
            biased;
            _ = reached => None,
            reply = transfer => reply.ok().filter(|bytes| bytes.len() <= MAX_INSTALLER_BYTES),
        };
        return match downloaded {
            Some(bytes) => {
                update.bytes = Some(bytes);
                accepted(Value::Null)
            }
            None => rejected("update_download_failed"),
        };
    }
    let Some(bytes) = update.bytes.as_deref() else {
        return rejected("update_download_failed");
    };
    if update.update.verify(bytes).is_err() {
        return rejected("update_download_failed");
    }
    host.updates.draining.store(true, Ordering::Release);
    let outcome = async {
        let windows = UpdateWindows::prepare(app, host).await?;
        host.updates.restart_required.store(true, Ordering::Release);
        windows.shutdown(host).await?;
        let (cleaned, complete) = oneshot::channel();
        let closing = host.clone();
        app.run_on_main_thread(move || {
            closing.notification_shortcut.lock().unwrap().take();
            let _ = cleaned.send(());
        })
        .map_err(|_| "update_shutdown_failed")?;
        complete.await.map_err(|_| "update_shutdown_failed")?;
        update
            .update
            .install(bytes)
            .map_err(|_| "update_shutdown_failed")
    }
    .await;
    host.updates.draining.store(false, Ordering::Release);
    match outcome {
        Ok(()) => accepted(Value::Null),
        Err(code) => rejected(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_requires_newer_version_and_preview_asset() {
        let current = Version::new(0, 0, 1);
        let metadata = json!({"reeflat":{"schema":1,"channel":"preview"}});
        let asset = |version: &str| {
            Url::parse(&format!(
                "{RELEASES}/download/v{version}/Reeflat_{version}_x64-setup.exe"
            ))
            .unwrap()
        };
        assert!(admit(&current, "0.0.2", &metadata, &asset("0.0.2")));
        assert!(!admit(&current, "0.0.1", &metadata, &asset("0.0.1")));
        assert!(!admit(&current, "0.0.0", &metadata, &asset("0.0.0")));
        assert!(!admit(&current, "0.0.2", &metadata, &asset("0.0.1")));
        assert!(!admit(
            &current,
            "0.0.2",
            &json!({"reeflat":{"schema":1,"channel":"stable"}}),
            &asset("0.0.2")
        ));
    }
}
