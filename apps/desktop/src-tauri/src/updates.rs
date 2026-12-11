use crate::{accepted, native, rejected, tray::UpdateWindows, Host};
use reqwest::redirect::Policy;
use semver::Version;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{error::Error as _, fmt::Write as _};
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
const MIRROR: &str = "https://dl.reeflat.cn/releases";
const MAX_INSTALLER_BYTES: usize = 256 * 1024 * 1024;

struct Pending {
    update: Update,
    bytes: Option<Vec<u8>>,
    size: usize,
    sha256: String,
    source: String,
    prefer_proxy: bool,
}

#[derive(Default)]
pub struct Updates {
    pending: Mutex<Option<Pending>>,
    draining: AtomicBool,
    restart_required: AtomicBool,
    diagnostic: std::sync::Mutex<Value>,
}

impl Updates {
    pub fn diagnostic(&self) -> Value {
        self.diagnostic.lock().unwrap().clone()
    }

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

fn asset_url(source: &str, version: &str) -> Url {
    let origin = if source == "r2" {
        MIRROR.to_string()
    } else {
        format!("{RELEASES}/download")
    };
    Url::parse(&format!(
        "{origin}/v{version}/Reeflat_{version}_x64-setup.exe"
    ))
    .expect("fixed update source and admitted SemVer")
}

fn installer_sha256(bytes: &[u8]) -> String {
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(digest, "{byte:02x}").unwrap();
    }
    digest
}

fn download_unavailable(error: &tauri_plugin_updater::Error) -> bool {
    match error {
        tauri_plugin_updater::Error::Reqwest(error) => {
            if error.is_timeout() {
                return true;
            }
            let mut cause = error.source();
            while let Some(reason) = cause {
                if let Some(io) = reason.downcast_ref::<std::io::Error>() {
                    if matches!(
                        io.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::UnexpectedEof
                    ) {
                        return true;
                    }
                }
                cause = reason.source();
            }
            false
        }
        tauri_plugin_updater::Error::Network(message) => message
            .strip_prefix("Download request failed with status: ")
            .and_then(|status| status.split_ascii_whitespace().next())
            .and_then(|status| status.parse::<u16>().ok())
            .is_some_and(|status| status == 404 || status == 410 || (500..600).contains(&status)),
        _ => false,
    }
}

async fn download(update: &Update, size: usize) -> Result<Vec<u8>, bool> {
    let (limit, reached) = oneshot::channel();
    let mut limit = Some(limit);
    let mut received = 0;
    let transfer = update.download(
        |chunk, total| {
            received += chunk;
            if received > size || total.is_some_and(|bytes| bytes != size as u64) {
                if let Some(limit) = limit.take() {
                    let _ = limit.send(());
                }
            }
        },
        || {},
    );
    tokio::select! {
        biased;
        _ = reached => Err(false),
        result = transfer => result.map_err(|error| download_unavailable(&error)),
    }
}

fn product_link(target: &str) -> Option<&'static str> {
    match target {
        "releases" => Some(RELEASES),
        "repository" => Some("https://github.com/Glaube-TY/Reeflat"),
        "issues" => Some("https://github.com/Glaube-TY/Reeflat/issues"),
        _ => None,
    }
}

pub(crate) fn open_product_link(window: &WebviewWindow, target: &str) -> Value {
    let Some(url) = product_link(target) else {
        return rejected("invalid_argument");
    };
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    if native::open_shell(owner, url) {
        accepted(Value::Null)
    } else {
        rejected("capability_unavailable")
    }
}

