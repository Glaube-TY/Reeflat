use super::super::sync::{B64, HubClient, Sequence, service_origin};
use super::*;
use ed25519_dalek::Signer;
mod conflicts;
mod crossing;
const CROSSING: &str = "bucket-crossing";
mod mobile_home;
pub(super) mod mode;
mod notice;
use mode::*;
#[derive(Clone)]
pub(super) struct ReplicaLease {
    pub(super) channel: Arc<sync::Channel>,
    revision: u64,
    binding: Value,
    welcome: Value,
    started: Instant,
}
const LEASE_WINDOW: Duration = Duration::from_secs(8);
const RENEW_AHEAD: Duration = Duration::from_secs(3);

impl ReplicaLease {
    pub(super) fn confirm(&self) -> Result<()> {
        require(
            self.channel.deadline > Instant::now()
                && !sync::renewal_due(&self.welcome, timestamp_ms())?,
            Error("hub_lease_expired"),
        )?;
        self.client().request(
            "/api/sync/capabilities",
            string(&self.welcome, "lease"),
            None,
        )?;
        Ok(())
    }
    fn refresh_in(&self, at: Instant, ms: i64) -> Duration {
        let bearer = serde_json::from_value::<Sequence>(self.welcome["leaseExpiresAtMs"].clone())
            .map(|expires| expires.0.saturating_sub(ms).saturating_sub(12000).max(0))
            .unwrap_or_default();
        LEASE_WINDOW
            .saturating_sub(at.saturating_duration_since(self.started))
            .min(
                self.channel
                    .deadline
                    .saturating_duration_since(at)
                    .saturating_sub(Duration::from_secs(2)),
            )
            .min(Duration::from_millis(bearer as u64))
            .saturating_sub(RENEW_AHEAD)
    }
    fn client(&self) -> HubClient {
        HubClient {
            channel: Some(self.channel.clone()),
            address: string(&self.binding, "address").into(),
            remote_address: string(&self.binding, "remoteAddress").into(),
            server_key: string(&self.binding, "serverKey").into(),
        }
    }
}
#[test]
fn admission_lease_refresh_preserves_all_expiry_boundaries() -> Result<()> {
    let start = Instant::now();
    let ms = timestamp_ms();
    let mut lease = ReplicaLease {
        channel: Arc::new(sync::Channel {
            fence: sync::HubFence::default(),
            key: Arc::new(sync::SyncKey::derive("lease-refresh-fixture", None)?),
            generation: id()?,
            term: 1,
            deadline: start + Duration::from_secs(45),
        }),
        revision: 0,
        binding: Value::Null,
        welcome: json!({"leaseExpiresAtMs":Sequence(ms + 120000)}),
        started: start,
    };
    assert_eq!(lease.refresh_in(start, ms), Duration::from_millis(5000));
    assert!(
        lease
            .refresh_in(start + Duration::from_secs(8), ms + 8000)
            .is_zero()
    );
    lease.welcome = json!({"leaseExpiresAtMs":Sequence(ms + 15800)});
    assert_eq!(lease.refresh_in(start, ms), Duration::from_millis(800));
    Arc::get_mut(&mut lease.channel).unwrap().deadline = start + Duration::from_secs(3);
    assert!(lease.refresh_in(start, ms).is_zero());
    Ok(())
}

