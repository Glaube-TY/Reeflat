use super::*;
use sync::bucket::{Endpoint, Grade};

const MOVED: Error = Error("hub_selection_changed");
fn matches_source(journal: &Value, live: &Value) -> bool {
    let intent = &journal["intent"];
    let mode = string(intent, "expectedMode");
    live["accountId"] == journal["accountId"]
        && live["installationId"] == journal["installationId"]
        && live["mode"] == mode
        && live[mode]["generation"] == journal["source"]
        && match mode {
            "hub" => {
                live["hub"]["hubId"] == journal["installationId"]
                    && live["hub"]["epoch"] == journal["epoch"]
            }
            "bucket" => {
                live["bucket"]["digest"] == journal["baseline"]
                    && intent["hubId"] == journal["installationId"]
            }
            "none" => true,
            _ => false,
        }
}
fn committed(journal: &Value, live: &Value) -> bool {
    let intent = &journal["intent"];
    let target = string(intent, "targetMode");
    live["accountId"] == journal["accountId"]
        && live["installationId"] == journal["installationId"]
        && live["pending"].is_null()
        && live["mode"] == target
        && live[target]["generation"] == intent["generation"]
        && string(intent, "expectedTerm")
            .parse::<i64>()
            .ok()
            .and_then(|n| n.checked_add(2))
            == live["term"].as_i64()
        && if target == "hub" {
            live[target]["epoch"] == journal["epoch"]
                && live[target]["hubId"] == intent["hubId"]
                && live[target]["head"] == intent["digest"]
        } else {
            live[target]["digest"] == intent["digest"]
        }
}
fn continuing(journal: &Value, live: &Value, explicit: bool) -> Result<Value> {
    require(
        matches_source(journal, live) && journal["members"].is_u64() && live["memberGen"].is_u64(),
        MOVED,
    )?;
    let mut next = journal.clone();
    let intent = &mut next["intent"];
    let term = string(intent, "expectedTerm")
        .parse::<i64>()
        .map_err(|_| BAD)?;
    let pending = &live["pending"];
    let current = number(live, "term");
    if pending.is_object() {
        require(
            current == term + 1
                && pending["initiatedBy"] == live["installationId"]
                && journal["members"] == pending["memberGen"]
                && pending["memberGen"] == live["memberGen"]
                && pending["expectedTerm"] == term
                && pending["offline"] == false
                && [
                    "expectedMode",
                    "targetMode",
                    "generation",
                    "hubId",
                    "digest",
                    "requestId",
                ]
                .iter()
                .all(|field| pending[field] == intent[field]),
            MOVED,
        )?;
    } else if current != term || journal["members"] != live["memberGen"] {
        require(
            explicit
                && current >= term
                && live["memberGen"].as_u64() >= journal["members"].as_u64(),
            MOVED,
        )?;
        let generation = id()?;
        require(generation.as_str() > string(intent, "generation"), MOVED)?;
        intent["generation"] = json!(generation);
        intent["requestId"] = json!(id()?);
        intent["expectedTerm"] = json!(current.to_string());
        next["members"] = live["memberGen"].clone();
    }
    Ok(next)
}

fn wait_for_cut(pending: &Value, issued: bool, local_now: i64) -> i64 {
    let since = if issued {
        number(pending, "expiresAt").saturating_sub(120_000)
    } else {
        local_now
    };
    number(pending, "notBefore")
        .saturating_sub(since)
        .clamp(0, 50_000)
}

