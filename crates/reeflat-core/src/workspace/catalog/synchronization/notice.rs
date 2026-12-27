use super::*;

pub(super) const CHECKING: &str = sync::bucket::MIGRATING.0;
pub(super) const UNKNOWN_RETURN: &str = "sync_mode_unconfirmed";
pub(super) const CANCELLED_RETURN: &str = "sync_mode_cancelled";
const CHANGED: &str = "sync_mode_changed";

pub(super) fn returned_to_hub(binding: &Value, live: &Value) -> bool {
    let hub = &live["hub"];
    let target = &binding["modeProbe"];
    live["accountId"] == binding["accountId"]
        && live["mode"] == "hub"
        && live.get("pending") == Some(&Value::Null)
        && hub["epoch"] == binding["epoch"]
        && is_id(string(hub, "generation"))
        && valid_digest(string(hub, "head"))
        && binding["revoked"] != true
        && binding["fork"].is_null()
        && matches!(
            string(binding, "reason"),
            "" | CHECKING | UNKNOWN_RETURN | CHANGED | CANCELLED_RETURN
        )
        && (target.is_null()
            || target["hubId"] == hub["hubId"]
                && target["generation"] == hub["generation"]
                && target["digest"] == hub["head"]
                && target["memberGen"] == live["memberGen"]
                && number(target, "expectedTerm").checked_add(2) == live["term"].as_i64())
}

fn control_result(binding: &Value, result: Result<Value>, exhausted: bool) -> Value {
    let mut next = binding.clone();
    let waiting = if exhausted { UNKNOWN_RETURN } else { CHECKING };
    let reason = match result {
        Err(Error("device_revoked")) => {
            next["revoked"] = json!(true);
            "device_revoked"
        }
        Err(_) => waiting,
        Ok(live) if returned_to_hub(binding, &live) => CHANGED,
        Ok(live)
            if live["accountId"] == binding["accountId"]
                && live["mode"] == "bucket"
                && live["bucket"]["generation"] == binding["incarnation"] =>
        {
            let pending = &live["pending"];
            if pending.is_null() {
                if binding["modeProbe"].is_object() {
                    CANCELLED_RETURN
                } else {
                    waiting
                }
            } else if pending["expectedMode"] == "bucket"
                && pending["targetMode"] == "hub"
                && pending["memberGen"] == live["memberGen"]
                && pending["offline"] == false
                && pending["initiatedBy"] == pending["hubId"]
                && !string(pending, "hubId").is_empty()
                && is_id(string(pending, "generation"))
                && valid_digest(string(pending, "digest"))
                && pending["expectedTerm"].is_u64()
                && number(pending, "expectedTerm").checked_add(1) == live["term"].as_i64()
            {
                next["modeProbe"] = json!({"generation":pending["generation"],"digest":pending["digest"],
                    "memberGen":pending["memberGen"],"expectedTerm":pending["expectedTerm"],"hubId":pending["hubId"]});
                waiting
            } else {
                UNKNOWN_RETURN
            }
        }
        Ok(_) => UNKNOWN_RETURN,
    };
    next["reason"] = json!(reason);
    next["paused"] = json!(true);
    next
}

impl Root {
    pub(in crate::workspace) fn sync_settings_changed(&self) {
        let listeners = self
            .listeners
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        for host in listeners {
            host.lan.clear();
            host.signal_sync_revision();
        }
    }
}

impl Host {
    pub(super) fn verify_return(
        &self,
        ctx: &Context,
        binding: &Value,
        exhausted: bool,
    ) -> Result<()> {
        let next = control_result(binding, self.cloud_mode(ctx), exhausted);
        if &next != binding {
            self.save(BUCKET, Some(binding), &next)?;
        }
        if next["reason"] == CHECKING {
            return Err(sync::bucket::MIGRATING);
        }
        Ok(())
    }

    pub(super) fn observe_sync_contact(&self, connected: bool) {
        if !self.sync_contact.swap(connected, Ordering::AcqRel) && connected {
            self.signal_sync_revision();
        }
    }

    pub(in crate::workspace::catalog) fn signal_sync_revision(&self) {
        self.sync_revision.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_all();
    }

    pub(in crate::workspace::catalog) fn sync_summary(&self) -> Result<Value> {
        let connected = self
            .channel
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|channel| channel.deadline > Instant::now());
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let scope = format!("device:{}", self.device);
        let mut read = stores.db[0].prepare_cached(
            "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
        )?;
        let mut setting = |key: &str| -> Result<Value> {
            let raw: Option<String> = read
                .query_row(params![scope, key], |row| row.get(0))
                .optional()?;
            Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)
        };
        let journal = setting(CROSSING)?;
        let mut binding = setting(BUCKET)?;
        let local = if binding.is_object() {
            "bucket"
        } else {
            binding = setting(BINDING)?;
            if binding.is_object() { "hub" } else { "none" }
        };
        drop(read);
        drop(stores);
        let role = string(&binding, "role");
        let reason = string(&binding, "reason");
        let pending = journal.is_object() || matches!(reason, CHECKING | UNKNOWN_RETURN);
        let revoked = binding["revoked"] == true;
        let changed = binding["spaceChanged"] == true;
        let blocked = local != "none"
            && !self
                .accounts
                .permits_sync_display(string(&binding, "accountId"));
        let paused = revoked || changed || pending || blocked || binding["paused"] == true;
        let active = !paused && (local == "bucket" || local == "hub" && connected);
        let weak = reason == "bucket_recovery_only";
        let unlock = reason == "sync_password_updated";
        let moved = reason == CHANGED;
        Ok(json!({
            "local":local,"role":role,"kind":string(&binding,"kind"),
            "paused":paused,"revoked":revoked,"unlock":unlock,"active":active,"weak":weak,
            "pending":pending,"canCancel":journal["stage"]=="prepared","moved":moved,
            "changed":changed,"blocked":blocked,
            "attention":revoked || changed || pending || blocked || !reason.is_empty()
        }))
    }
}