const BINDING: &str = "sync-v1-binding";
const BUCKET: &str = "bucket-binding";
pub(super) fn browser_operation(name: &str) -> bool {
    matches!(
        name,
        "platform.sync.status.read"
            | "platform.sync.bucket.read"
            | "platform.sync.bucket.change"
            | "platform.sync.hosting.read"
            | "platform.sync.hosting.activate"
            | "platform.sync.conflicts.list"
            | "platform.sync.maintenance.read"
            | "platform.sync.maintenance.change"
            | "platform.local-api.remote-address.read"
            | "platform.local-api.remote-address.write"
            | "platform.settings.shared.read"
            | "platform.settings.shared.change"
    )
}
fn device_bytes(v: &Value) -> Result<Vec<u8>> {
    Ok(format!(
        "Reeflat synchronization device identity 1\n{}",
        canonical(v)?
    )
    .into_bytes())
}
impl Host {
    fn device_proof(&self, create: bool) -> Result<Value> {
        if create {
            self.root.prepare_sync_identity()?;
        } else {
            let s = self.root.inner.lock().unwrap();
            s.check()?;
            if !s.db[0]
                .prepare(
                    "SELECT 1 FROM local_device_identity WHERE signing_public_key IS NOT NULL",
                )?
                .exists([])?
            {
                return Ok(Value::Null);
            }
        }
        let key = self.root.signing_identity()?;
        let mut v = json!({"format":1,"kind":"device-identity","algorithm":"Ed25519","dataSpaceId":self.space,"deviceId":self.device,"publicKey":B64.encode(key.verifying_key().as_bytes()),"challengeId":self.context});
        v["signature"] = json!(B64.encode(key.sign(&device_bytes(&v)?).to_bytes()));
        Ok(v)
    }
    pub(super) fn synchronize(&self, ctx: &Context, name: &str, bytes: &[u8]) -> Result<Value> {
        require(
            bytes.len() <= 24000
                && (ctx.transport.is_empty()
                    || browser_operation(name)
                        && self.options.backend == "docker"
                        && ctx.transport == "http"
                        && ctx.browser_session
                        && ctx.view_client.is_some()
                        && ctx.session().is_none()
                        && (name != "platform.sync.status.read"
                            || !ctx.browser_desktop && !ctx.external_agent)),
            DENIED,
        )?;
        let v = argument(bytes)?;
        if ctx.browser_session && name == "platform.sync.conflicts.list" {
            require(
                !ctx.external_agent && !ctx.browser_desktop && shape(&v, "context", ""),
                DENIED,
            )?;
        }
        let op = name
            .trim_start_matches("platform.")
            .trim_start_matches("sync.");
        let read = op.ends_with(".read")
            || op.ends_with(".list")
            || op.ends_with(".members")
            || matches!(op, "conflicts.version" | "conflicts.outcome");
        require(read || !ctx.read_only, DENIED)?;
        let _guard = if op.starts_with("settings.shared.") {
            self.mutation.lock().unwrap()
        } else {
            self.extension_control.lock().unwrap()
        };
        ctx.check_current().map_err(|_| DENIED)?;
        if let Some(kind) = op.strip_prefix("settings.shared.") {
            let change = kind == "change";
            let key = string(&v, "key");
            require(
                !key.starts_with("agent-memory-")
                    && (ctx.transport.is_empty() || key == "mobile-home"),
                DENIED,
            )?;
            require(
                if change {
                    shape(&v, "key value requestId state", "resolution")
                } else {
                    shape(&v, "key defaultValue", "")
                },
                INVALID,
            )?;
            if key == "mobile-home" {
                if change {
                    self.mobile_layout(&v["value"], true)?;
                }
                if let Some(snapshot) = self.mobile_conflict(&v, change)? {
                    return Ok(snapshot);
                }
            }
            require(v["resolution"].is_null(), CONFLICT)?;
            let request = string(&v, "requestId");
            let result = self.platform_files()?.shared_setting(
                key,
                &v[if change { "value" } else { "defaultValue" }],
                change.then_some((request, string(&v, "state"))),
            )?;
            if key == "mobile-home" {
                self.mobile_layout(&result["value"], false)?;
            }
            return Ok(result);
        }
        require(v["context"] == self.context, CONFLICT)?;
        if let Some(action) = op.strip_prefix("bucket.") {
            require(!ctx.external_agent && ctx.session().is_none(), DENIED)?;
            return self.storage_operation(ctx, action, &v);
        }
        if !read
            && (op.starts_with("hosting.")
                || op.starts_with("authority.")
                || op.starts_with("connection.")
                || op.starts_with("maintenance."))
        {
            require(
                self.setting(CROSSING)?.is_none()
                    && self.setting(BUCKET)?.is_none()
                    && !legacy_relay(&self.root.inner.lock().unwrap())?,
                CONFLICT,
            )?;
        }
        if op.starts_with("hosting.") {
            require(!ctx.external_agent && ctx.session().is_none(), DENIED)?;
            if read {
                require(shape(&v, "context", ""), INVALID)?;
            } else if v.get("action").is_some() {
                if matches!(string(&v, "action"), "targets" | "switch") {
                    require(
                        shape(&v, "context action", "target generation offline"),
                        INVALID,
                    )?;
                    return self.handover(ctx, &v);
                }
                if v["action"] == "receiveHosting" {
                    require(
                        shape(&v, "context action password remoteAddress", ""),
                        INVALID,
                    )?;
                    let _guard = self.publishing.lock().unwrap();
                    return self.prepare_receiver(ctx, &v);
                }
                require(shape(&v, "context action", "password review"), INVALID)?;
                if v["action"] == "resume" {
                    require(shape(&v, "context action", ""), INVALID)?;
                    let _guard = self.publishing.lock().unwrap();
                    let binding = self.setting(BINDING)?.ok_or(MISSING)?;
                    require(
                        matches!(binding["role"].as_str(), Some("client" | "hub"))
                            && binding["revoked"] == true
                            && binding["paused"] == true,
                        CONFLICT,
                    )?;
                    if let Err(error) = self.resume_device(ctx, &binding) {
                        self.channel.lock().unwrap().take();
                        return Err(error);
                    }
                    if let Some(worker) = self.replication.lock().unwrap().as_ref() {
                        worker.thread().unpark();
                    }
                    return self.hosting_status();
                }
                let _guard = self.publishing.lock().unwrap();
                if v["action"] == "detach" {
                    return self.detach_changed_space();
                }
                return self.join_directory(ctx, &v);
            } else {
                require(
                    shape(&v, "context password remoteAddress", "currentPassword")
                        && v["password"].is_string()
                        && v["remoteAddress"].is_string(),
                    INVALID,
                )?;
                self.configure_sync(ctx, &v)?;
            }
            let mut status = self.hosting_status()?;
            status["progress"] = progress(&self.root.inner.lock().unwrap())?;
            return Ok(status);
        }
        if let Some(kind) = op.strip_prefix("conflicts.") {
            return self.conflicts(kind, &v);
        }
        if let Some(kind) = op.strip_prefix("maintenance.") {
            require(bytes.len() <= 16 << 10, INVALID)?;
            if matches!(string(&v, "action"), "export" | "import") {
                drop(_guard);
            }
            return self.maintenance(ctx, kind, &v);
        }
        match op {
            "identity.read" | "identity.prepare" => {
                require(shape(&v, "context", ""), INVALID)?;
                self.device_proof(!read)
            }
            "local-api.remote-address.read" | "local-api.remote-address.write" => {
                require(ctx.session().is_none() && !ctx.external_agent, DENIED)?;
                let s = self.root.inner.lock().unwrap();
                s.check()?;
                let scope = format!("device:{}", self.device);
                let tx = s.db[0].unchecked_transaction()?;
                let current:Option<String>=tx.query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='service-remote-address'",[&scope],|r|r.get(0)).optional()?;
                let current: String = serde_json::from_str(current.as_deref().unwrap_or("\"\""))?;
                if !current.is_empty() {
                    service_origin(&current)?;
                }
                if read {
                    return Ok(json!(current));
                }
                let next = v["address"].as_str().ok_or(INVALID)?;
                if !next.is_empty() {
                    service_origin(next)?;
                }
                if next != current {
                    require(v["expected"] == current, CONFLICT)?;
                    if next.is_empty() {
                        tx.execute("DELETE FROM app_settings WHERE scope=? AND setting_key='service-remote-address'",[&scope])?;
                    } else {
                        tx.execute("INSERT OR REPLACE INTO app_settings VALUES(?,'service-remote-address',?,?)",params![scope,canonical(&json!(next))?,now()])?;
                    }
                }
                tx.commit()?;
                Ok(json!(next))
            }
            "status.read" => {
                if ctx.browser_session {
                    require(shape(&v, "context", ""), INVALID)?;
                }
                let s = self.root.inner.lock().unwrap();
                s.check()?;
                let mut result = progress(&s)?;
                if v["diagnostics"] == true {
                    result["diagnostics"] = json!({"progress":result,"metrics":{}})
                }
                Ok(result)
            }
            _ => self.connection(ctx, op, &v),
        }
    }
    fn connection_status(&self) -> Result<Value> {
        let binding = self.setting(BINDING)?.unwrap_or(Value::Null);
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let p = progress(&s)?;
        let pending = number(&p, "pendingSend");
        let hub = binding["role"] == "hub";
        let paused = binding["paused"] == true;
        let state = if p["conflicts"] != 0 {
            "needs_attention"
        } else if binding.is_null() || paused {
            "saved_local"
        } else if pending != 0 {
            "pending_sync"
        } else if hub {
            "confirmed_hub"
        } else {
            "pending_sync"
        };
        let mut result = json!({"state":state,"role":binding["role"].as_str().unwrap_or("local"),"location":null,"pendingCount":pending,"activeRoute":"offline","paused":paused,"lastConfirmedAt":null,"address":string(&binding,"address"),"errorCode":"","canEnable":self.options.backend!="android","canToggle":self.options.backend!="android","hostEnabled":hub,"platform":self.options.backend,"spaceJoinPending":present(&s.path.join(accounts::JOURNAL))?});
        if binding.is_null() {
            result["canJoinEmptySpace"] = json!(empty(&s)?)
        } else {
            result["serverKey"] = binding["serverKey"].clone()
        }
        Ok(result)
    }
    fn connection(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        require(
            shape(
                v,
                "context",
                "diagnostics deviceId paused enabled address serverKey displayName generation planId sealPending",
            ) && v["diagnostics"] != true,
            INVALID,
        )?;
        let old = self.setting(BINDING)?;
        match op {
            "connection.read" => return self.connection_status(),
            "connection.pause" | "connection.check" => {
                let mut next = old.clone().ok_or(MISSING)?;
                require(next["role"] == "client", MISSING)?;
                require(next["revoked"] != true, Error("device_revoked"))?;
                if next["spaceChanged"] == true {
                    return self.connection_status();
                }
                if op == "connection.pause" {
                    next["paused"] = json!(v["paused"].as_bool().ok_or(INVALID)?);
                    self.save(BINDING, old.as_ref(), &next)?
                } else if next["paused"] != true {
                    self.synchronize_once(ctx)?;
                }
            }
            "authority.enable" => {
                require(self.options.backend != "android", DENIED)?;
                if let Some(b) = &old {
                    require(b["role"] == "hub", CONFLICT)?;
                    self.save(
                        "embedded-hub",
                        self.setting("embedded-hub")?.as_ref(),
                        &json!({"enabled":v["enabled"]!=false}),
                    )?
                } else if v["enabled"] != false {
                    self.initialize_hub()?;
                }
            }
            "connection.write"
            | "connection.join"
            | "devices.list"
            | "connection.rebind.preflight"
            | "connection.rebind" => {
                let rebind = "sync-rebind";
                let prior = self.setting(rebind)?;
                let mut next = if op == "connection.rebind" {
                    let plan = prior.as_ref().ok_or(CONFLICT)?;
                    require(
                        plan["planId"] == v["planId"] && number(plan, "expires") > now(),
                        CONFLICT,
                    )?;
                    plan["binding"].clone()
                } else if op == "devices.list" || !string(v, "deviceId").is_empty() {
                    let devices = self.sync_credentials(ctx, true)?;
                    let mut items = vec![];
                    let mut selected = None;
                    for item in array(&json!({"items":devices}), "items") {
                        let loc = &item["location"];
                        let available = is_id(string(loc, "identity"))
                            && valid_digest(string(loc, "serverKey"));
                        let mut row = json!({"id":item["id"],"displayName":item["displayName"],"platform":item["platform"],"lastSeenAt":item["lastSeenAt"],"available":available});
                        if !loc.is_null() {
                            row["address"] = loc["address"].clone();
                            row["serverKey"] = loc["serverKey"].clone();
                            row["remoteAddress"] = json!(string(item, "remoteAddress"))
                        }
                        if available && item["id"] == v["deviceId"] {
                            selected = Some(
                                json!({"deviceId":item["id"],"epoch":loc["identity"],"serverKey":loc["serverKey"],"address":loc["address"],"remoteAddress":row["remoteAddress"]}),
                            )
                        }
                        items.push(row)
                    }
                    if op == "devices.list" {
                        return Ok(json!(items));
                    }
                    selected.ok_or(MISSING)?
                } else if !string(v, "address").is_empty() {
                    json!({"address":string(v,"address").trim_end_matches('/'),"serverKey":string(v,"serverKey").to_ascii_lowercase()})
                } else {
                    old.clone().ok_or(MISSING)?
                };
                let account = self.sync_access().map_err(|_| DENIED)?;
                let join = op == "connection.join";
                if join {
                    let s = self.root.inner.lock().unwrap();
                    require(empty(&s)?, Error("space_not_empty"))?
                }
                let publish_baseline = op == "connection.write"
                    && self.options.backend == "windows"
                    && old.is_none()
                    && self.root.preflight_workbench_baseline()?;
                let already_bound = old.as_ref().is_some_and(|b| {
                    b["role"] == "client"
                        && b["epoch"] == next["epoch"]
                        && b["serverKey"] == next["serverKey"]
                });
                let welcome = self.probe(ctx, &next, join)?;
                require(
                    welcome["protocol"] == 2
                        && welcome["requiredFeatures"] == sync::required_features()
                        && is_id(string(&welcome, "epoch")),
                    Error("protocol_version"),
                )?;
                if join && welcome["spaceId"] != self.space {
                    return self.join_space(ctx, &welcome, &next);
                }
                require(
                    welcome["spaceId"] == self.space
                        && (next["epoch"].is_null() || welcome["epoch"] == next["epoch"]),
                    CONFLICT,
                )?;
                next["epoch"] = welcome["epoch"].clone();
                next["memberGeneration"] = welcome["maintenance"]["memberGeneration"].clone();
                next["accountId"] = json!(account.account_id);
                next["role"] = json!("client");
                if op == "connection.rebind.preflight"
                    || op != "connection.rebind"
                        && old.as_ref().is_some_and(|b| {
                            b["epoch"] != next["epoch"] || b["serverKey"] != next["serverKey"]
                        })
                {
                    let plan = json!({"planId":id()?,"binding":next,"expires":now()+600});
                    self.save(rebind, prior.as_ref(), &plan)?;
                    return Ok(
                        json!({"planId":plan["planId"],"address":next["address"],"serverKey":next["serverKey"]}),
                    );
                }
                ctx.check_current().map_err(|_| DENIED)?;
                let previous = if already_bound {
                    self.setting(BINDING)?
                } else {
                    old
                };
                if publish_baseline {
                    require(
                        welcome["latestSeq"] == "0"
                            && welcome["floorSeq"] == "0"
                            && welcome["maintenance"]["stage"] == "active",
                        CONFLICT,
                    )?;
                    next["publishBaseline"] = json!(true);
                } else if previous
                    .as_ref()
                    .is_some_and(|b| b["publishBaseline"] == true)
                {
                    require(already_bound, CONFLICT)?;
                    next["publishBaseline"] = json!(true);
                }
                self.save(BINDING, previous.as_ref(), &next)?;
                if !join && !already_bound {
                    let revision = self.hub_revision.load(Ordering::Acquire);
                    let channel = self.channel.lock().unwrap().clone().ok_or(DENIED)?;
                    HubClient {
                        channel: Some(channel.clone()),
                        server_key: string(&next, "serverKey").into(),
                        address: string(&next, "address").into(),
                        remote_address: string(&next, "remoteAddress").into(),
                    }
                    .accept_welcome(
                        &self.root,
                        string(&next, "epoch"),
                        &welcome,
                        &Value::Null,
                        &|| {
                            require(
                                !ctx.cancelled()
                                    && !self.closed.load(Ordering::Acquire)
                                    && account.permits(channel.fence)
                                    && channel.deadline > Instant::now()
                                    && self.hub_revision.load(Ordering::Acquire) == revision,
                                CONFLICT,
                            )
                        },
                    )?;
                }
            }
            "devices.members" | "devices.approve" | "devices.revoke" | "devices.rename" => {
                return self.members(op, v, old.as_ref().ok_or(MISSING)?);
            }
            _ => return Err(INVALID),
        }
        self.connection_status()
    }
    pub(super) fn probe(&self, ctx: &Context, b: &Value, join: bool) -> Result<Value> {
        let client = HubClient {
            channel: self.channel.lock().unwrap().clone(),
            server_key: string(b, "serverKey").into(),
            address: string(b, "address").into(),
            remote_address: string(b, "remoteAddress").into(),
        };
        sync::hub_origin(&client.address)?;
        require(valid_digest(&client.server_key), INVALID)?;
        let credential =
            self.sync_proof(ctx, false, !join && is_id(string(b, "memberGeneration")))?;
        let probe = self.root.signed_channel_probe(
            &client.server_key,
            b["epoch"].as_str(),
            string(&credential, "token"),
            (!join).then(|| json!({"platform":1,"content":1})),
            client.channel.as_deref(),
        )?;
        if join {
            return client.request("/api/sync/space-join", "", Some(&encode(&probe)?));
        }
        let bound = self.setting(BINDING)?.is_some_and(|current| {
            current["role"] == "client"
                && current["epoch"] == b["epoch"]
                && current["serverKey"] == b["serverKey"]
        });
        let access = self.sync_access().map_err(|_| DENIED)?;
        let revision = self.hub_revision.load(Ordering::Acquire);
        client.handshake(&self.root, &probe, bound, || {
            require(
                !ctx.cancelled()
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && !self.closed.load(Ordering::Acquire)
                    && client.channel.as_ref().is_some_and(|channel| {
                        access.permits(channel.fence) && channel.deadline > Instant::now()
                    }),
                Error("hub_lease_expired"),
            )
        })
    }
    fn join_space(&self, ctx: &Context, w: &Value, b: &Value) -> Result<Value> {
        let target = string(w, "spaceId");
        require(is_id(target), INVALID)?;
        let mut binding = b.clone();
        binding["epoch"] = w["epoch"].clone();
        binding["memberGeneration"] = w["maintenance"]["memberGeneration"].clone();
        binding["role"] = json!("client");
        binding["accountId"] = json!(self.sync_access().map_err(|_| DENIED)?.account_id);
        self.adopt_empty(ctx, target, binding)?;
        self.connection_status()
    }
    fn members(&self, op: &str, v: &Value, b: &Value) -> Result<Value> {
        require(b["role"] == "hub", DENIED)?;
        let scope = format!("sync-v1-members:{}", string(b, "epoch"));
        if op == "devices.revoke" {
            let device = string(v, "deviceId");
            require(device != self.device, DENIED)?;
            self.root.revoke_member(string(b, "epoch"), device)?;
        }
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        let db = s.db[0].transaction()?;
        let mut members = Vec::new();
        let list = op == "devices.members";
        let after = string(v, "after");
        let device = string(v, "deviceId");
        require(
            if list {
                after.is_empty() || is_id(after)
            } else {
                is_id(device)
            },
            INVALID,
        )?;
        let mut query = db.prepare(if list {
            "SELECT setting_key,value_json FROM app_settings WHERE scope=? AND setting_key>? AND (json_extract(value_json,'$.revoked') OR coalesce(json_extract(value_json,'$.retired'),0))=? ORDER BY setting_key LIMIT 32"
        } else {
            "SELECT setting_key,value_json FROM app_settings WHERE scope=? AND setting_key=? AND ?"
        })?;
        for pair in query.query_map(
            params![
                scope,
                if list { after } else { device },
                !list || v["revoked"] == true
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )? {
            let (device, raw) = pair?;
            let mut m: Value = serde_json::from_str(&raw)?;
            if op == "devices.approve" {
                require(m["revoked"] == false, Error("device_revoked"))?;
                require(m["retired"] != true, Error("device_retired"))?;
                require(m["generation"] == v["generation"], CONFLICT)?;
            }
            if op == "devices.rename" {
                require(
                    v["displayName"]
                        .as_str()
                        .is_some_and(|n| n.chars().count() <= 64 && !n.contains(char::is_control)),
                    INVALID,
                )?;
                m["displayName"] = v["displayName"].clone();
                db.execute(
                    "UPDATE app_settings SET value_json=? WHERE scope=? AND setting_key=?",
                    params![canonical(&m)?, scope, device],
                )?;
            }
            let name = string(&m, "displayName");
            let mut item = json!({"id":device,"displayName":if name.is_empty(){device.as_str()}else{name},"name":name,"current":device==self.device,"status":if m["revoked"]==true{"revoked"}else if m["retired"]==true{"retired"}else{"approved"}});
            if m["revoked"] == true {
                item["generation"] = m["generation"].clone()
            }
            members.push(item);
        }
        drop(query);
        require(list || !members.is_empty(), MISSING)?;
        db.commit()?;
        Ok(Value::Array(members))
    }
}
pub(super) fn timestamp_ms() -> i64 {
    elapsed().as_millis() as i64
}
impl Host {
    pub fn startup_snapshot(&self) -> sync::StartupSnapshot {
        let mut gate = self.startup.lock().unwrap();
        gate.tick(timestamp_ms());
        gate.state.clone()
    }
    pub fn startup_action(
        self: &Arc<Self>,
        instance: &str,
        space: &str,
        attempt: &str,
        action: &str,
    ) -> Result<sync::StartupSnapshot> {
        require(!self.closed.load(Ordering::Acquire), DENIED)?;
        let mut gate = self.startup.lock().unwrap();
        let ms = timestamp_ms();
        gate.tick(ms);
        gate.action(instance, space, attempt, action, ms)?;
        if action == "local" {
            gate.finish(ms, true, false)?;
            self.start_replication_worker()?;
        }
        Ok(gate.state.clone())
    }
    pub fn startup_sync(
        &self,
        ctx: &Context,
        work: impl FnOnce(&Self, &str) -> Result<()>,
    ) -> Result<sync::StartupSnapshot> {
        let configured = self.root.inner.lock().unwrap().publication_configured;
        let binding = if configured {
            self.setting(BINDING)?.unwrap_or_default()
        } else {
            Value::Null
        };
        let client = binding["role"] == "client" && binding["paused"] != true;
        let required = client && empty(&self.root.inner.lock().unwrap())?;
        let attempt = {
            let mut gate = self.startup.lock().unwrap();
            require(
                matches!(gate.state.stage.as_str(), "" | "resuming"),
                CONFLICT,
            )?;
            gate.begin(required, timestamp_ms());
            gate.state.attempt.clone()
        };
        let deferred_mobile =
            self.options.backend == "android" && !required && client && self.sync_access().is_ok();
        let result = if deferred_mobile {
            Ok(())
        } else if !required && (!client || self.sync_access().is_err()) {
            if client { Err(DENIED) } else { Ok(()) }
        } else {
            std::thread::scope(|scope| {
                let (stop, rx) = std::sync::mpsc::channel::<()>();
                scope.spawn(move || {
                    while rx.recv_timeout(Duration::from_millis(250))
                        == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    {
                        let mut guard = self.startup.lock().unwrap();
                        guard.tick(timestamp_ms());
                        if guard.state.stage == "failed" {
                            break;
                        }
                    }
                });
                let outcome = if self.root.offline() || self.options.force_safe {
                    if required { Err(UNAVAILABLE) } else { Ok(()) }
                } else if self.sync_access().is_err() {
                    Err(DENIED)
                } else {
                    work(self, &attempt)
                };
                drop(stop);
                outcome
            })
        };
        self.root.gate.drain(ctx)?;
        let decision = (|| {
            let mut gate = self.startup.lock().unwrap();
            require(
                !self.closed.load(Ordering::Acquire) && gate.state.attempt == attempt,
                CONFLICT,
            )?;
            if gate.state.stage == "failed" {
                return Err(UNAVAILABLE);
            }
            let deferred = !required && (result.is_err() || deferred_mobile);
            if deferred {
                gate.state.upstream = "deferred".into()
            }
            if let Err(e) = result {
                gate.state.error_category = e.0.into()
            }
            let verified = result.is_ok()
                && !deferred_mobile
                && !gate.cancelled()
                && (!required || matches!(gate.state.stage.as_str(), "verify" | "publish"));
            let ready = gate.finish(timestamp_ms(), true, verified);
            if self.options.backend == "android" {
                gate.state.actions.retain(|a| a != "choose")
            }
            if deferred {
                gate.state.upstream = match result {
                    Err(DENIED) => "auth",
                    Err(
                        UNAVAILABLE
                        | Error("peer_unreachable")
                        | Error("hub_lease_expired")
                        | Error("hub_space_changed"),
                    ) => "offline",
                    _ => "deferred",
                }
                .into();
            }
            ready?;
            Ok(gate.state.clone())
        })();
        self.root.gate.release();
        decision
    }
    pub fn startup_progress(
        &self,
        attempt: &str,
        stage: &str,
        received: u64,
        applied: u64,
    ) -> Result<()> {
        let mut gate = self.startup.lock().unwrap();
        require(
            gate.state.attempt == attempt
                && !gate.cancelled()
                && !self.closed.load(Ordering::Acquire),
            CONFLICT,
        )?;
        if gate.state.stage == "probe" {
            require(stage == "sync", CONFLICT)?;
            gate.claim(timestamp_ms())?
        }
        gate.advance(stage, received, applied, timestamp_ms())
    }
}
impl Host {
    pub(super) fn synchronize_once(&self, ctx: &Context) -> Result<()> {
        self.sync_round(ctx, false)
    }
    fn sync_round(&self, ctx: &Context, exhausted: bool) -> Result<()> {
        if self.setting(BINDING)?.is_some_and(|b| b["revoked"] == true) {
            return Err(Error("device_revoked"));
        }
        let _guard = self.publishing.lock().unwrap();
        let outcome = self.sync_current(ctx, exhausted);
        if outcome == Err(Error("hub_selection_changed"))
            && let Some(binding) = self.setting(BINDING)?
            && binding["paused"] != true
            && binding["role"] == "client"
            && self.setting(CROSSING)?.is_none()
            && let Ok(live) = self.cloud_mode(ctx)
            && live["pending"].is_null()
            && live["mode"] == "bucket"
            && live["accountId"] == binding["accountId"]
        {
            let mut paused = binding.clone();
            paused["paused"] = json!(true);
            paused["reason"] = json!("sync_mode_changed");
            self.save(BINDING, Some(&binding), &paused)?;
            self.stop_mode_hub();
            return Ok(());
        }
        if outcome.is_err() && outcome != Err(Error("local_history_pending")) {
            self.replica_lease.lock().unwrap().take();
        }
        if outcome == Err(Error("hub_space_changed")) {
            self.channel.lock().unwrap().take();
            if let Some(binding) = self.setting(BINDING)?
                && binding["role"] == "client"
            {
                let mut paused = binding.clone();
                paused["spaceChanged"] = json!(true);
                paused["paused"] = json!(true);
                self.save(BINDING, Some(&binding), &paused)?;
                return Ok(());
            }
        }
        if outcome == Err(Error("device_revoked"))
            && let Some(binding) = self.setting(BINDING)?
        {
            self.stop_revoked(&binding)?;
        }
        outcome
    }
    fn synchronize_active(&self, ctx: &Context) -> Result<()> {
        self.sync_current(ctx, false)
    }
    fn sync_current(&self, ctx: &Context, exhausted: bool) -> Result<()> {
        require(self.setting(CROSSING)?.is_none(), UNAVAILABLE)?;
        require(
            !self.closed.load(Ordering::Acquire)
                && !self.options.force_safe
                && !self.root.offline(),
            UNAVAILABLE,
        )?;
        if let Some(binding) = self.setting(BUCKET)? {
            require(binding["revoked"] != true, Error("device_revoked"))?;
            if binding["reason"] == notice::CHECKING {
                return self.verify_return(ctx, &binding, exhausted);
            }
            require(binding["paused"] != true, UNAVAILABLE)?;
            let account = self.bucket_account()?;
            if let Err(error) = self.root.synchronize_bucket(&account) {
                if error == sync::bucket::MIGRATING {
                    return self.verify_return(ctx, &binding, false);
                }
                if error == Error("device_revoked")
                    && self.setting(BUCKET)?.as_ref() == Some(&binding)
                {
                    let mut revoked = binding.clone();
                    revoked["paused"] = json!(true);
                    revoked["revoked"] = json!(true);
                    revoked["reason"] = json!(error.0);
                    self.save(BUCKET, Some(&binding), &revoked)?;
                }
                return Err(error);
            }
            self.offer_cache(ctx, &binding);
            return Ok(());
        }
        let binding = self.setting(BINDING)?.unwrap_or_default();
        if binding["role"] == "receiver" {
            return self.refresh_receiver(ctx, &binding);
        }
        require(binding["paused"] != true, UNAVAILABLE)?;
        let lease = self
            .current_lease(&binding)
            .filter(|_| binding["role"] == "client" && binding["publishBaseline"] != true);
        if lease
            .as_ref()
            .is_some_and(|prior| !prior.refresh_in(Instant::now(), timestamp_ms()).is_zero())
        {
            return self.sync_selected_client(ctx, &binding, false, None, lease);
        }
        require(binding.is_object(), UNAVAILABLE)?;
        let state = self.hub_request(ctx, "hub/selection", None)?;
        if matches!(self.options.backend.as_str(), "windows" | "docker")
            && !self.coordinate_hub(ctx, &binding, &state)?.is_null()
        {
            return Ok(());
        }
        if binding["role"] == "hub" {
            self.publish_selected_directory(ctx, &binding, Some(&state))?;
            return self.flush_hosted(&binding);
        }
        self.sync_selected_client(ctx, &binding, false, Some(&state), lease)
    }
    pub(super) fn flush_hosted(&self, binding: &Value) -> Result<()> {
        let server = self.authority()?.ok_or(UNAVAILABLE)?;
        let epoch = string(binding, "epoch");
        let (generation, lease) = server.local_publication(timestamp_ms())?;
        if let Some(request) = self.root.mobile_baseline(epoch)? {
            self.root.enqueue_file(epoch, &generation, &request)?;
        }
        let account = self.sync_access().map_err(|_| DENIED)?;
        let revision = self.hub_revision.load(Ordering::Acquire);
        let channel = self.channel.lock().unwrap().clone();
        server.consume_ready(
            self.streaming
                .load(Ordering::Acquire)
                .then_some(&self.window_queue),
            &lease,
            &|| {
                require(
                    account.current()
                        && !self.closed.load(Ordering::Acquire)
                        && self.hub_revision.load(Ordering::Acquire) == revision
                        && channel.as_ref().is_none_or(|channel| {
                            account.permits(channel.fence) && channel.deadline > Instant::now()
                        }),
                    DENIED,
                )
            },
            timestamp_ms(),
        )?;
        Ok(())
    }
    fn current_lease(&self, binding: &Value) -> Option<ReplicaLease> {
        let lease = self.replica_lease.lock().unwrap().clone()?;
        let current = self.channel.lock().unwrap().clone()?;
        (lease.binding == *binding
            && lease.revision == self.hub_revision.load(Ordering::Acquire)
            && lease.started.elapsed() < LEASE_WINDOW
            && Arc::ptr_eq(&current, &lease.channel)
            && current.deadline > Instant::now() + Duration::from_secs(2)
            && !sync::renewal_due(&lease.welcome, timestamp_ms()).unwrap_or(true))
        .then_some(lease)
    }
    fn transfer_objects(&self) -> Result<bool> {
        let binding = self.setting(BINDING)?.ok_or(UNAVAILABLE)?;
        let access = self.sync_access().map_err(|_| DENIED)?;
        require(
            binding["accountId"] == access.account_id
                && binding["paused"] != true
                && binding["revoked"] != true,
            DENIED,
        )?;
        if binding["role"] == "hub" {
            return sync::WindowQueue::verify_local(
                &self.window_queue,
                &self.root,
                string(&binding, "epoch"),
                || {
                    require(
                        !self.closed.load(Ordering::Acquire)
                            && self.replication_mounted()
                            && access.current()
                            && self.setting(BINDING)?.as_ref() == Some(&binding),
                        DENIED,
                    )
                },
            );
        }
        let lease = self.current_lease(&binding).ok_or(UNAVAILABLE)?;
        let revision = self.hub_revision.load(Ordering::Acquire);
        let active = || {
            require(
                !self.closed.load(Ordering::Acquire)
                    && self.replication_mounted()
                    && access.permits(lease.channel.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && self.setting(BINDING)?.as_ref() == Some(&binding)
                    && self
                        .current_lease(&binding)
                        .is_some_and(|v| Arc::ptr_eq(&v.channel, &lease.channel)),
                DENIED,
            )
        };
        active()?;
        let result = lease.client().transfer_windows(
            &self.root,
            string(&binding, "epoch"),
            &lease.welcome,
            &self.window_queue,
            &active,
        );
        if result == Err(Error("device_revoked")) {
            self.stop_revoked(&binding)?;
        }
        result
    }
    fn stop_revoked(&self, binding: &Value) -> Result<()> {
        let mut paused = binding.clone();
        paused["paused"] = json!(true);
        paused["revoked"] = json!(true);
        self.save(BINDING, Some(binding), &paused)?;
        self.channel.lock().unwrap().take();
        self.replica_lease.lock().unwrap().take();
        *self.window_queue.lock().unwrap() = sync::WindowQueue::default();
        Ok(())
    }
    fn observe_publication(&self) -> Result<bool> {
        let binding = self.setting(BINDING)?.ok_or(UNAVAILABLE)?;
        let lease = self.current_lease(&binding).ok_or(UNAVAILABLE)?;
        let epoch = string(&binding, "epoch");
        let after = self.root.fetch_after(epoch)?;
        let wait = LEASE_WINDOW
            .saturating_sub(lease.started.elapsed())
            .as_millis()
            .clamp(1, 1200);
        let reply = lease.client().request(
            &format!("/api/sync/events?afterSeq={after}&waitMs={wait}"),
            string(&lease.welcome, "lease"),
            None,
        );
        if !self.current_lease(&binding).is_some_and(|active| {
            active.started == lease.started && Arc::ptr_eq(&active.channel, &lease.channel)
        }) {
            return Ok(false);
        }
        if reply == Err(Error("device_revoked")) {
            self.stop_revoked(&binding)?;
        }
        let reply = reply?;
        require(reply["epoch"] == epoch, DENIED)?;
        let latest: Sequence = serde_json::from_value(reply["latestSeq"].clone())?;
        Ok(latest.0 > after)
    }
    fn renew_replica(
        &self,
        ctx: &Context,
        prior: &ReplicaLease,
        selected: &Value,
        access: &SyncAccess,
    ) -> Result<Option<ReplicaLease>> {
        let binding = &prior.binding;
        let Some(channel) =
            self.renewal_channel(ctx, &selected["active"], binding, &prior.channel)?
        else {
            return Ok(None);
        };
        let credential = self.sync_proof(ctx, false, true)?;
        let revision = self.session_revision()?;
        let mut client = prior.client();
        client.channel = Some(channel.clone());
        let epoch = string(binding, "epoch");
        let probe = self.root.signed_channel_probe(
            &client.server_key,
            Some(epoch),
            string(&credential, "token"),
            Some(json!({"platform":1,"content":1})),
            Some(&channel),
        )?;
        let started = Instant::now();

        let current = || -> Result<()> {
            require(
                !self.closed.load(Ordering::Acquire)
                    && prior.revision == self.hub_revision.load(Ordering::Acquire)
                    && access.permits(channel.fence)
                    && self.session_revision()? == revision
                    && self.setting(BINDING)?.as_ref() == Some(binding)
                    && self
                        .replica_lease
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|active| {
                            active.started == prior.started
                                && Arc::ptr_eq(&active.channel, &prior.channel)
                        }),
                CONFLICT,
            )
        };
        let response = client.handshake(&self.root, &probe, false, current);
        current()?;
        let welcome = response?;
        require(
            welcome["maintenance"]["memberGeneration"]
                == prior.welcome["maintenance"]["memberGeneration"]
                && welcome["hubDevice"] == prior.welcome["hubDevice"]
                && welcome["hubSigningKey"] == prior.welcome["hubSigningKey"]
                && !sync::renewal_due(&welcome, timestamp_ms())?,
            CONFLICT,
        )?;
        client.accept_welcome(&self.root, epoch, &welcome, &probe["position"], &|| {
            require(
                !ctx.cancelled()
                    && !self.closed.load(Ordering::Acquire)
                    && access.permits(channel.fence)
                    && channel.deadline > Instant::now()
                    && prior.revision == self.hub_revision.load(Ordering::Acquire),
                CONFLICT,
            )
        })?;
        current()?;
        let next = ReplicaLease {
            revision: prior.revision,
            channel,
            binding: binding.clone(),
            welcome,
            started,
        };
        let mut active = self.channel.lock().unwrap();
        let mut slot = self.replica_lease.lock().unwrap();
        require(
            access.permits(next.channel.fence)
                && active
                    .as_ref()
                    .is_some_and(|value| Arc::ptr_eq(value, &prior.channel))
                && slot
                    .as_ref()
                    .is_some_and(|value| value.started == prior.started)
                && !next.refresh_in(Instant::now(), timestamp_ms()).is_zero(),
            CONFLICT,
        )?;
        *active = Some(next.channel.clone());
        *slot = Some(next.clone());
        Ok(Some(next))
    }
    pub(super) fn sync_client(
        &self,
        ctx: &Context,
        binding: &Value,
        pull_only: bool,
    ) -> Result<()> {
        let cached = self
            .current_lease(binding)
            .filter(|_| !pull_only && binding["publishBaseline"] != true);
        self.sync_selected_client(ctx, binding, pull_only, None, cached)
    }
    pub(super) fn sync_selected_client(
        &self,
        ctx: &Context,
        binding: &Value,
        pull_only: bool,
        selected: Option<&Value>,
        cached: Option<ReplicaLease>,
    ) -> Result<()> {
        require(
            binding["role"] == "client" && binding["paused"] != true,
            UNAVAILABLE,
        )?;
        let account = self.sync_access().map_err(|_| DENIED)?;
        require(binding["accountId"] == account.account_id, DENIED)?;
        let ready = match (cached, selected) {
            (Some(lease), Some(state)) => self.renew_replica(ctx, &lease, state, &account)?,
            (lease, _) => lease,
        };
        let (binding, welcome) = if let Some(lease) = ready {
            (lease.binding, lease.welcome)
        } else {
            let binding = self.resolve_selected_directory(ctx, binding, selected)?;
            let welcome = self.probe(ctx, &binding, false)?;
            if !pull_only && let Some(channel) = self.channel.lock().unwrap().clone() {
                *self.replica_lease.lock().unwrap() = Some(ReplicaLease {
                    revision: self.hub_revision.load(Ordering::Acquire),
                    channel,
                    binding: binding.clone(),
                    welcome: welcome.clone(),
                    started: Instant::now(),
                });
            }
            (binding, welcome)
        };
        let current = self.setting(BINDING)?.ok_or(DENIED)?;
        require(
            current["epoch"] == binding["epoch"]
                && current["generation"] == binding["generation"]
                && current["deviceId"] == binding["deviceId"]
                && current["serverKey"] == binding["serverKey"]
                && current["accountId"] == binding["accountId"]
                && current["paused"] != true,
            CONFLICT,
        )?;
        let mut binding = current;
        if binding["publishBaseline"] == true
            && !self.root.stage_workbench_baseline(&binding, &welcome)?
        {
            let previous = binding.clone();
            binding
                .as_object_mut()
                .ok_or(BAD)?
                .remove("publishBaseline");
            self.save(BINDING, Some(&previous), &binding)?;
        }
        let revision = self.hub_revision.load(Ordering::Acquire);
        require(self.setting(BINDING)?.as_ref() == Some(&binding), CONFLICT)?;
        let channel = self.channel.lock().unwrap().clone().ok_or(DENIED)?;
        let client = HubClient {
            channel: Some(channel.clone()),
            address: string(&binding, "address").into(),
            remote_address: string(&binding, "remoteAddress").into(),
            server_key: string(&binding, "serverKey").into(),
        };
        client.replicate(
            &self.root,
            &welcome,
            string(&binding, "epoch"),
            pull_only,
            (!pull_only && self.streaming.load(Ordering::Acquire)).then_some(&self.window_queue),
            || {
                ctx.check_current().is_ok()
                    && !self.closed.load(Ordering::Acquire)
                    && account.permits(channel.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && channel.deadline > Instant::now()
                    && self.channel.try_lock().is_ok_and(|active| {
                        active
                            .as_ref()
                            .is_some_and(|item| Arc::ptr_eq(item, &channel))
                    })
            },
        )
    }
    pub fn start_local(&self) -> Option<sync::StartupSnapshot> {
        if self.root.inner.lock().unwrap().publication_configured {
            return None;
        }
        let mut gate = self.startup.lock().unwrap();
        gate.state.stage = "ready".into();
        gate.state.progress = 100;
        gate.state.upstream = "local".into();
        gate.state.actions = vec!["restart".into(), "safe".into(), "close".into()];
        self.replication_started.store(true, Ordering::Release);
        Some(gate.state.clone())
    }
    pub fn start_replication(self: &Arc<Self>) -> Result<sync::StartupSnapshot> {
        if let Some(snapshot) = self.start_local() {
            return Ok(snapshot);
        }
        let ctx = Context::default();
        let snapshot = self.startup_sync(&ctx, |service, attempt| {
            service.startup_progress(attempt, "sync", 0, 0)?;
            service.synchronize_once(&ctx)?;
            service.startup_progress(attempt, "verify", 0, 0)
        })?;
        if snapshot.stage == "ready" {
            self.start_replication_worker()?;
            if self.options.backend == "android"
                && snapshot.upstream == "deferred"
                && let Some(worker) = self.replication.lock().unwrap().as_ref()
            {
                worker.thread().unpark();
            }
        }
        Ok(snapshot)
    }
    pub fn replication_mounted(&self) -> bool {
        self.mounted.load(Ordering::Acquire)
    }
    pub fn on_listener_change(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.listener_changed.lock().unwrap() = Some(wake);
    }
    pub(super) fn listener_changed(&self) {
        if let Some(wake) = self.listener_changed.lock().unwrap().clone() {
            wake()
        }
    }
    fn eligible(&self) -> Result<bool> {
        if self.options.force_safe
            || self.closed.load(Ordering::Acquire)
            || self.root.offline()
            || self.setting(CROSSING)?.is_some()
            || !self.root.inner.lock().unwrap().publication_configured
        {
            return Ok(false);
        }
        let Ok(access) = self.sync_access() else {
            return Ok(false);
        };
        let role = match self.setting(BUCKET)? {
            Some(bucket) => bucket,
            None => self.setting(BINDING)?.unwrap_or_default(),
        };
        Ok(
            (matches!(role["role"].as_str(), Some("receiver" | "hub" | "client"))
                || role["phase"] == "ready")
                && (role["paused"] != true
                    || role["role"] == "bucket" && role["reason"] == notice::CHECKING)
                && role["revoked"] != true
                && role["accountId"]
                    .as_str()
                    .is_none_or(|id| id == access.account_id),
        )
    }
    fn start_replication_worker(self: &Arc<Self>) -> Result<()> {
        self.replication_started.store(true, Ordering::Release);
        self.reconcile_replication()
    }
    pub(super) fn reconcile_replication(self: &Arc<Self>) -> Result<()> {
        if !self.replication_started.load(Ordering::Acquire)
            || (!self.replication_mounted()
                && !self.root.inner.lock().unwrap().publication_configured)
        {
            return Ok(());
        }
        let mut slot = self.replication.lock().unwrap();
        let want = self.eligible()?;
        if want == self.replication_mounted() {
            return Ok(());
        }
        if !want {
            self.lan.clear();
            self.mounted.store(false, Ordering::Release);
            self.sync_contact.store(false, Ordering::Release);
            self.streaming.store(false, Ordering::Release);
            let worker = slot.take();
            drop(slot);
            self.listener_changed();
            self.signal_sync_revision();
            if let Some(worker) = worker {
                worker.thread().unpark();
                if worker.thread().id() != std::thread::current().id() {
                    let _ = worker.join();
                }
            }
            let slot = self.replication.lock().unwrap();
            if slot.is_none() {
                *self.window_queue.lock().unwrap() = sync::WindowQueue::default();
                self.replica_lease.lock().unwrap().take();
                self.channel.lock().unwrap().take();
                self.transfer_grant.lock().unwrap().take();
            }
            return Ok(());
        }
        let owner = Arc::downgrade(self);
        *slot = Some(
            std::thread::Builder::new()
                .name("workspace-sync".into())
                .spawn(move || {
                    let main = std::thread::current();
                    let watcher = owner.clone();
                    let stop = Arc::new(AtomicBool::new(false));
                    let stopped = stop.clone();
                    let transfer_owner = owner.clone();
                    let transfer_stop = stop.clone();
                    let foreground = main.clone();
                    let transfer = std::thread::Builder::new()
                        .name("workspace-objects".into())
                        .spawn(move || {
                            while !transfer_stop.load(Ordering::Acquire) {
                                let Some(service) = transfer_owner.upgrade() else {
                                    break;
                                };
                                let queued = service.window_queue.lock().unwrap().pending();
                                if queued {
                                    match service.transfer_objects() {
                                        Ok(true) => continue,
                                        Ok(false) => foreground.unpark(),
                                        Err(_) => {
                                            foreground.unpark();
                                            std::thread::park_timeout(Duration::from_millis(150));
                                        }
                                    }
                                }
                                drop(service);
                                std::thread::park_timeout(Duration::from_millis(500));
                            }
                        });
                    if transfer.is_ok()
                        && let Some(service) = owner.upgrade()
                    {
                        service.streaming.store(true, Ordering::Release);
                    }
                    let observer = std::thread::Builder::new()
                        .name("workspace-watermark".into())
                        .spawn(move || {
                            while !stopped.load(Ordering::Acquire) {
                                let Some(service) = watcher.upgrade() else {
                                    break;
                                };
                                if service.closed.load(Ordering::Acquire) {
                                    break;
                                }
                                let ready = service.replication_mounted()
                                    && service.eligible().unwrap_or(false)
                                    && service.replica_lease.lock().unwrap().is_some();
                                let wait = if ready {
                                    match service.observe_publication() {
                                        Ok(true) => {
                                            main.unpark();
                                            50
                                        }
                                        Ok(false) => 0,
                                        Err(_) => {
                                            main.unpark();
                                            500
                                        }
                                    }
                                } else {
                                    500
                                };
                                drop(service);
                                if wait > 0 {
                                    std::thread::park_timeout(Duration::from_millis(wait));
                                }
                            }
                        });
                    let mut delay = Duration::from_millis(50);
                    let mut failures = 0;
                    let mut checks = 0;
                    let mut check_after = Instant::now();
                    loop {
                        std::thread::park_timeout(delay);
                        let Some(host) = owner.upgrade() else { break };
                        if host.closed.load(Ordering::Acquire)
                            || !host.replication_mounted()
                            || host
                                .replication
                                .lock()
                                .unwrap()
                                .as_ref()
                                .is_none_or(|worker| {
                                    worker.thread().id() != std::thread::current().id()
                                })
                        {
                            break;
                        }
                        delay = Duration::from_secs(6);
                        let tick = Instant::now();
            let remaining=host.replica_lease.lock().unwrap().as_ref().map_or(Duration::ZERO, |lease| LEASE_WINDOW.saturating_sub(lease.started.elapsed()));
                        if checks != 0 && tick < check_after {
                            delay = check_after.saturating_duration_since(tick);
                            continue;
                        }
                        let attempt = host
                            .eligible()
                            .unwrap_or(false)
                            .then(|| host.sync_round(&Context::default(), checks >= 24));
                        if matches!(attempt, Some(Err(error)) if error != Error("local_history_pending") && error != Error("device_revoked")) {
                    delay = delay.min(Duration::from_millis(250 << failures));
                    failures = (failures + 1).min(5);
                } else {
                    failures = 0;
                }
                        if attempt == Some(Err(sync::bucket::MIGRATING)) {
                            checks += 1;
                            check_after = Instant::now() + delay;
                        } else {
                            checks = 0;
                        }
                if attempt == Some(Err(Error("local_history_pending"))) {
                            delay = Duration::from_millis(5);
                        } else if attempt == Some(Ok(()))
                            && let Ok(Some(binding)) = host.setting(BINDING)
                            && host
                                .root
                                .replication_pending(string(&binding, "epoch"))
                                .unwrap_or(false)
                        {
                            delay = if host.window_queue.lock().unwrap().pending()
                                && let Ok(worker) = &transfer
                            {
                                worker.thread().unpark();
                                Duration::from_millis(150)
                            } else {
                                Duration::from_millis(1)
                            };
                        }
                        if attempt == Some(Ok(()))
                            && let Some(lease) = host.replica_lease.lock().unwrap().as_ref()
                        {
                            let until = lease.refresh_in(Instant::now(), timestamp_ms());
                            delay = delay.min(until.max(Duration::from_millis(50)));
                        }
                        if let Some(result)=attempt {
                            if result != Err(Error("local_history_pending")) && host.replication_mounted() {
                                host.observe_sync_contact(result.is_ok());
                            }
                accounts::hub_timing("round",result.err().map_or("ok",|error|error.0),tick,remaining);
                accounts::hub_timing("round","backoff",tick,delay);
            }
            let _ = host.reconcile_replication();
                    }
                    stop.store(true, Ordering::Release);
                    if let Ok(worker) = transfer {
                        worker.thread().unpark();
                        let _ = worker.join();
                    }
                    if let Ok(observer) = observer {
                        observer.thread().unpark();
                        let _ = observer.join();
                    }
                })?,
        );
        self.mounted.store(true, Ordering::Release);
        drop(slot);
        self.listener_changed();
        self.signal_sync_revision();
        Ok(())
    }
}
fn reply_needs_confirmation(endpoint: &str, status: u16, elapsed: Duration) -> bool {
    matches!(status, 200 | 204 | 410)
        && !matches!(endpoint, "push" | "push-window" | "events")
        && elapsed >= Duration::from_millis(100)
}
impl Host {
    pub fn sealed_request(&self, packet: &[u8], ms: i64) -> Result<sync::Response> {
        let revision = self.hub_revision.load(Ordering::Acquire);
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        let hub = self.authority()?.ok_or(DENIED)?;
        let channel = self.channel.lock().unwrap().clone().ok_or(DENIED)?;
        let plain = channel
            .key
            .open_frames(sync::REQUEST, &channel.scope("request")?, packet)?;
        let length = u32::from_be_bytes(
            plain
                .get(..4)
                .ok_or(INVALID)?
                .try_into()
                .map_err(|_| INVALID)?,
        ) as usize;
        require(length <= 16384 && length + 4 <= plain.len(), INVALID)?;
        let (path, bearer, write): (String, String, bool) =
            serde_json::from_slice(&plain[4..4 + length])?;
        let body = &plain[4 + length..];
        let method = if write { "POST" } else { "GET" };
        let (endpoint, _) = sync::hub_target(method, &path)?;
        require(
            !endpoint.starts_with("cold-v1")
                && !endpoint.strip_prefix("blobs/").is_some_and(valid_digest),
            sync::VERSION,
        )?;
        require(write || body.is_empty(), INVALID)?;
        let auth = if bearer.is_empty() {
            String::new()
        } else {
            format!("Bearer {bearer}")
        };
        let upload = endpoint == "blob-window"
            || (endpoint == "object-window"
                && !sync::ObjectWindow::decode(&mut &body[..])?.download);
        let publish = matches!(endpoint, "push" | "push-window") || upload;
        let writer = if endpoint == "handshake" {
            require(write, INVALID)?;
            argument(body)?
        } else {
            match hub.grant(&bearer, ms) {
                Err(Error("device_revoked")) => {
                    return self.seal_reply(&channel, packet, sync::Response::revoked()?);
                }
                grant => grant?,
            }
        };
        let device = string(&writer, "deviceId");
        require(is_id(device), INVALID)?;
        require(
            writer["hubBinding"] == channel.binding()?,
            Error("hub_lease_expired"),
        )?;
        let body = if matches!(endpoint, "push" | "push-window") {
            channel.verify_release(&path, &bearer, string(&writer, "writerKey"), body)?
        } else {
            body
        };
        let query = format!(
            "hub/devices?writer={device}&spaceId={}&generation={}&term={}&publish={}",
            self.space,
            channel.generation,
            channel.term,
            u8::from(publish)
        );
        let ctx = Context::default();
        let observed = self.confirm_hub_channel(&ctx, &channel, &binding);
        let (admission, admitted) = self.writer_admission(&ctx, &query)?;
        let _gate = (upload && endpoint != "object-window").then(|| {
            let wait = Instant::now();
            let guard = self.publishing.lock().unwrap();
            accounts::hub_timing(
                endpoint,
                "publish-lock",
                wait,
                channel.deadline.saturating_duration_since(Instant::now()),
            );
            guard
        });
        let reply = if admission["admitted"] == false {
            sync::Response::revoked()?
        } else {
            observed?;
            require(admission["admitted"] == true, DENIED)?;
            let approve = self.writer_confirmation(query)?;
            let confirm = || {
                self.confirm_hub_channel(&ctx, &channel, &binding)?;
                approve()
            };
            let access = self.sync_access().map_err(|_| DENIED)?;
            let current = || {
                require(
                    !self.closed.load(Ordering::Acquire)
                        && access.permits(channel.fence)
                        && self.hub_revision.load(Ordering::Acquire) == revision,
                    DENIED,
                )?;
                let active = self.channel.try_lock().map_err(|_| UNAVAILABLE)?;
                require(
                    active.as_ref().is_some_and(|active| {
                        active.generation == channel.generation
                            && active.term == channel.term
                            && active.fence == channel.fence
                            && active.deadline > std::time::Instant::now()
                    }),
                    DENIED,
                )
            };
            current()?;
            if upload {
                require(
                    admitted.elapsed() <= std::time::Duration::from_millis(100),
                    Error("sync_switch_pending"),
                )?;
                current()?;
            }
            let approval = sync::WriteApproval {
                remote: &confirm,
                order: Some(&self.publishing),
                current: &current,
            };
            let at = ms.max(reeflat_contract::now_ms() as i64);
            let response = hub.serve_checked(method, &path, &auth, body, Some(approval), at);
            if reply_needs_confirmation(endpoint, response.status, admitted.elapsed()) {
                confirm()?;
            }
            current()?;
            response
        };
        self.seal_reply(&channel, packet, reply)
    }
    fn seal_reply(
        &self,
        channel: &sync::Channel,
        packet: &[u8],
        reply: sync::Response,
    ) -> Result<sync::Response> {
        let mut result = reply.status.to_be_bytes().to_vec();
        result.extend(reply.body);
        if let Some(stream) = reply.stream {
            stream(&mut result)?;
        }
        require(result.len() <= sync::MAX_PULL + 2, INVALID)?;
        let active = self.channel.lock().unwrap();
        require(
            active.as_ref().is_some_and(|c| {
                c.generation == channel.generation
                    && c.term == channel.term
                    && c.fence == channel.fence
                    && c.deadline > Instant::now()
            }),
            DENIED,
        )?;
        Ok(sync::Response {
            status: 200,
            media: "application/octet-stream",
            stream: None,
            body: channel.key.seal_frames(
                sync::RESPONSE,
                &channel.scope(&digest(packet))?,
                &result,
            )?,
        })
    }
    pub fn configure_hosted_hub(&self, pin: String) -> Result<()> {
        require(
            self.options.backend == "docker" && valid_digest(&pin),
            INVALID,
        )?;
        self.root.check_hosted_pin(&pin)?;
        self.hosted_pin.set(pin).map_err(|_| CONFLICT)
    }
    pub fn activate_hosted_hub(&self) -> Result<String> {
        if self.options.backend == "docker" {
            self.root
                .check_hosted_pin(self.hosted_pin.get().ok_or(DENIED)?)?;
        } else {
            require(self.options.backend == "windows", DENIED)?;
        }
        if self.setting(BINDING)?.is_none() {
            require(!legacy_relay(&self.root.inner.lock().unwrap())?, CONFLICT)?;
            self.sync_credentials(&Context::default(), false)?;
        }
        self.prepare_hosted_candidate()
    }
    pub(super) fn prepare_hosted_candidate(&self) -> Result<String> {
        if self.setting(BINDING)?.is_none() {
            self.initialize_hub()?;
        }
        let server = self.authority()?.ok_or(DENIED)?;
        server.local_publication(timestamp_ms())?;
        let binding = self.setting(BINDING)?.ok_or(CONFLICT)?;
        while self.root.stage_workbench_baseline(&binding, &Value::Null)? {
            self.flush_hosted(&binding)?;
        }
        let epoch = string(&binding, "epoch");
        self.root.inner.lock().unwrap().verified_cut(epoch)?;
        Ok(epoch.into())
    }
    pub fn authority(&self) -> Result<Option<Arc<sync::SyncHub>>> {
        let binding = self.setting(BINDING)?.unwrap_or_default();
        if binding["role"] != "hub"
            || binding["paused"] == true
            || self.setting(CROSSING)?.is_some()
            || self
                .setting("embedded-hub")?
                .is_some_and(|s| s["enabled"] == false)
            || self.closed.load(Ordering::Acquire)
            || self.root.offline()
        {
            self.authority.lock().unwrap().take();
            return Ok(None);
        }
        let access = self.sync_access().map_err(|_| DENIED)?;
        require(access.account_id == binding["accountId"], DENIED)?;
        if let Some(pin) = self.hosted_pin.get() {
            require(
                binding["serverKey"] == *pin
                    && binding["issuer"] == reeflat_contract::account::ISSUER,
                CONFLICT,
            )?;
        }
        let history = self.accounts.signing_history()?;
        let stamp = digest(encode(&(binding.clone(), &history))?);
        let mut slot = self.authority.lock().unwrap();
        if let Some((current, server)) = slot.as_ref()
            && current == &stamp
        {
            return Ok(Some(server.clone()));
        }
        let epoch = string(&binding, "epoch").into();
        let issuer = reeflat_contract::account::ISSUER.into();
        let server = Arc::new(match self.hosted_pin.get() {
            Some(pin) => sync::SyncHub::with_server_key(
                self.root.clone(),
                epoch,
                access.account_id,
                issuer,
                history,
                pin.clone(),
            )?,
            None => {
                sync::SyncHub::new(self.root.clone(), epoch, access.account_id, issuer, history)?
            }
        });
        require(server.server_key() == binding["serverKey"], DENIED)?;
        *slot = Some((stamp, server.clone()));
        Ok(Some(server))
    }
}
#[cfg(any(windows, target_os = "linux"))]
impl Host {
    pub fn provides_bucket_cache(&self) -> bool {
        self.replication_mounted()
            && self.lan.populated()
            && !self.closed.load(Ordering::Acquire)
            && !self.root.offline()
            && matches!(self.options.backend.as_str(), "docker" | "windows")
            && self.root.lan_enabled().unwrap_or(false)
    }
    pub fn serve_bucket_stream(
        &self,
        socket: impl std::io::Read + std::io::Write,
        ip: std::net::Ipv4Addr,
    ) -> Result<()> {
        require(self.provides_bucket_cache() && ip.is_private(), DENIED)?;
        let (mut stream, channel) = self.root.accept_cache(socket, ip)?;
        self.root
            .serve_cache(&self.bucket_account()?, &mut stream, channel)
    }
    pub fn listener_config(&self, address: std::net::Ipv4Addr) -> Result<rustls::ServerConfig> {
        self.root.listener_config(address)
    }
}
#[cfg(any(windows, target_os = "linux"))]
impl Root {
    pub(in crate::workspace) fn accept_cache<T: std::io::Read + std::io::Write>(
        &self,
        mut socket: T,
        ip: std::net::Ipv4Addr,
    ) -> Result<(rustls::StreamOwned<rustls::ServerConnection, T>, [u8; 32])> {
        let mut connection = rustls::ServerConnection::new(Arc::new(self.listener_config(ip)?))
            .map_err(|_| DENIED)?;
        while connection.is_handshaking() {
            connection.complete_io(&mut socket)?;
        }
        require(
            connection.protocol_version() == Some(rustls::ProtocolVersion::TLSv1_3),
            DENIED,
        )?;
        let channel = connection
            .export_keying_material([0; 32], b"EXPORTER-Channel-Binding", Some(&[]))
            .map_err(|_| DENIED)?;
        Ok((rustls::StreamOwned::new(connection, socket), channel))
    }
    #[expect(deprecated)]
    fn listener_config(&self, address: std::net::Ipv4Addr) -> Result<rustls::ServerConfig> {
        use rcgen::{
            CertificateParams, DistinguishedName, ExtendedKeyUsagePurpose, KeyPair,
            KeyUsagePurpose, PKCS_ED25519, SerialNumber,
        };
        use rustls::pki_types::PrivatePkcs8KeyDer;
        require(
            address.is_private() || address.is_loopback() || address.is_link_local(),
            DENIED,
        )?;
        self.prepare_sync_identity()?;
        let identity = self.signing_identity()?;
        let mut encoded = [0u8; 48];
        encoded[..16].copy_from_slice(&[
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ]);
        encoded[16..].copy_from_slice(identity.as_bytes());
        let material = PrivatePkcs8KeyDer::from(encoded.as_slice());
        let key =
            KeyPair::from_pkcs8_der_and_sign_algo(&material, &PKCS_ED25519).map_err(|_| BAD)?;
        let mut params = CertificateParams::new(vec![address.to_string()]).map_err(|_| BAD)?;
        let mut serial = [0u8; 16];
        getrandom::fill(&mut serial).map_err(|_| UNAVAILABLE)?;
        params.serial_number = Some(SerialNumber::from_slice(&serial));
        params.distinguished_name = DistinguishedName::new();
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let instant = time::OffsetDateTime::from_unix_timestamp(now()).map_err(|_| BAD)?;
        params.not_before = instant - time::Duration::minutes(5);
        params.not_after = instant
            .replace_year(instant.year() + 10)
            .unwrap_or(instant + time::Duration::days(3652));
        let certificate = params.self_signed(&key).map_err(|_| BAD)?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| UNAVAILABLE)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], material.clone_key().into())
        .map_err(|_| BAD);
        encoded.fill(0);
        config
    }
}