pub async fn dispatch(host: &Arc<Host>, window: &WebviewWindow, action: &str) -> Value {
    let app = window.app_handle();
    let installed = native::installed();
    if action == "update.open" {
        return open_product_link(window, "releases");
    }
    let Ok(mut pending) = host.updates.pending.try_lock() else {
        return rejected("busy");
    };
    if host.updates.restart_required.load(Ordering::Acquire) {
        return rejected("update_shutdown_failed");
    }
    if action == "update.check" {
        pending.take();
        let reply = host
            .index
            .invoke(
                "platform.application.network-proxy.preview",
                json!({"version":app.package_info().version.to_string()}),
            )
            .await;
        let diagnostic = reply["result"]["diagnostic"].clone();
        *host.updates.diagnostic.lock().unwrap() = diagnostic.clone();
        let metadata = reply["result"]["manifest"].clone();
        if reply["ok"] != true || metadata.is_null() {
            return accepted(
                json!({"unavailable":true,"installable":installed,"diagnostic":diagnostic}),
            );
        }
        let updater = app
            .updater_builder()
            .no_proxy()
            .configure_client(|client| {
                client.redirect(Policy::custom(|attempt| {
                    let target = attempt.url();
                    if attempt.previous().len() < 4
                        && attempt.previous().first().and_then(Url::host_str) == Some("github.com")
                        && target.scheme() == "https"
                        && target.host_str() == Some("release-assets.githubusercontent.com")
                        && target.port().is_none()
                        && target.username().is_empty()
                        && target.password().is_none()
                        && target.fragment().is_none()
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
        match updater.restore_update(metadata) {
            Ok(Some(mut update))
                if admit(
                    &app.package_info().version,
                    &update.version,
                    &update.raw_json,
                    &update.download_url,
                ) =>
            {
                let windows = &update.raw_json["reeflat"]["windowsSetup"];
                let Some(size) = windows["size"]
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|size| *size > 0 && *size <= MAX_INSTALLER_BYTES)
                else {
                    return rejected("update_unavailable");
                };
                let Some(sha256) = windows["sha256"].as_str().filter(|value| {
                    value.len() == 64
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                }) else {
                    return rejected("update_unavailable");
                };
                let source = diagnostic["source"].as_str().unwrap_or_default();
                if source != "r2" && source != "github" {
                    return rejected("update_unavailable");
                }
                let version = update.version.clone();
                let sha256 = sha256.to_owned();
                update.download_url = asset_url(source, &version);
                *pending = Some(Pending {
                    update,
                    bytes: None,
                    size,
                    sha256,
                    source: source.into(),
                    prefer_proxy: diagnostic["route"] == "proxy",
                });
                return accepted(
                    json!({"version":version,"installable":installed,"diagnostic":diagnostic}),
                );
            }
            Ok(None) => {
                return accepted(
                    json!({"version":null,"installable":installed,"diagnostic":diagnostic}),
                )
            }
            _ => return rejected("update_unavailable"),
        }
    }
    if !installed {
        return rejected("capability_unavailable");
    }
    let Some(update) = pending.as_mut() else {
        return rejected("update_unavailable");
    };
    if action == "update.download" {
        update.bytes = None;
        let alternate = if update.source == "r2" {
            "github"
        } else {
            "r2"
        };
        for source in [update.source.as_str(), alternate] {
            let asset = asset_url(source, &update.update.version);
            let route = host.index.invoke(
                "platform.application.network-proxy.download",
                json!({"asset":asset.as_str(),"preferProxy":source == update.source && update.prefer_proxy}),
            ).await;
            if route["ok"] != true {
                if route["code"] == "unavailable" {
                    continue;
                }
                return rejected("update_download_failed");
            }
            let Some(proxy) = route["result"].as_str() else {
                return rejected("update_download_failed");
            };
            let proxy = if proxy.is_empty() {
                None
            } else {
                let Ok(proxy) = Url::parse(proxy) else {
                    return rejected("update_download_failed");
                };
                Some(proxy)
            };
            update.update.download_url = asset;
            update.update.no_proxy = proxy.is_none();
            update.update.proxy = proxy;
            update.update.timeout = Some(Duration::from_secs(300));
            match download(&update.update, update.size).await {
                Ok(bytes)
                    if bytes.len() == update.size && installer_sha256(&bytes) == update.sha256 =>
                {
                    update.bytes = Some(bytes);
                    return accepted(Value::Null);
                }
                Err(true) => continue,
                _ => break,
            }
        }
        return rejected("update_download_failed");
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
    fn product_link_only_accepts_known_targets() {
        assert_eq!(product_link("releases"), Some(RELEASES));
        assert_eq!(
            product_link("repository"),
            Some("https://github.com/Glaube-TY/Reeflat")
        );
        assert_eq!(
            product_link("issues"),
            Some("https://github.com/Glaube-TY/Reeflat/issues")
        );
        assert_eq!(product_link(RELEASES), None);
        assert_eq!(product_link(""), None);
        assert_eq!(product_link("file:///C:/"), None);
    }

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
