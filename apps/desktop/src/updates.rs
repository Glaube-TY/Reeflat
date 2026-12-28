use reeflat_contract::{APP_VERSION, broker::Context, now_ms};
use reeflat_core::{
    update::{Update, VerifiedSetup, diagnostics, manifest},
    workspace::{Root, installation_updates},
};
use reeflat_desktop::installer;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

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

type Outcome<T> = Result<T, &'static str>;

pub const ACTIONS: [&str; 7] = [
    "update.snapshot",
    "update.configure",
    "update.auto",
    "update.check",
    "update.download",
    "update.cancel",
    "update.install",
];

fn task_id() -> Outcome<String> {
    let value =
        unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(|_| "update_unavailable")?;
    Ok(format!("{value:?}").to_ascii_lowercase())
}

fn check(
    channel: &str,
    automatic: bool,
    route: &mut &'static str,
    source: &mut &'static str,
    profile: &std::path::Path,
) -> Outcome<Update> {
    if reeflat_core::update::RELEASE_ROOT_KEY.is_none() {
        return Err("update_unavailable");
    }
    let feeds = manifest::feeds(channel).ok_or("invalid_argument")?;
    let bytes = installer::fetch_manifest(&feeds, automatic, route, source)
        .map_err(|_| "update_unavailable")?;
    Update::release(&bytes, channel, profile, false).map_err(|_| "update_unavailable")
}

#[derive(Default)]
struct Pending {
    started: bool,
    failures: [usize; 2],
    update: Option<Update>,
    setup: Option<VerifiedSetup>,
}

pub struct Updates {
    profile: PathBuf,
    edition: &'static str,
    root: Weak<Root>,
    state: Mutex<Value>,
    boot: Mutex<Value>,
    pending: Mutex<Pending>,
    cancelled: AtomicBool,
}

impl Updates {
    pub fn new(profile: PathBuf, edition: &'static str, root: Weak<Root>) -> Self {
        Self {
            profile,
            edition,
            root,
            state: Mutex::default(),
            boot: Mutex::default(),
            pending: Mutex::default(),
            cancelled: AtomicBool::new(false),
        }
    }

