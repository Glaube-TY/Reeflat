use super::*;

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
        let pending = journal.is_object();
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
        let moved = reason == "sync_mode_changed";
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