impl Host {
    fn local_connection(&self) -> Result<(&'static str, Value)> {
        if let Some(v) = self.setting(BUCKET)? {
            return Ok(("bucket", v));
        }
        if let Some(v) = self.setting(BINDING)?.filter(Value::is_object) {
            return Ok(("hub", v));
        }
        Ok(("none", Value::Null))
    }
    fn storage_read(&self, ctx: &Context) -> Result<Value> {
        let (local, binding) = self.local_connection()?;
        let journal = self.setting(CROSSING)?;
        let legacy = local == "none" && legacy_relay(&self.root.inner.lock().unwrap())?;
        let cloud = if legacy {
            Ok(Value::Null)
        } else {
            self.cloud_mode(ctx)
        };
        let connected = local != "hub"
            || self
                .channel
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|channel| channel.deadline > Instant::now());
        let offline = cloud.is_err();
        let live = cloud.unwrap_or_default();
        let mode = live["mode"].as_str().unwrap_or(local);
        let moved = local != "none"
            && !offline
            && live["pending"].is_null()
            && if local == "bucket" && mode == "hub" {
                notice::returned_to_hub(&binding, &live)
            } else {
                mode != local
                    || local == "bucket" && live["bucket"]["generation"] != binding["incarnation"]
            };
        let checking = local == "bucket"
            && !moved
            && matches!(
                string(&binding, "reason"),
                notice::CHECKING | notice::UNKNOWN_RETURN
            );
        let unconfirmed = checking && (offline || binding["reason"] == notice::UNKNOWN_RETURN);
        let account_changed =
            binding.is_object() && !offline && live["accountId"] != binding["accountId"];
        let revoked = binding["revoked"] == true || account_changed;
        let pending = journal.is_some() || checking || live["pending"].is_object();
        let paused = binding["paused"] == true || revoked || moved || pending;
        let local_downtime = local == "hub"
            && binding["role"] == "client"
            && !connected
            && !offline
            && live["hub"]["leaseUntil"]
                .as_i64()
                .is_some_and(|until| until <= timestamp_ms());
        let revision = if local == "bucket" && !revoked {
            self.bucket_account().and_then(|account| {
                self.root
                    .bucket_revision(&account, &binding, !paused && !offline)
            })
        } else {
            Ok(0)
        };
        let lan = if local == "bucket" {
            self.lan.status(self.root.lan_enabled()?)
        } else {
            Value::Null
        };
        let stores = self.root.inner.lock().unwrap();
        let counts = stores.sync_counts(string(&binding, "epoch"))?;
        let dirty =
            number(&counts, "pending") + number(&counts, "unknown") + number(&counts, "drafts");
        Ok(
            json!({"lan":lan,"legacyRelay":legacy,"mode":mode,"local":local,"kind":string(&binding,"kind"),"active":local!="none"&&!paused&&connected,"paused":paused,"revoked":revoked,
        "unlock":binding["reason"]=="sync_password_updated","moved":moved,"canHost":matches!(self.options.backend.as_str(),"windows"|"docker"),
        "source":binding["role"]=="hub"&&live["hub"]["hubId"]==live["installationId"],"term":number(&live,"term"),"memberGen":number(&live,"memberGen"),
        "revision":revision.as_ref().copied().unwrap_or(0),"generation":number(&binding,"generation"),"dirty":dirty,"conflicts":counts["conflicts"],"pending":pending,
        "unconfirmed":unconfirmed,"cancelled":!moved&&binding["reason"]==notice::CANCELLED_RETURN,
        "canRetry":journal.is_some(),"canCancel":journal.is_some_and(|v|v["stage"]=="prepared"),"weak":binding["reason"]=="bucket_recovery_only","offline":offline||local_downtime||revision.is_err(),"empty":empty(&stores)?}),
        )
    }
    fn install_connection(
        &self,
        old: &Value,
        journal: Option<&Value>,
        mut next: Value,
    ) -> Result<()> {
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(
            !stores.offline && stores.g.device_id == self.device && stores.g.space_id == self.space,
            CONFLICT,
        )?;
        let scope = format!("device:{}", self.device);
        let epoch = string(&next, "epoch").to_owned();
        let target = if next["role"] == "bucket" {
            BUCKET
        } else {
            BINDING
        };
        let current = if old["role"] == "bucket" {
            BUCKET
        } else {
            BINDING
        };
        let stored = |key: &str| -> Result<Value> {
            let raw: Option<String> = stores.db[0]
                .query_row(
                    "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                    params![scope, key],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)
        };
        require(
            stored(current)? == *old
                && stored(CROSSING)? == *journal.unwrap_or(&Value::Null)
                && (current == target || stored(target)?.is_null()),
            CONFLICT,
        )?;
        if next.is_object() && next != *old {
            require(
                is_id(&epoch)
                    && (old.is_null()
                        || old["epoch"] == epoch
                            && old["accountId"] == next["accountId"]
                            && old["revoked"] != true),
                MOVED,
            )?;
            if let Some((prior, member)) = stores.publication()? {
                require(prior == epoch, CONFLICT)?;
                next["memberGeneration"] = json!(member);
            }
            if target == BINDING {
                stores.restore_sync_role(&epoch, string(&next, "role"))?;
            }
        }
        let tx = stores.db[0].unchecked_transaction()?;
        put(&tx, &scope, current, &Value::Null)?;
        put(&tx, &scope, target, &next)?;
        put(&tx, &scope, CROSSING, &Value::Null)?;
        if next["role"] == "hub" {
            put(&tx, &scope, "embedded-hub", &json!({"enabled":true}))?;
        }
        tx.commit()?;
        self.hub_revision.fetch_add(1, Ordering::AcqRel);
        stores.refresh_publication()?;
        stores.changed();
        drop(stores);
        self.stop_mode_hub();
        self.root.sync_settings_changed();
        Ok(())
    }
    fn settled_cut(&self, epoch: &str) -> Result<()> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        settled(&stores.sync_counts(epoch)?, false)
    }
    fn begin_crossing(&self, ctx: &Context, v: &Value, old: &Value) -> Result<()> {
        let password = string(v, "password");
        let action = string(v, "action");
        let operation = id()?;
        let epoch = if action == "host" {
            id()?
        } else {
            string(old, "epoch").to_owned()
        };
        let live = self.cloud_mode(ctx)?;
        require(
            live["pending"].is_null()
                && old["paused"] != true
                && old["revoked"] != true
                && (old.is_null() || old["accountId"] == live["accountId"]),
            MOVED,
        )?;
        let account = self.bucket_account()?;
        let (target, hub, plan, cut) = if action == "toHub" {
            require(
                old["role"] == "bucket"
                    && live["mode"] == "bucket"
                    && old["incarnation"] == live["bucket"]["generation"],
                MOVED,
            )?;
            self.synchronize_active(ctx)?;
            self.settled_cut(&epoch)?;
            self.offer_mode_hub(ctx, &epoch)?;
            let plan = self.root.stage_return(&account, password, &operation)?;
            (
                "hub",
                live["installationId"].clone(),
                plan.clone(),
                plan["cutDigest"].clone(),
            )
        } else {
            let endpoint = Endpoint::new(&v["location"], &v["credentials"])?;
            let through = if action == "toBucket" {
                require(
                    old["role"] == "hub"
                        && live["mode"] == "hub"
                        && live["hub"]["epoch"] == epoch
                        && live["hub"]["hubId"] == live["installationId"],
                    MOVED,
                )?;
                self.verify_hub_password(password)?;
                self.synchronize_active(ctx)?;
                self.settled_cut(&epoch)?;
                Some(self.root.watermark(&epoch)?.0)
            } else {
                require(
                    old.is_null() && live["mode"] == "none" && password.chars().count() >= 8,
                    CONFLICT,
                )?;
                None
            };
            let plan = self
                .root
                .stage_bucket(&endpoint, &account, password, &epoch, through)?;
            ("bucket", json!(""), plan.clone(), plan["digest"].clone())
        };
        self.settled_cut(&epoch)?;
        ctx.check_current().map_err(|_| DENIED)?;
        let source = string(&live, "mode");
        let intent = json!({"expectedMode":source,"expectedTerm":number(&live,"term").to_string(),"targetMode":target,"generation":id()?,"requestId":id()?,"offline":"false","hubId":hub,"digest":cut});
        let journal = json!({"stage":"prepared","operation":operation,"accountId":live["accountId"],"installationId":live["installationId"],"epoch":epoch,"source":live[source]["generation"],"baseline":live["bucket"]["digest"],"members":live["memberGen"],"plan":plan,"intent":intent});
        self.save(CROSSING, None, &journal)?;
        self.advance_crossing(ctx, old, journal, password, false)
    }

    fn advance_crossing(
        &self,
        ctx: &Context,
        old: &Value,
        mut journal: Value,
        password: &str,
        explicit: bool,
    ) -> Result<()> {
        let epoch = string(&journal, "epoch").to_owned();
        let account = self.bucket_account()?;
        let returning = journal["intent"]["targetMode"] == "hub";
        require(
            journal["accountId"] == account.account
                && journal["installationId"] == account.installation
                && old["revoked"] != true,
            MOVED,
        )?;
        self.root.verify_bucket_secret(
            if returning {
                old
            } else {
                &journal["plan"]["binding"]
            },
            password,
        )?;
        let mut live = self.cloud_mode(ctx)?;
        if !committed(&journal, &live) {
            let next = continuing(&journal, &live, explicit)?;
            if next != journal {
                self.save(CROSSING, Some(&journal), &next)?;
                journal = next;
            }
            let issued = live["pending"].is_null();
            if issued {
                if returning {
                    live = self.offer_mode_hub(ctx, &epoch)?;
                }
                if journal["stage"] == "prepared" {
                    self.settled_cut(&epoch)?;
                    ctx.check_current().map_err(|_| DENIED)?;
                    let mut sealing = journal.clone();
                    sealing["stage"] = json!("sealing");
                    self.save(CROSSING, Some(&journal), &sealing)?;
                    journal = sealing;
                }
                self.stop_mode_hub();
                let intent = &journal["intent"];
                if returning {
                    if let Err(error) = self.root.seal_return(&account, &journal["plan"], password)
                    {
                        if self.root.superseded_return(&account, &journal["plan"])? {
                            let current = self.cloud_mode(ctx)?;
                            if current["pending"].is_null() && matches_source(&journal, &current) {
                                self.install_connection(old, Some(&journal), old.clone())?;
                            }
                        }
                        return Err(error);
                    }
                } else if intent["expectedMode"] == "hub" {
                    live = self.publish_mode_cut(
                        ctx,
                        &epoch,
                        string(intent, "digest"),
                        string(intent, "requestId"),
                    )?;
                    self.stop_mode_hub();
                }
                require(continuing(&journal, &live, false)? == journal, MOVED)?;
                live = self.cloud_transition(
                    ctx,
                    "handover",
                    intent,
                    journal["members"].as_u64().ok_or(BAD)?,
                )?;
            }
            continuing(&journal, &live, false)?;
            let delay = wait_for_cut(&live["pending"], issued, timestamp_ms());
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay as u64 + 120));
            }
            ctx.check_current().map_err(|_| DENIED)?;
            live = self.cloud_transition(
                ctx,
                "commit",
                &journal["intent"],
                journal["members"].as_u64().ok_or(BAD)?,
            )?;
            require(committed(&journal, &live), MOVED)?;
        }
        require(
            live["memberGen"] == journal["members"]
                || explicit && live["memberGen"].as_u64() > journal["members"].as_u64(),
            MOVED,
        )?;
        let target = if returning {
            self.mode_hub_binding(ctx, &epoch, string(&live["hub"], "generation"), password)?
        } else {
            self.root.activate_bucket(
                &account,
                password,
                &journal["plan"],
                string(&live["bucket"], "generation"),
            )?
        };
        let confirmed = self.cloud_mode(ctx)?;
        require(
            committed(&journal, &confirmed) && confirmed["memberGen"] == live["memberGen"],
            MOVED,
        )?;
        self.install_connection(old, Some(&journal), target)?;
        if returning {
            self.start_mode_hub(ctx)
        } else {
            self.synchronize_active(ctx)
        }
    }
    pub(super) fn storage_operation(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        if op == "read" && v["scope"] == "lan" {
            require(
                shape(v, "context scope", "") && self.setting(BUCKET)?.is_some(),
                INVALID,
            )?;
            return Ok(json!({"lan":self.lan.status(self.root.lan_enabled()?)}));
        }
        if op == "change" && v["action"] == "lan" {
            require(
                shape(v, "context action enabled", "")
                    && self.setting(BUCKET)?.is_some()
                    && !self.options.force_safe,
                DENIED,
            )?;
            let enabled = v["enabled"].as_bool().ok_or(INVALID)?;
            let previous = self.setting("bucket-lan")?;
            self.save("bucket-lan", previous.as_ref(), &json!({"enabled":enabled}))?;
            self.lan.clear();
            return Ok(json!({"lan":self.lan.status(enabled)}));
        }
        if op == "read" {
            require(shape(v, "context", ""), INVALID)?;
            return self.storage_read(ctx);
        }
        require(
            op == "change"
                && shape(
                    v,
                    "context action",
                    "location credentials password nextPassword digest",
                )
                && !self.root.offline()
                && !self.options.force_safe,
            DENIED,
        )?;
        let action = string(v, "action");
        let password = string(v, "password");
        if action == "copy" {
            require(shape(v, "context action", ""), INVALID)?;
            return self.independent_copy(ctx);
        }
        require(
            !legacy_relay(&self.root.inner.lock().unwrap())?,
            Error("sync_switch_unsettled"),
        )?;
        let access = self.sync_access().map_err(|_| DENIED)?;
        if matches!(action, "probe" | "preview") {
            let endpoint = Endpoint::new(&v["location"], &v["credentials"])?;
            if action == "probe" {
                return Ok(json!({"strong":endpoint.probe()?==Grade::Strong}));
            }
            self.refresh_bucket_keys(ctx)?;
            return Ok(endpoint
                .preview(&self.bucket_account()?, password)?
                .summary());
        }
        if action == "host" {
            self.sync_credentials(ctx, false)?;
        }
        let _guard = self.publishing.lock().unwrap();
        let (local, old) = self.local_connection()?;
        let bucket = local == "bucket";
        let key = if bucket { BUCKET } else { BINDING };
        require(
            access.current() && (old.is_null() || old["accountId"] == access.account_id),
            DENIED,
        )?;
        if let Some(journal) = self.setting(CROSSING)? {
            if action == "cancel" && journal["stage"] == "prepared" {
                self.install_connection(&old, Some(&journal), old.clone())?;
            } else {
                require(action == "retry", CONFLICT)?;
                self.advance_crossing(ctx, &old, journal, password, true)?;
            }
            return Ok(json!({"ok":true}));
        }
        if action == "verify-attachment" {
            require(
                bucket && shape(v, "context action", "") && self.replication_mounted(),
                DENIED,
            )?;
            let verified = self.root.verify_attachment(&self.bucket_account()?)?;
            self.offer_cache(ctx, &old);
            return Ok(
                json!({"lan":self.lan.status(self.root.lan_enabled()?),"verified":verified}),
            );
        }
        if matches!(action, "analyze" | "reclaim") {
            require(shape(v, "context action", ""), INVALID)?;
            require(
                bucket
                    && old["revoked"] != true
                    && old["phase"] == "ready"
                    && old["paused"] != true,
                DENIED,
            )?;
            return self
                .root
                .bucket_maintenance(&self.bucket_account()?, action == "reclaim");
        }
        if bucket && action == "resume" && old["revoked"] == true {
            require(shape(v, "context action", ""), INVALID)?;
            let moved = self.restore_bucket_device(ctx, &old)?;
            let mut next = old.clone();
            next["revoked"] = json!(false);
            next["paused"] = json!(moved);
            next.as_object_mut().ok_or(BAD)?.remove("reason");
            self.root
                .bucket_revision(&self.bucket_account()?, &next, false)?;
            require(access.current(), DENIED)?;
            self.save(BUCKET, Some(&old), &next)?;
            if !moved {
                self.synchronize_active(ctx)?;
            }
            return Ok(json!({"ok":true}));
        }
        require(
            old["revoked"] != true || action == "local",
            Error("device_revoked"),
        )?;
        match action {
            "host" | "toBucket" | "toHub" => self.begin_crossing(ctx, v, &old)?,
            "pause" | "resume" if old.is_object() => {
                let mut next = old.clone();
                if action == "resume" {
                    require(
                        old["reason"] != "sync_password_updated" && old["fork"].is_null(),
                        CONFLICT,
                    )?;
                    let live = self.cloud_mode(ctx)?;
                    require(
                        live["mode"] == local
                            && live["pending"].is_null()
                            && (!bucket || live["bucket"]["generation"] == old["incarnation"]),
                        MOVED,
                    )?;
                    next.as_object_mut().ok_or(BAD)?.remove("reason");
                    next.as_object_mut().ok_or(BAD)?.remove("modeProbe");
                }
                next["paused"] = json!(action == "pause");
                self.save(key, Some(&old), &next)?;
                self.stop_mode_hub();
                if action == "resume" {
                    self.synchronize_active(ctx)?;
                }
            }
            "check" => self.synchronize_active(ctx)?,
            "join" => {
                let endpoint = Endpoint::new(&v["location"], &v["credentials"])?;
                let account = self.bucket_account()?;
                if old.is_null() && empty(&self.root.inner.lock().unwrap())? {
                    self.adopt_blank_bucket(
                        ctx,
                        &endpoint,
                        &account,
                        password,
                        string(v, "digest"),
                    )?;
                    return Ok(json!({"restart":true}));
                }
                self.sync_credentials(ctx, false)?;
                let next = self.root.adopt_bucket(
                    &endpoint,
                    &account,
                    password,
                    string(v, "digest"),
                    string(&old, "epoch"),
                )?;
                self.install_connection(&old, None, next)?;
                self.synchronize_active(ctx)?;
            }
            "continueHub" | "unlock"
                if bucket && action == "continueHub"
                    || action == "unlock" && old["role"] == "client" =>
            {
                let live = self.cloud_mode(ctx)?;
                require(
                    notice::returned_to_hub(&old, &live)
                        && live["hub"]["hubId"] != live["installationId"],
                    MOVED,
                )?;
                let next = self.mode_hub_binding(
                    ctx,
                    string(&old, "epoch"),
                    string(&live["hub"], "generation"),
                    password,
                )?;
                self.install_connection(&old, None, next)?;
                self.start_mode_hub(ctx)?;
            }
            "rotate" => {
                let next = string(v, "nextPassword");
                require((8..=512).contains(&next.chars().count()), INVALID)?;
                if bucket {
                    self.root
                        .rotate_bucket(&self.bucket_account()?, password, next)?;
                } else {
                    self.change_hub_password(ctx, password, next)?;
                }
            }
            "unlock" if bucket => self.root.unlock_bucket(&self.bucket_account()?, password)?,
            "local" if old.is_object() => {
                let live = self.cloud_mode(ctx)?;
                require(
                    live["pending"].is_null()
                        && (live["mode"] != local
                            || old["role"] != "hub"
                                && (old["role"] != "bucket"
                                    || old["incarnation"] != live["bucket"]["generation"])),
                    CONFLICT,
                )?;
                self.install_connection(&old, None, Value::Null)?;
            }
            _ => return Err(INVALID),
        }
        Ok(json!({"ok":true}))
    }
}

