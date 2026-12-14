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

mod diagnostics;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn edition() -> &'static str {
    if crate::app_id() == crate::DEV_APP_ID {
        "development"
    } else if native::installed() {
        "installed"
    } else {
        "portable"
    }
}

fn due(prefs: &Value, stamp: u64, started: bool) -> bool {
    let Some(channel) = prefs["channel"].as_str() else {
        return false;
    };
    if stamp < prefs["backoffUntil"][channel].as_u64().unwrap_or(u64::MAX) {
        return false;
    }
    let days = match prefs["frequency"].as_str() {
        Some("startup") => return !started,
        Some("daily") => 1,
        Some("weekly") => 7,
        _ => return false,
    };
    let last = prefs["lastCheckedAt"][channel].as_u64().unwrap_or(u64::MAX);
    last == 0 || stamp.saturating_sub(last) >= days * 86400000
}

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
    state: std::sync::Mutex<Value>,
    logs: std::sync::Mutex<()>,
    started: AtomicBool,
    failures: std::sync::Mutex<[u8; 2]>,
}

impl Updates {
    fn snapshot(&self) -> Value {
        self.state.lock().unwrap().clone()
    }

    fn advance(&self, mut next: Value) -> Value {
        let mut state = self.state.lock().unwrap();
        next["sequence"] = json!(state["sequence"].as_u64().unwrap_or(0) + 1);
        *state = next.clone();
        next
    }

    fn publish(&self, host: &Host, next: Value) -> Value {
        let state = self.advance(next);
        host.publish("updates", state.clone());
        state
    }

    fn next_failures(&self, channel: &str, failed: bool) -> u8 {
        let mut failures = self.failures.lock().unwrap();
        let count = &mut failures[usize::from(channel == "preview")];
        *count = if failed { (*count + 1).min(4) } else { 0 };
        *count
    }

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
    if action == "update.open" {
        return open_product_link(window, "releases");
    }
    let updates = &host.updates;
    let logs = host.installation.profile.join("logs");
    if action == "update.logs" {
        let _lock = updates.logs.lock().unwrap();
        return accepted(
            json!({"text":diagnostics::journal(&logs,now(),None).unwrap_or_default()}),
        );
    }
    if action == "update.snapshot" && !updates.snapshot().is_null() {
        return accepted(updates.snapshot());
    }
    let Ok(mut pending) = updates.pending.try_lock() else {
        return rejected("busy");
    };
    if updates.snapshot().is_null() || action == "update.configure" {
        let configuring = action == "update.configure";
        let prefs = if configuring {
            host.index
                .invoke(
                    "platform.application.update-preferences.configure",
                    input.clone(),
                )
                .await
        } else {
            host.index
                .invoke("platform.application.update-preferences.read", json!({}))
                .await
        };
        if prefs["ok"] != true {
            return prefs;
        }
        let mut state = updates.snapshot();
        if state["channel"] != prefs["result"]["channel"] {
            pending.take();
            state = json!({"phase":"idle","taskId":uuid::Uuid::new_v4().to_string(),"edition":edition(),"channel":prefs["result"]["channel"]});
        }
        state["preferences"] = prefs["result"].clone();
        updates.publish(host, state);
    }
    let mut state = updates.snapshot();
    if matches!(action, "update.snapshot" | "update.configure") {
        return accepted(state);
    }
    if updates.restart_required.load(Ordering::Acquire) {
        return rejected("update_shutdown_failed");
    }
    let automatic = action == "update.auto";
    let checking = automatic || action == "update.check";
    let channel = state["channel"].as_str().unwrap().to_owned();
    if checking {
        if automatic
            && (state["phase"] == "ready"
                || !due(
                    &state["preferences"],
                    now(),
                    updates.started.load(Ordering::Acquire),
                ))
        {
            return accepted(state);
        }
        updates.started.store(true, Ordering::Release);
        state["offer"] = Value::Null;
        state["taskId"] = json!(uuid::Uuid::new_v4().to_string());
        state["phase"] = json!("checking");
    } else {
        if !native::installed() || state["edition"] != "installed" {
            return rejected("capability_unavailable");
        }
        if input["version"] != state["offer"]["version"]
            || input["channel"] != channel
            || input["taskId"] != state["taskId"]
            || state["offer"].is_null()
        {
            return rejected("update_unavailable");
        }
        state["phase"] = match action {
            "update.download" if state["phase"] == "available" || state["phase"] == "failed" => {
                json!("downloading")
            }
            "update.install" if state["phase"] == "ready" => json!("installing"),
            _ => return rejected("busy"),
        }
    }
    state["code"] = Value::Null;
    updates.publish(host, state.clone());
    let started = std::time::Instant::now();
    let reply = perform(
        host,
        window,
        if checking { "update.check" } else { action },
        input,
        &channel,
        &mut pending,
    )
    .await;
    let result = &reply["result"];
    let phase = if reply["ok"] != true {
        if updates.restart_required.load(Ordering::Acquire) {
            "restart_required"
        } else {
            "failed"
        }
    } else if checking {
        result["state"]
            .as_str()
            .unwrap_or(if result["version"].is_string() {
                "available"
            } else {
                "current"
            })
    } else if action == "update.download" {
        "ready"
    } else {
        "handoff"
    };
    state["phase"] = json!(phase);
    state["code"] = if phase == "unavailable" {
        json!("update_unavailable")
    } else {
        reply["code"].clone()
    };
    if checking {
        state["diagnostic"] = updates.diagnostic();
        if let Some(candidate) = pending.as_ref() {
            let raw = &candidate.update.raw_json;
            state["offer"] = json!({"channel":channel,"version":candidate.update.version,"source":candidate.source,"installable":edition()=="installed","size":candidate.size,"notes":raw["notes"].as_str().unwrap_or(""),"pubDate":raw["pub_date"]});
        }
        let failed = matches!(phase, "failed" | "unavailable");
        if !failed || automatic {
            let count = updates.next_failures(&channel, failed);
            let saved = host
                .index
                .invoke(
                    "platform.application.update-preferences.record",
                    json!({"channel":channel,"failures":count}),
                )
                .await;
            if saved["ok"] == true {
                state["preferences"] = saved["result"].clone()
            } else {
                state["code"] = json!("update_unavailable")
            }
        }
    }
    let route = &state["diagnostic"];
    let mut record = json!({"ts":now(),"attemptId":&uuid::Uuid::new_v4().simple().to_string()[..12],
      "platform":"windows","edition":edition(),"channel":channel,"currentVersion":window.app_handle().package_info().version.to_string(),
      "event":if checking{"check"}else if action=="update.download"{"download"}else{"install"},
      "source":route["source"].as_str().filter(|v|!v.is_empty()).unwrap_or("none"),
      "route":route["route"].as_str().filter(|v|!v.is_empty()).unwrap_or("none"),
      "stage":phase,"code":state["code"].as_str().unwrap_or("ok"),"elapsedBucket":match started.elapsed().as_millis(){0..500=>"<500ms",500..2000=>"<2s",2000..10000=>"<10s",_=>">=10s"}});
    if state["offer"]["version"].is_string() {
        record["targetVersion"] = state["offer"]["version"].clone();
    }
    {
        let _lock = updates.logs.lock().unwrap();
        let _ = diagnostics::journal(&logs, now(), Some(&record));
    }
    accepted(updates.publish(host, state))
}