#[test]
fn bucket_return_requires_the_same_verified_handover_without_unfreezing() -> Result<()> {
    let binding = json!({"accountId":"a","role":"bucket","epoch":id()?,"incarnation":id()?,
        "phase":"ready","revoked":false,"paused":false});
    let pending = json!({"expectedMode":"bucket","targetMode":"hub","hubId":"h","initiatedBy":"h",
        "generation":id()?,"expectedTerm":8,"memberGen":2,"digest":digest("cut"),"offline":false});
    let mut live = json!({"mode":"bucket","term":9,"accountId":"a","memberGen":2,"pending":null,
        "bucket":{"generation":binding["incarnation"]}});
    let sealed = control_result(&binding, Ok(live.clone()), false);
    assert_eq!(sealed["reason"], CHECKING);
    live["pending"] = pending.clone();
    let checking = control_result(&sealed, Ok(live.clone()), false);
    assert_eq!(checking["reason"], CHECKING);
    assert_eq!(checking, control_result(&checking, Ok(live.clone()), false));
    assert_eq!(checking, control_result(&checking, Err(UNAVAILABLE), false));
    let expired = control_result(&checking, Err(UNAVAILABLE), true);
    assert_eq!(expired["reason"], UNKNOWN_RETURN);
    assert_eq!(expired["paused"], true);
    let revoked = control_result(&checking, Err(Error("device_revoked")), false);
    assert_eq!(revoked["revoked"], true);
    live["pending"] = Value::Null;
    live["term"] = json!(10);
    let cancelled = control_result(&checking, Ok(live), false);
    assert_eq!(cancelled["reason"], CANCELLED_RETURN);
    assert_eq!(cancelled["paused"], true);
    let mut target = json!({"mode":"hub","term":10,"accountId":"a","memberGen":2,"pending":null,
        "hub":{"epoch":binding["epoch"],"generation":pending["generation"],"hubId":"h","head":pending["digest"]}});
    let moved = control_result(&checking, Ok(target.clone()), false);
    assert_eq!(moved["reason"], CHANGED);
    assert_eq!(moved["paused"], true);
    assert!(returned_to_hub(&expired, &target));
    assert!(!returned_to_hub(&revoked, &target));
    for reason in [
        "bucket_frontier_rejected",
        "sync_object_integrity",
        "bucket_writer_fork",
    ] {
        let mut rejected = binding.clone();
        rejected["reason"] = json!(reason);
        assert!(!returned_to_hub(&rejected, &target));
    }
    target["hub"]["head"] = json!(digest("another"));
    assert!(!returned_to_hub(&checking, &target));
    Ok(())
}

#[test]
fn shell_revision_round_trips_idle_pause_and_resubscription() -> Result<()> {
    let (folder, _proof, root) = crate::workspace::tests::create()?;
    let settings = folder.path().join("settings");
    fs::create_dir(&settings)?;
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )?;
    let subscribe = || {
        host.events(
            &Context::default(),
            "platform.events.subscribe",
            &json!({"operationId":"platform.events.entities","input":{}}),
        )
    };
    let next = |session: &Value, controls: bool| {
        let mut request =
            json!({"subscriptionId":session["subscriptionId"],"afterSequence":0,"waitMs":0});
        if controls {
            request["surfaceIds"] = json!([]);
        }
        host.events(&Context::default(), "platform.events.next", &request)
    };
    let session = subscribe()?;
    assert!(next(&session, true)?.get("syncRevision").is_none());
    let mut binding = json!({"role":"bucket","kind":"s3","accountId":"private-account","protected":"private-packet","paused":true,"reason":"sync_password_updated"});
    host.save(BUCKET, None, &binding)?;
    assert!(next(&session, false)?.get("syncRevision").is_none());
    let paused = next(&session, true)?;
    assert_eq!(paused["kind"], "idle");
    assert_eq!(paused["sequence"], 0);
    assert_eq!(paused["syncNotice"]["unlock"], true);
    assert!(!paused.to_string().contains("private-"));
    assert!(next(&session, true)?.get("syncNotice").is_none());
    assert_eq!(
        next(&subscribe()?, true)?["syncNotice"],
        paused["syncNotice"]
    );
    let prior = binding.clone();
    binding["reason"] = json!("device_revoked");
    binding["revoked"] = json!(true);
    host.save(BUCKET, Some(&prior), &binding)?;
    let revoked = next(&session, true)?;
    assert!(revoked["syncRevision"] != paused["syncRevision"]);
    assert_eq!(revoked["syncNotice"]["revoked"], true);
    assert_eq!(revoked["syncNotice"]["unlock"], false);
    host.observe_sync_contact(true);
    let first = host.sync_revision.load(Ordering::Acquire);
    host.observe_sync_contact(true);
    assert_eq!(host.sync_revision.load(Ordering::Acquire), first);
    host.observe_sync_contact(false);
    host.observe_sync_contact(true);
    assert_eq!(host.sync_revision.load(Ordering::Acquire), first + 1);
    host.close();
    Ok(())
}
