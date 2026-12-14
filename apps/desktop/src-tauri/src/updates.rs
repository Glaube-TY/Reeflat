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
    channel: String,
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

fn release_channel(version: &Version) -> Option<&'static str> {
    if !version.build.is_empty()
        || [version.major, version.minor, version.patch]
            .iter()
            .any(|part| *part > 999_999_999)
    {
        return None;
    }
    if version.pre.is_empty() {
        return Some("stable");
    }
    let number = version.pre.as_str().strip_prefix("rc.")?;
    let ordinal: u32 = number.parse().ok()?;
    (ordinal > 0 && ordinal < 1_000_000_000 && ordinal.to_string() == number).then_some("preview")
}

fn admit(current: &Version, version: &str, channel: &str, metadata: &Value, url: &Url) -> bool {
    Version::parse(version)
        .is_ok_and(|version| version > *current && release_channel(&version) == Some(channel))
        && release_channel(current).is_some()
        && metadata["reeflat"]["schema"] == 2
        && metadata["reeflat"]["channel"] == channel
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

fn installer_metadata(metadata: &Value) -> Option<(usize, &str)> {
    let windows = &metadata["reeflat"]["windowsSetup"];
    let size = usize::try_from(windows["size"].as_u64()?).ok()?;
    let digest = windows["sha256"].as_str()?;
    ((1..=MAX_INSTALLER_BYTES).contains(&size)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then_some((size, digest))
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

pub async fn dispatch(
    host: &Arc<Host>,
    window: &WebviewWindow,
    action: &str,
    input: &Value,
) -> Value {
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
        let channel = match input.get("channel") {
            None => "stable",
            Some(value) => match value.as_str() {
                Some("stable") => "stable",
                Some("preview") => "preview",
                _ => return rejected("invalid_argument"),
            },
        };
        let reply = host
            .index
            .invoke(
                "platform.application.network-proxy.update",
                json!({"version":app.package_info().version.to_string(),"channel":channel}),
            )
            .await;
        let diagnostic = reply["result"]["diagnostic"].clone();
        *host.updates.diagnostic.lock().unwrap() = diagnostic.clone();
        let metadata = reply["result"]["manifest"].clone();
        if reply["ok"] != true || metadata.is_null() {
            let state = match diagnostic["stage"].as_str() {
                Some("stale") => "ahead",
                Some("empty") => "empty",
                _ => "unavailable",
            };
            return accepted(json!({"unavailable":state=="unavailable","state":state,
                "channel":channel,"installable":installed,"diagnostic":diagnostic}));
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
                    channel,
                    &update.raw_json,
                    &update.download_url,
                ) =>
            {
                let Some((size, sha256)) = installer_metadata(&update.raw_json) else {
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
                    channel: channel.into(),
                    bytes: None,
                    size,
                    sha256,
                    source: source.into(),
                    prefer_proxy: diagnostic["route"] == "proxy",
                });
                return accepted(
                    json!({"version":version,"channel":channel,"installable":installed,"diagnostic":diagnostic}),
                );
            }
            Ok(None) => {
                return accepted(
                    json!({"version":null,"channel":channel,"installable":installed,"diagnostic":diagnostic}),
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
    if input["channel"].as_str() != Some(update.channel.as_str())
        || input["version"].as_str() != Some(update.update.version.as_str())
    {
        return rejected("update_unavailable");
    }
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
    fn restore_signed_windows_release() {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.package_info_mut().version = Version::new(0, 0, 4);
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        context.config_mut().plugins = serde_json::from_value(config["plugins"].clone()).unwrap();
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let updater = app
            .updater_builder()
            .target("windows-x86_64")
            .pubkey("dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE0OUVGNDc0NkZBNkU2RDcKUldUWDVxWnZkUFNlcERHV2cyYno4bjZBclFuQk13Z1FLMWdlVm9zb3JjYkx6Y3VuRCtLSitjWWU=")
            .endpoints(vec!["https://example.invalid/latest.json".parse().unwrap()])
            .unwrap()
            .build()
            .unwrap();
        let notes = "更".repeat(5333) + "!";
        let url = asset_url("github", "2.0.0");
        let manifest = json!({
            "version":"2.0.0", "notes":notes, "pub_date":"2025-01-01T00:00:00Z",
            "platforms":{"windows-x86_64":{"url":url,"signature":"dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUWDVxWnZkUFNlcFBGMnpzanZQL0wvVFF0QkxSbldSdmFxKzRvbUsxVUV1Z3RRcC9VU3JHaUkxdjc2MnNEeTNpZDNhb3I3YlJDOUVUeWVvdDZsTUhIcldvWjVoalVNMVFjPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkxNjQ5MDUxCWZpbGU6cGF5bG9hZAl2ZXJzaW9uOjIuMC4wCkREcTJDTE9FbDVjUW1DMmVKUkhsblpQVlZpT1pzdTFDanBQS1FvZWk0QS9YQmZrRHFHTzBCK1FNcmNySGdFUTVxVjNtbmU3NXRkRldoSnBxVVhoOUFBPT0="}},
            "reeflat":{"schema":2,"channel":"stable","display":{"title":"Test"},
                "windowsSetup":{"url":url,"size":4,"sha256":installer_sha256(b"test")}}
        });
        let update = updater.restore_update(manifest.clone()).unwrap().unwrap();
        assert_eq!(update.body.as_ref(), Some(&notes));
        assert!(admit(
            &Version::new(0, 0, 4),
            &update.version,
            "stable",
            &update.raw_json,
            &update.download_url
        ));
        assert_eq!(installer_metadata(&manifest).unwrap().0, 4);
        update.verify(b"test").unwrap();
        assert!(update.verify(b"changed").is_err());
        for version in ["0.0.3", "0.0.4"] {
            let mut older = manifest.clone();
            older["version"] = json!(version);
            assert!(updater.restore_update(older).unwrap().is_none());
        }
        let mut preview = manifest.clone();
        preview["version"] = json!("2.0.0-rc.1");
        preview["reeflat"]["channel"] = json!("preview");
        preview["platforms"]["windows-x86_64"]["url"] = json!(asset_url("github", "2.0.0-rc.1"));
        let candidate = updater.restore_update(preview).unwrap().unwrap();
        assert!(admit(
            &Version::new(0, 0, 4),
            &candidate.version,
            "preview",
            &candidate.raw_json,
            &candidate.download_url
        ));
        assert!(candidate.verify(b"test").is_err());
        for field in ["signature", "url"] {
            let mut missing = manifest.clone();
            missing["platforms"]["windows-x86_64"]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(updater.restore_update(missing).is_err());
        }
        let mut invalid = manifest;
        invalid["notes"] = json!({});
        assert!(updater.restore_update(invalid.clone()).is_err());
        invalid["reeflat"]["windowsSetup"]["sha256"] = Value::Null;
        assert!(installer_metadata(&invalid).is_none());
        invalid["reeflat"]["windowsSetup"]["sha256"] = json!("A".repeat(64));
        assert!(installer_metadata(&invalid).is_none());
    }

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
    fn update_requires_newer_version_in_requested_channel() {
        let stable = json!({"reeflat":{"schema":2,"channel":"stable"}});
        let preview = json!({"reeflat":{"schema":2,"channel":"preview"}});
        let asset = |version: &str| {
            Url::parse(&format!(
                "{RELEASES}/download/v{version}/Reeflat_{version}_x64-setup.exe"
            ))
            .unwrap()
        };
        for (current, candidate, channel, expected) in [
            ("0.0.1", "0.0.2", "stable", true),
            ("0.0.2", "0.0.2", "stable", false),
            ("0.0.3-rc.2", "0.0.3", "stable", true),
            ("0.0.3-rc.2", "0.0.2", "stable", false),
            ("0.0.3-rc.2", "0.0.3-rc.10", "preview", true),
            ("0.0.3-rc.10", "0.0.3-rc.2", "preview", false),
            ("0.0.1", "0.0.3-rc.1", "stable", false),
            ("0.0.1", "0.0.3-rc.01", "preview", false),
            ("0.0.1", "0.0.3-rc.0", "preview", false),
            ("0.0.1", "0.0.3-rc.1000000000", "preview", false),
            ("0.0.1", "0.0.2+extra", "stable", false),
        ] {
            let metadata = if channel == "stable" {
                &stable
            } else {
                &preview
            };
            assert_eq!(
                admit(
                    &Version::parse(current).unwrap(),
                    candidate,
                    channel,
                    metadata,
                    &asset(candidate)
                ),
                expected,
                "{current} => {candidate} on {channel}"
            );
        }
        assert!(!admit(
            &Version::new(0, 0, 1),
            "0.0.2",
            "stable",
            &stable,
            &asset("0.0.1")
        ));
        assert!(!admit(
            &Version::new(0, 0, 1),
            "0.0.2",
            "stable",
            &json!({"reeflat":{"schema":1,"channel":"stable"}}),
            &asset("0.0.2")
        ));
    }
}