async fn perform(
    host: &Arc<Host>,
    window: &WebviewWindow,
    action: &str,
    input: &Value,
    channel: &str,
    pending: &mut Option<Pending>,
) -> Value {
    let app = window.app_handle();
    let installed = edition() == "installed";
    if action == "update.check" {
        pending.take();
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
    fn schedule_and_ordered_snapshots() {
        let mut prefs = json!({"channel":"stable","frequency":"daily","lastCheckedAt":{"stable":100},"backoffUntil":{"stable":0}});
        assert!(!due(&prefs, 86400099, false));
        assert!(due(&prefs, 86400100, true));
        prefs["frequency"] = json!("weekly");
        assert!(!due(&prefs, 86400100, false));
        prefs["frequency"] = json!("startup");
        assert!(!due(&prefs, 100, true));
        assert!(due(&prefs, 100, false));
        prefs["backoffUntil"]["stable"] = json!(101);
        assert!(!due(&prefs, 100, false));
        prefs["frequency"] = json!("manual");
        assert!(!due(&prefs, 500, false));
        let updates = Updates::default();
        let guard = updates.pending.try_lock().unwrap();
        assert!(updates.pending.try_lock().is_err());
        let first = updates.advance(json!({"phase":"checking"}));
        let second = updates.advance(json!({"phase":"available"}));
        assert_eq!(first["sequence"], 1);
        assert_eq!(second["sequence"], 2);
        assert_eq!(updates.snapshot(), second);
        drop(guard);
        for expected in [1, 2, 3, 4, 4] {
            assert_eq!(updates.next_failures("stable", true), expected);
        }
        assert_eq!(updates.next_failures("preview", true), 1);
        assert_eq!(updates.next_failures("stable", false), 0);
    }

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