#[cfg(test)]
#[test]
fn expired_or_revoked_cut_requires_explicit_continuation() -> Result<()> {
    let generation = id()?;
    let epoch = id()?;
    let intent = json!({"expectedMode":"hub","expectedTerm":"15","targetMode":"bucket","hubId":"","requestId":id()?,"generation":generation,"digest":digest("closed"),"offline":"false"});
    let journal = json!({"intent":intent,"epoch":epoch,"source":id()?,"accountId":"member","installationId":"owner","members":7,"operation":id()?,"stage":"sealing"});
    let mut live = json!({"term":16,"mode":"hub","accountId":"member","installationId":"owner","memberGen":7,"hub":{"epoch":epoch,"hubId":"owner","generation":journal["source"]},"pending":intent});
    let pending = &mut live["pending"];
    pending["expectedTerm"] = json!(15);
    pending["memberGen"] = json!(7);
    pending["initiatedBy"] = json!("owner");
    pending["offline"] = json!(false);
    pending["expiresAt"] = json!(121000);
    pending["notBefore"] = json!(46000);
    assert_eq!(wait_for_cut(pending, true, 80000), 45000);
    assert_eq!(wait_for_cut(pending, false, 80000), 0);
    assert_eq!(continuing(&journal, &live, true)?, journal);
    live["memberGen"] = json!(8);
    live["pending"]["memberGen"] = json!(8);
    for explicit in [true, false] {
        assert_eq!(continuing(&journal, &live, explicit), Err(MOVED));
    }
    live["memberGen"] = json!(7);
    assert_eq!(continuing(&journal, &live, false), Err(MOVED));
    live["pending"]["memberGen"] = json!(7);
    live["pending"]["requestId"] = json!(id()?);
    assert!(continuing(&journal, &live, true).is_err());
    live["pending"] = Value::Null;
    for members in [7, 8] {
        live["memberGen"] = json!(members);
        assert!(continuing(&journal, &live, false).is_err());
        let renewed = continuing(&journal, &live, true)?;
        assert_eq!(renewed["operation"], journal["operation"]);
        assert_eq!(renewed["stage"], "sealing");
        assert_eq!(renewed["intent"]["digest"], intent["digest"]);
        assert_ne!(renewed["intent"]["requestId"], intent["requestId"]);
        assert!(string(&renewed["intent"], "generation") > generation.as_str());
        assert_eq!(renewed["intent"]["expectedTerm"], "16");
        assert_eq!(renewed["members"], members);
    }
    live["hub"]["generation"] = json!(id()?);
    assert!(continuing(&journal, &live, true).is_err());
    live["mode"] = json!("bucket");
    live["term"] = json!(17);
    live["bucket"] = json!({"generation":generation,"digest":intent["digest"]});
    assert!(committed(&journal, &live));
    live["bucket"]["generation"] = json!(id()?);
    assert!(!committed(&journal, &live));
    Ok(())
}