    pub fn enrich(&self, boot: &reeflat_core::update::handoff::Boot) {
        let mut notice = json!({});
        boot.enrich(&mut notice);
        *self.boot.lock().unwrap() = notice;
    }
    pub fn protection(&self, status: &str) {
        self.boot.lock().unwrap()["snapshotProtection"] = json!(status);
    }
    fn automatic_proxy(&self) -> bool {
        reeflat_core::workspace::ApplicationSettings::open(&self.profile)
            .and_then(|prefs| prefs.network_proxy(None))
            .is_ok_and(|mode| mode == "auto")
    }
    pub fn snapshot(&self) -> Value {
        let mut state = self.state.lock().unwrap().clone();
        if let (Some(fields), Some(notice)) =
            (state.as_object_mut(), self.boot.lock().unwrap().as_object())
        {
            fields.extend(notice.clone());
        }
        state
    }
    fn publish(&self, mut next: Value) -> Value {
        let mut current = self.state.lock().unwrap();
        next["sequence"] = json!(current["sequence"].as_u64().unwrap_or_default() + 1);
        *current = next;
        drop(current);
        self.snapshot()
    }
    fn preferences(&self, action: &str, value: &Value) -> Outcome<Value> {
        installation_updates(&self.profile, action, value.to_string().as_bytes()).map_err(|e| e.0)
    }
    pub fn dispatch(&self, action: &str, input: &Value) -> Outcome<Value> {
        let mut state = self.snapshot();
        if action == "update.snapshot" && !state.is_null() {
            return Ok(state);
        }
        if action == "update.cancel" {
            if state["phase"] != "downloading" || input["taskId"] != state["taskId"] {
                return Err("busy");
            }
            self.cancelled.store(true, Ordering::Release);
            return Ok(state);
        }
        let mut job = self.pending.try_lock().map_err(|_| "busy")?;
        state = self.snapshot();
        if state["phase"] == "handoff" {
            return Err("update_shutdown_failed");
        }
        let prefs = if action == "update.configure" {
            self.preferences("configure", input)?
        } else {
            self.preferences("read", &json!({}))?
        };
        let channel = prefs["channel"].as_str().ok_or("update_unavailable")?;
        if state["channel"] != channel {
            job.update = None;
            job.setup = None;
            state = json!({"phase":"idle","taskId":task_id()?,"edition":self.edition,"channel":channel});
        }
        state["preferences"] = prefs.clone();
        let started = Instant::now();
        let mut route = "direct";
        let mut source = "none";
        let logs = self.profile.join("logs");
        let event = match action {
            "update.snapshot" | "update.configure" => return Ok(self.publish(state)),
            "update.auto" | "update.check" => {
                let automatic = action == "update.auto";
                if automatic && (state["phase"] == "ready" || !due(&prefs, now_ms(), job.started)) {
                    return Ok(self.publish(state));
                }
                job.started = true;
                job.setup = None;
                job.update = None;
                state["taskId"] = json!(task_id()?);
                state["offer"] = Value::Null;
                state["phase"] = json!("checking");
                state["progress"] = Value::Null;
                self.publish(state.clone());
                let result = check(
                    channel,
                    self.automatic_proxy(),
                    &mut route,
                    &mut source,
                    &self.profile,
                );
                let failed = result.is_err();
                let index = usize::from(channel == "preview");
                if !failed || automatic {
                    job.failures[index] = if failed {
                        (job.failures[index] + 1).min(4)
                    } else {
                        0
                    };
                    if let Ok(next) = self.preferences(
                        "record",
                        &json!({"channel":channel,"failures":job.failures[index]}),
                    ) {
                        state["preferences"] = next;
                    }
                }
                let stage = if failed { "response" } else { "ok" };
                state["diagnostic"] = json!({"purpose":"update","channel":channel,"source":source,"route":route,"stage":stage,"elapsedMs":started.elapsed().as_millis()});
                match result {
                    Ok(update) => {
                        let mut offer = update.offer();
                        state["phase"] = offer["phase"].clone();
                        if offer["phase"] == "available" {
                            offer["installable"] = json!(self.edition == "installed");
                            offer["source"] = json!(source);
                            state["offer"] = offer;
                            job.update = Some(update);
                        }
                        state["code"] = Value::Null;
                    }
                    Err(code) => {
                        state["phase"] = json!("unavailable");
                        state["code"] = json!(code)
                    }
                }
                "check"
            }
            "update.download" | "update.install" => {
                if self.edition != "installed" {
                    return Err("capability_unavailable");
                }
                if state["offer"].is_null()
                    || input["version"] != state["offer"]["version"]
                    || input["channel"] != channel
                    || input["taskId"] != state["taskId"]
                {
                    return Err("update_unavailable");
                }
                state["code"] = Value::Null;
                job.update
                    .as_ref()
                    .ok_or("update_unavailable")?
                    .refresh(&self.profile)
                    .map_err(|_| "update_unavailable")?;
                if action == "update.download" {
                    if !matches!(
                        state["phase"].as_str(),
                        Some("available" | "failed" | "cancelled")
                    ) {
                        return Err("busy");
                    }
                    let offer = job.update.as_ref().ok_or("update_unavailable")?;
                    std::fs::create_dir_all(&logs).map_err(|_| "update_download_failed")?;
                    self.cancelled.store(false, Ordering::Release);
                    state["taskId"] = json!(task_id()?);
                    state["phase"] = json!("downloading");
                    state["progress"] =
                        json!({"receivedBytes":0,"totalBytes":state["offer"]["size"]});
                    self.publish(state.clone());
                    match installer::download(
                        offer,
                        &logs,
                        self.automatic_proxy(),
                        &mut route,
                        &mut source,
                        |bytes| {
                            let mut snapshot = self.state.lock().unwrap();
                            snapshot["progress"]["receivedBytes"] = json!(bytes);
                            snapshot["sequence"] =
                                json!(snapshot["sequence"].as_u64().unwrap_or_default() + 1);
                        },
                        || self.cancelled.load(Ordering::Acquire),
                    ) {
                        Ok(setup) => {
                            job.setup = Some(setup);
                            state["phase"] = json!("ready")
                        }
                        Err(_) => {
                            let cancelled = self.cancelled.load(Ordering::Acquire);
                            state["phase"] = json!(if cancelled { "cancelled" } else { "failed" });
                            state["code"] = json!(if cancelled {
                                "cancelled"
                            } else {
                                "update_download_failed"
                            });
                        }
                    }
                    state["progress"] = Value::Null;
                    "download"
                } else {
                    if state["phase"] != "ready"
                        || job.setup.is_none()
                        || super::windows_host::other_workbench()
                    {
                        return Err("busy");
                    }
                    let root = self.root.upgrade().ok_or("update_shutdown_failed")?;
                    root.gate
                        .drain(&Context::default())
                        .map_err(|_| "update_drain_timeout")?;
                    if root
                        .ensure_pre_update(input["version"].as_str().unwrap_or_default())
                        .is_err()
                    {
                        root.gate.release();
                        return Err("update_snapshot_failed");
                    }
                    state["phase"] = json!("handoff");
                    "install"
                }
            }
            _ => return Err("invalid_argument"),
        };
        let stamp = now_ms();
        let bucket = match started.elapsed().as_millis() {
            0..=499 => "<500ms",
            500..=1999 => "<2s",
            2000..=9999 => "<10s",
            _ => ">=10s",
        };
        let attempt = state["taskId"]
            .as_str()
            .unwrap_or_default()
            .replace('-', "");
        let record = json!({"ts":stamp,"attemptId":attempt.get(..12),"platform":"windows","edition":self.edition,"event":event,"channel":channel,"source":source,"route":route,"stage":state["phase"],"code":state["code"].as_str().unwrap_or("ok"),"elapsedBucket":bucket,"currentVersion":APP_VERSION});
        let _ = diagnostics::journal(&logs, stamp, Some(&record));
        Ok(self.publish(state))
    }
    pub fn finish(&self) -> Outcome<()> {
        let job = self.pending.lock().unwrap();
        if self.snapshot()["phase"] == "handoff" {
            if self.root.upgrade().is_some() || super::windows_host::other_workbench() {
                return Err("update_shutdown_failed");
            }
            job.update
                .as_ref()
                .ok_or("update_unavailable")?
                .refresh(&self.profile)
                .map_err(|_| "update_unavailable")?;
            installer::install(
                job.setup.as_ref().ok_or("update_unavailable")?,
                &self.profile.join("logs"),
                true,
            )
            .map_err(|_| "update_unavailable")?;
        }
        Ok(())
    }
}
#[test]
fn scheduler_and_authorization() {
    let settings = tempfile::tempdir().unwrap();
    let updates = Updates::new(settings.path().to_owned(), "development", Weak::new());
    *updates.boot.lock().unwrap() = json!({"postUpdate":{"outcome":"verified"}});
    updates.protection("pending");
    let first = updates.dispatch("update.snapshot", &json!({})).unwrap();
    assert_eq!(first["postUpdate"]["outcome"], "verified");
    assert_eq!(first["snapshotProtection"], "pending");
    assert_eq!(first, updates.snapshot());
    assert_eq!(first["phase"], "idle");
    assert!(due(&first["preferences"], now_ms(), false));
    let mut prefs = first["preferences"].clone();
    prefs["frequency"] = json!("manual");
    let manual=updates.dispatch("update.configure",&json!({"state":prefs["state"],"channel":"stable","frequency":"manual","skippedVersion":""})).unwrap();
    let skipped = updates.dispatch("update.auto", &json!({})).unwrap();
    assert_eq!(manual["taskId"], skipped["taskId"]);
    assert_eq!(skipped["phase"], "idle");
    assert!(!updates.pending.lock().unwrap().started);
    prefs["frequency"] = json!("daily");
    prefs["lastCheckedAt"]["stable"] = json!(100);
    assert!(!due(&prefs, 86400099, true));
    assert!(due(&prefs, 86400100, true));
    for action in ["update.install", "update.download"] {
        assert_eq!(
            updates.dispatch(action, &json!({})),
            Err("capability_unavailable")
        );
    }
    assert_eq!(updates.dispatch("update.cancel", &json!({})), Err("busy"));
    assert!(!due(
        &json!({"frequency":"startup","channel":"stable","backoffUntil":{"stable":0}}),
        1,
        true
    ));
}
