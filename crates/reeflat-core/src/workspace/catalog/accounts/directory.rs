use super::super::synchronization::timestamp_ms;
use super::*;
use sync::{Channel, SyncKey, hub_origin};
mod control;
mod empty_bucket;
mod reachability;
mod restore;
mod transfer;

const SECRET: &str = "sync-secret";
const BINDING: &str = "sync-v1-binding";
const WRONG: Error = Error("sync_password_mismatch");
const EXPIRED: Error = Error("hub_lease_expired");
pub(super) fn failure(e: Failure) -> Error {
    match e {
        Failure::Account("authentication_required") => Error("authentication_required"),
        Failure::Account("device_revoked") => Error("device_revoked"),
        Failure::Account("device_binding_conflict") => Error("device_binding_conflict"),
        Failure::Account(code)
            if code.starts_with("device_restore_") || code == "key_challenge_rejected" =>
        {
            Error(code)
        }
        Failure::DeviceLimit => Error("device_limit_reached"),
        Failure::Api { code, .. } if code == "current_hub_online" => Error("current_hub_online"),
        Failure::Api { code, .. } if code == "account_busy" => Error("account_busy"),
        Failure::Api { code, .. } if code == "rate_limited" => Error("rate_limited"),
        Failure::Api { code, .. } if code == "entitlement_required" => {
            Error("entitlement_required")
        }
        Failure::Account("entitlement_required") => Error("entitlement_required"),
        Failure::Api { status: 409, .. } => Error("hub_selection_changed"),
        _ => UNAVAILABLE,
    }
}
fn transfer_stamp(stores: &Stores) -> Result<String> {
    let state = &stores.db[1];
    let visible: i64 = state.query_row(
        "SELECT coalesce(max(server_seq),0) FROM hub_sync_log",
        [],
        |r| r.get(0),
    )?;
    Ok(digest(encode(&(
        &stores.g.generation,
        &stores.g.state_id,
        local_history::latest(state)?,
        visible,
        state.total_changes(),
    ))?))
}
fn space_summary(stores: &Stores) -> Result<Value> {
    Ok(stores.db[1].query_row("SELECT (SELECT count(*) FROM workspaces WHERE deleted_at IS NULL),(SELECT count(*) FROM workspace_panels WHERE deleted_at IS NULL),(SELECT count(*) FROM file_objects)+(SELECT count(*) FROM sparse_objects),(SELECT coalesce(max(visible_seq),0) FROM sync_cursor),(SELECT count(*) FROM sparse_records WHERE deleted=0)",[],|r|Ok(json!({"workspaces":r.get::<_,i64>(0)?,"panels":r.get::<_,i64>(1)?,"files":r.get::<_,i64>(2)?,"sequence":r.get::<_,i64>(3)?,"records":r.get::<_,i64>(4)?})))?)
}
fn identity(route: &Value) -> Result<String> {
    let epoch = string(route, "epoch");
    let server = string(route, "serverKey");
    require(is_id(epoch) && valid_digest(server), BAD)?;
    Ok(digest(encode(&(epoch, server))?))
}
fn validate_route(route: &Value) -> Result<()> {
    require(
        is_id(string(route, "spaceId")) && valid_name(string(route, "displayName")),
        BAD,
    )?;
    hub_origin(string(route, "address"))?;
    if !string(route, "remoteAddress").is_empty() {
        hub_origin(string(route, "remoteAddress"))?;
    }
    Ok(())
}
fn open_route(
    item: &Value,
    account: &str,
    password: &str,
    saved: Option<SyncKey>,
) -> Result<(Value, SyncKey)> {
    let location = &item["location"];
    let device = string(item, "id");
    require(
        installation_id(device)
            && location["format"] == "2"
            && location["capability"] == "hub"
            && location["identity"] == identity(location)?,
        BAD,
    )?;
    let mut client = sync::HubClient {
        channel: None,
        address: string(location, "address").into(),
        remote_address: string(location, "remoteAddress").into(),
        server_key: string(location, "serverKey").into(),
    };
    let mut challenge = [0; 32];
    getrandom::fill(&mut challenge).map_err(|_| UNAVAILABLE)?;
    let packet = client.header(&challenge)?;
    let salt = SyncKey::salt(&packet)?;
    let key = match saved {
        Some(key) => key,
        None => SyncKey::derive(password, Some(salt)).map_err(|_| WRONG)?,
    };
    let scope = encode(&("header", account, device, identity(location)?, challenge))?;
    let header = argument(&key.open(&scope, &packet)?)?;
    sync::check_protocol(&header)?;
    require(
        header["epoch"] == location["epoch"] && header["summary"].is_object(),
        BAD,
    )?;
    let route = json!({"waiting":header["waiting"],"stamp":header["stamp"],"accountId":account,"deviceId":device,"role":"client","displayName":item["displayName"],"address":client.address,"remoteAddress":client.remote_address,"serverKey":client.server_key,"spaceId":header["spaceId"],"epoch":header["epoch"],"transferReceipt":header["transferReceipt"],"summary":header["summary"]});
    validate_route(&route)?;
    Ok((route, key))
}
pub(in crate::workspace::catalog) fn hub_timing(
    path: &str,
    stage: &str,
    start: Instant,
    remaining: Duration,
) {
    if cfg!(debug_assertions) && std::env::var_os("REEFLAT_HUB_TRACE").is_some() {
        use std::io::Write;
        static CLOCK: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            json!({"event":"hub","worker":format!("{:?}",std::thread::current().id()),"atUs":CLOCK.get_or_init(Instant::now).elapsed().as_micros(),"route":path.split('?').next(),"stage":stage,"elapsedUs":start.elapsed().as_micros(),"remainingMs":remaining.as_millis()})
        );
    }
}
impl Host {
    pub(super) fn hub_devices(&self, ctx: &Context, access: &SyncAccess) -> Result<Value> {
        let response = self.hub_request(ctx, "hub/devices", None)?;
        let devices = response["devices"].as_array().ok_or(BAD)?;
        let mut ids = BTreeSet::new();
        require(
            access.current()
                && devices.len() <= 4096
                && devices.iter().all(|item| {
                    let key = string(item, "id");
                    installation_id(key)
                        && ids.insert(key)
                        && shape(
                            item,
                            "id displayName platform lastSeenAt location currentHub online",
                            "availableUntil",
                        )
                        && item["currentHub"].is_boolean()
                        && item["online"].is_boolean()
                        && valid_name(string(item, "displayName"))
                        && stamp(&item["lastSeenAt"]).is_ok()
                }),
            BAD,
        )?;
        Ok(response["devices"].clone())
    }
}
impl Host {
    pub(in crate::workspace::catalog) fn handover(
        &self,
        ctx: &Context,
        v: &Value,
    ) -> Result<Value> {
        let state = self.hub_request(ctx, "hub/selection", None)?;
        let selected = &state["selection"];
        let active = &state["active"];
        require(active.is_object(), Error("hub_not_found"))?;
        let offline = number(active, "leaseUntil") <= timestamp_ms();
        if v["action"] == "targets" {
            if let Some(target) = v["target"].as_str() {
                require(installation_id(target), INVALID)?;
                return Ok(
                    json!({"pending":selected["phase"]!="active","selected":selected["hubId"]==target,"current":active["hubId"]==target,"generation":active["generation"]}),
                );
            }
            let devices = self.sync_credentials(ctx, true)?;
            let candidates = devices
                .as_array()
                .ok_or(BAD)?
                .iter()
                .filter(|row| {
                    row["id"] != active["hubId"]
                        && row["location"]["epoch"] == active["epoch"]
                        && row["location"]["capability"] == "hub"
                        && row["online"] == true
                })
                .map(|row| json!({"id":row["id"],"name":row["displayName"]}))
                .collect::<Vec<_>>();
            return Ok(
                json!({"candidates":candidates,"offline":offline,"generation":active["generation"],"pending":selected["phase"]!="active"}),
            );
        }
        require(
            selected["phase"] == "active"
                && v["generation"] == active["generation"]
                && v["offline"] == offline,
            Error("hub_selection_changed"),
        )?;
        let target = string(v, "target");
        require(
            installation_id(target) && target != active["hubId"],
            INVALID,
        )?;
        if !offline {
            let check = Instant::now();
            let result = self.probe_before_selection(ctx, active, target);
            hub_timing(
                "handover",
                result.as_ref().err().map_or("reachable", |error| error.0),
                check,
                Duration::ZERO,
            );
            result?;
        }
        let mode = if offline { "offline" } else { "online" };
        let response = self.hub_request(
            ctx,
            &format!("hub/selection?handover={mode}"),
            Some(json!({"generation":id()?,"previous":active["generation"],"hubId":target})),
        )?;
        require(response["selection"]["hubId"] == target, CONFLICT)?;
        Ok(json!({"pending":true}))
    }
    pub fn preparing_hub(&self) -> bool {
        self.preparing_hub.load(Ordering::Acquire)
    }

    pub(in crate::workspace::catalog) fn resume_device(
        &self,
        ctx: &Context,
        binding: &Value,
    ) -> Result<()> {
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let installation = &self.vault()?.installation;
        let epoch = string(binding, "epoch");
        let local = self.root.generation();
        let client = binding["role"] == "client";
        require(
            (client || matches!(self.options.backend.as_str(), "docker" | "windows"))
                && local.space_id == self.space
                && local.device_id == self.device
                && binding["accountId"] == *account
                && (binding["issuer"] == reeflat_contract::account::ISSUER
                    || (client && binding.get("issuer").is_none()))
                && (!client || binding["spaceId"] == self.space)
                && (client || binding["serverKey"] == self.candidate_pin()?)
                && is_id(epoch),
            DENIED,
        )?;
        let secret = self.local_secret(account)?;
        let key = SyncKey::import(string(&secret, "key"))?;
        let restored = self.restore_device(ctx, account)?;
        let snapshot = self.hub_request(ctx, "hub/selection", None)?;
        let active = &snapshot["active"];
        let selected = &snapshot["selection"];
        let demote = active.is_object() && active["hubId"] != *installation;
        require(!client || demote, Error("hub_not_found"))?;
        let mut resumed = if demote {
            require(
                active["epoch"] == epoch
                    && selected["phase"] == "active"
                    && selected["generation"] == active["generation"],
                CONFLICT,
            )?;
            let (route, key) = self.preview_selected_hub(ctx, "", Some(key), active)?;
            self.install_matching_channel(ctx, binding, active, &route, key)?;
            self.probe(ctx, &route, false)?;
            if client {
                selected_binding(binding, &route)?
            } else {
                route
            }
        } else {
            require(
                snapshot.get("selection").is_some()
                    && snapshot.get("active").is_some()
                    && (selected.is_null() && active.is_null()
                        || selected["hubId"] == *installation
                            && selected["epoch"] == epoch
                            && selected["hubIdentity"] == identity(binding)?
                            && (active.is_null()
                                || active["generation"] == selected["generation"])),
                CONFLICT,
            )?;
            self.root.inner.lock().unwrap().verified_cut(epoch)?;
            let waiting =
                self.options.backend == "windows" && self.hub_address.lock().unwrap().is_empty();
            if waiting {
                self.preparing_hub.store(true, Ordering::Release);
                self.listener_changed();
                for _ in 0..50 {
                    if !self.hub_address.lock().unwrap().is_empty() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            let result = self.publish_selected_directory(ctx, binding, Some(&snapshot));
            if waiting {
                self.preparing_hub.store(false, Ordering::Release);
                self.listener_changed();
            }
            result?;
            binding.clone()
        };
        let revision = self.session_revision()?;
        let latest = self.hub_request(ctx, "hub/selection", None)?;
        let leader = &latest["active"];
        let current = self.channel.lock().unwrap().clone().ok_or(EXPIRED)?;
        ctx.check_current().map_err(failure)?;
        require(
            access.current()
                && self.session_revision()? == revision
                && self.local_secret(account)? == secret
                && self.setting(BINDING)?.as_ref() == Some(binding)
                && self.root.generation() == local
                && latest["selection"]["phase"] == "active"
                && latest["selection"]["generation"] == current.generation
                && leader["phase"] == "active"
                && leader["epoch"] == epoch
                && leader["generation"] == current.generation
                && leader["term"].as_u64() == Some(current.term)
                && leader["hubId"]
                    == if demote {
                        string(active, "hubId")
                    } else {
                        installation
                    }
                && leader["hubIdentity"] == identity(&resumed)?
                && current.deadline > Instant::now()
                && number(leader, "leaseUntil") > timestamp_ms(),
            CONFLICT,
        )?;
        self.verify_restored_writer(ctx, account, current.fence, &restored)?;
        let live = self.cloud_mode(ctx)?;
        require(
            live["pending"].is_null()
                && live["accountId"] == *account
                && live["hub"]["hubId"] == leader["hubId"]
                && live["hub"]["epoch"] == epoch
                && live["hub"]["generation"] == current.generation
                && number(&live["hub"], "leaseUntil") > timestamp_ms()
                && sync::HubFence::from_mode(&live)? == current.fence,
            CONFLICT,
        )?;
        require(
            access.permits(current.fence)
                && self.session_revision()? == revision
                && current.deadline > Instant::now()
                && self.setting(BINDING)?.as_ref() == Some(binding),
            CONFLICT,
        )?;
        if demote && !client {
            resumed["memberGeneration"] = json!(
                self.root
                    .inner
                    .lock()
                    .unwrap()
                    .change_replica_role(epoch, "client")?
            );
        }
        resumed["paused"] = json!(false);
        resumed["revoked"] = json!(false);
        self.save(BINDING, Some(binding), &resumed)?;
        self.authority.lock().unwrap().take();
        Ok(())
    }
    pub fn hub_candidate(&self) -> bool {
        self.options.backend == "windows"
            && [(BINDING, "client"), ("bucket-binding", "bucket")]
                .iter()
                .any(|(name, role)| {
                    self.setting(name).ok().flatten().is_some_and(|binding| {
                        binding["role"] == *role
                            && binding["paused"] != true
                            && binding["revoked"] != true
                            && self
                                .sync_access()
                                .is_ok_and(|access| access.account_id == binding["accountId"])
                    })
                })
    }
    pub(in crate::workspace::catalog) fn offer_cache(&self, ctx: &Context, binding: &Value) {
        if matches!(self.options.backend.as_str(), "docker" | "windows")
            && self.replication_mounted()
            && self.lan.advertise()
            && self.root.lan_enabled().unwrap_or(false)
            && let Ok(route) = self.candidate_route(binding)
        {
            let _ = self.advertise(ctx, &route);
        }
    }
    fn candidate_pin(&self) -> Result<String> {
        Ok(match self.hosted_pin.get() {
            Some(pin) => pin.clone(),
            None => {
                sync::server_fingerprint(self.root.signing_identity()?.verifying_key().as_bytes())
            }
        })
    }
    fn candidate_route(&self, binding: &Value) -> Result<Value> {
        let pin = self.candidate_pin()?;
        let vault = self.vault()?;
        let secret = self.local_secret(string(binding, "accountId"))?;
        let route = json!({"displayName":vault.name,"spaceId":self.space,"deviceId":vault.installation,"address":self.hub_address.lock().unwrap().clone(),"remoteAddress":string(&secret,"remoteAddress"),"epoch":binding["epoch"],"serverKey":pin});
        validate_route(&route)?;
        Ok(route)
    }
    fn advertise(&self, ctx: &Context, route: &Value) -> Result<()> {
        let presence = json!({"identity":identity(route)?,"format":"2","address":route["address"],"remoteAddress":route["remoteAddress"],"epoch":route["epoch"],"serverKey":route["serverKey"]});
        require(
            self.hub_request(ctx, "hub/presence", Some(presence))?["published"] == true,
            BAD,
        )
    }
    pub(in crate::workspace::catalog) fn coordinate_hub(
        &self,
        ctx: &Context,
        binding: &Value,
        state: &Value,
    ) -> Result<Value> {
        let account = string(binding, "accountId");
        require(
            self.sync_access().map_err(failure)?.account_id == account,
            DENIED,
        )?;
        let device = &self.vault()?.installation;
        let epoch = string(binding, "epoch");
        let selection = &state["selection"];
        let active = &state["active"];
        if binding["role"] == "hub" {
            if active.is_null() {
                return Ok(Value::Null);
            }
            if active["hubId"] != *device {
                if let Ok(route) = self.candidate_route(binding) {
                    self.advertise(ctx, &route)?;
                }
                let secret = self.local_secret(account)?;
                let (mut route, _) = self.preview_selected_hub(
                    ctx,
                    "",
                    Some(SyncKey::import(string(&secret, "key"))?),
                    active,
                )?;
                require(
                    route["spaceId"] == self.space
                        && route["epoch"] == epoch
                        && route["accountId"] == account,
                    CONFLICT,
                )?;
                route["memberGeneration"] = json!(
                    self.root
                        .inner
                        .lock()
                        .unwrap()
                        .change_replica_role(epoch, "client")?
                );
                self.save(BINDING, Some(binding), &route)?;
                self.authority.lock().unwrap().take();
                return Ok(json!({"changed":true}));
            }
            if selection["handover"] == "online" {
                if selection["baseline"] == "" {
                    self.probe_selected_peer(ctx, binding, selection)?;
                    let key = SyncKey::import(string(&self.local_secret(account)?, "key"))?;
                    self.install_channel(ctx, active, key, &self.candidate_route(binding)?)?;
                    self.flush_hosted(binding)?;
                    let cut = self.root.inner.lock().unwrap().verified_cut(epoch)?;
                    let staged = self.hub_request(
                        ctx,
                        "hub/selection/stage",
                        Some(json!({"generation":selection["generation"],"digest":cut})),
                    )?;
                    let key = SyncKey::import(string(&self.local_secret(account)?, "key"))?;
                    self.install_channel(
                        ctx,
                        &staged["active"],
                        key,
                        &self.candidate_route(binding)?,
                    )?;
                }
                return Ok(json!({"frozen":true}));
            }
            let _ = self.learn_hub_route(ctx, binding);
            return Ok(Value::Null);
        }
        if !matches!(self.options.backend.as_str(), "windows" | "docker") {
            return Ok(Value::Null);
        }
        let Ok(route) = self.candidate_route(binding) else {
            return Ok(Value::Null);
        };
        self.advertise(ctx, &route)?;
        if selection["hubId"] != *device || selection["epoch"] != epoch {
            return Ok(Value::Null);
        }
        require(selection["hubIdentity"] == identity(&route)?, CONFLICT)?;
        if selection["phase"] != "active" {
            if selection["handover"] == "online" {
                if selection["baseline"] == "" {
                    return Ok(Value::Null);
                }
                self.sync_selected_client(ctx, binding, true, Some(state), None)?;
                self.probe_online_source(ctx, binding, selection, active)?;
            } else {
                require(selection["handover"] == "offline", CONFLICT)?;
            }
            let cut = self.root.inner.lock().unwrap().verified_cut(epoch)?;
            let proof = json!({"generation":selection["generation"],"digest":cut});
            if selection["handover"] == "offline" && selection["baseline"] == "" {
                self.hub_request(ctx, "hub/selection/stage", Some(proof.clone()))?;
            } else {
                require(selection["baseline"] == cut, Error("sync_incomplete"))?;
            }
            let current = self.setting(BINDING)?.ok_or(CONFLICT)?;
            self.remember_hub_route(&current)?;
            let result = self.hub_request(ctx, "hub/selection/activate", Some(proof))?;
            require(
                result["active"]["generation"] == selection["generation"],
                CONFLICT,
            )?;
        }
        let current = self.setting(BINDING)?.ok_or(CONFLICT)?;
        require(
            current["epoch"] == epoch
                && current["accountId"] == account
                && current["role"] == "client"
                && current["paused"] != true,
            CONFLICT,
        )?;
        self.remember_hub_route(&current)?;
        self.root
            .inner
            .lock()
            .unwrap()
            .change_replica_role(epoch, "hub")?;
        let next = json!({"role":"hub","epoch":epoch,"accountId":account,"serverKey":route["serverKey"],"issuer":reeflat_contract::account::ISSUER});
        self.save(BINDING, Some(&current), &next)?;
        self.replica_lease.lock().unwrap().take();
        self.publish_directory(ctx, &next)?;
        Ok(json!({"changed":true}))
    }
    pub fn matches_hub_address(&self, host: &str) -> bool {
        if host.is_empty() {
            return false;
        }
        self.sync_access()
            .ok()
            .and_then(|access| self.local_secret(&access.account_id).ok())
            .is_some_and(|secret| {
                string(&secret, "remoteAddress")
                    .split_once("://")
                    .is_some_and(|(_, authority)| authority.eq_ignore_ascii_case(host))
            })
    }
    pub fn set_hub_address(&self, address: String) {
        *self.hub_address.lock().unwrap() = address;
    }
    fn vault(&self) -> Result<&Vault> {
        Ok(&self.accounts.client.as_ref().ok_or(UNAVAILABLE)?.vault)
    }
    fn renew_admission(
        &self,
        ctx: &Context,
        c: &Client,
        stored: Stored,
        requested: Instant,
    ) -> Result<String> {
        let flight = {
            let mut state = c.state.lock().unwrap();
            require(!state.token_refreshing, CONFLICT)?;
            if let Some((revision, flight)) = &state.admission_refresh
                && revision == &stored.revision
                && flight
                    .get()
                    .is_none_or(|(at, result)| result.is_ok() || *at >= requested)
            {
                Arc::clone(flight)
            } else {
                require(
                    c.session().map_err(failure)?.revision == stored.revision,
                    CONFLICT,
                )?;
                let flight = Arc::new(AdmissionRefresh::new());
                state.admission_refresh = Some((stored.revision.clone(), flight.clone()));
                flight
            }
        };
        let refresh = || -> AccountResult<String> {
            let isolated = Mutex::new(State::default());
            let mut detached = SessionState::acquire(&isolated);
            let mut flow = Flow {
                h: self,
                c,
                ctx,
                state: &mut detached,
                detail: &mut None,
                stored,
            };
            let next = flow.refreshed()?;
            let mut state = SessionState::acquire(&c.state);
            if c.session()?.revision != flow.stored.revision {
                return Err(STALE);
            }
            let mut writer = Flow {
                h: self,
                c,
                ctx,
                state: &mut state,
                detail: &mut None,
                stored: flow.stored,
            };
            writer.save(next)?;
            Ok(writer.stored.revision)
        };
        let (_, result) = flight.get_or_init(|| {
            let result = refresh();
            (Instant::now(), result)
        });
        result.clone().map_err(failure)
    }
    pub(in crate::workspace::catalog) fn writer_admission(
        &self,
        ctx: &Context,
        path: &str,
    ) -> Result<(Value, Instant)> {
        let c = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let start = Instant::now();
        let (mut stored, access, installation, binding, channel) = {
            let _account = c.state.lock().unwrap();
            (
                c.session().map_err(failure)?,
                self.sync_access().map_err(failure)?,
                c.vault.installation.clone(),
                self.setting(BINDING)?.ok_or(DENIED)?,
                self.channel.lock().unwrap().clone().ok_or(EXPIRED)?,
            )
        };
        hub_timing(
            path,
            "writer-lock",
            start,
            channel.deadline.saturating_duration_since(Instant::now()),
        );
        let writer = path
            .strip_prefix("hub/devices?writer=")
            .and_then(|query| query.split_once('&'))
            .ok_or(DENIED)?
            .0;
        let publish = path.ends_with("&publish=1");
        require(
            is_id(writer)
                && binding["role"] == "hub"
                && binding["accountId"] == access.account_id
                && binding["paused"] != true
                && binding["revoked"] != true
                && path
                    == format!(
                        "hub/devices?writer={writer}&spaceId={}&generation={}&term={}&publish={}",
                        self.space,
                        channel.generation,
                        channel.term,
                        u8::from(publish)
                    ),
            DENIED,
        )?;
        let current = || -> Result<()> {
            ctx.check_current().map_err(failure)?;
            let generation = self.root.generation();
            require(
                !self.closed.load(Ordering::Acquire)
                    && access.current()
                    && generation.device_id == self.device
                    && generation.space_id == self.space
                    && c.vault.installation == installation
                    && self.setting(BINDING)?.as_ref() == Some(&binding)
                    && self.channel.lock().unwrap().as_ref().is_some_and(|active| {
                        active.generation == channel.generation
                            && active.term == channel.term
                            && active.fence == channel.fence
                            && active.deadline > Instant::now()
                            && channel.deadline > Instant::now()
                    }),
                DENIED,
            )
        };
        let path = format!("/api/reeflat/{path}");
        for retry in [false, true] {
            current()?;
            require(
                stored.value["account"]["accountId"] == access.account_id,
                DENIED,
            )?;
            let requested = Instant::now();
            let response = c
                .transport
                .send(AccountRequest {
                    path: &path,
                    access: string(&stored.value, "accessToken"),
                    installation: Some(&c.vault.header),
                    body: None,
                    timeout: Duration::from_secs(2),
                })
                .map_err(|_| UNAVAILABLE)?;
            let received = Instant::now();
            hub_timing(
                "writer",
                "http",
                requested,
                channel.deadline.saturating_duration_since(received),
            );
            current()?;
            require(
                requested.elapsed() <= Duration::from_secs(2) && response.bytes.len() <= 1024,
                UNAVAILABLE,
            )?;
            let reply = argument(&response.bytes)?;
            if response.status == 401 && !retry && reply["error"] != "device_revoked" {
                let revision = self.renew_admission(ctx, c, stored, requested)?;
                stored = c.session().map_err(failure)?;
                require(stored.revision == revision, CONFLICT)?;
                continue;
            }
            require(
                response.status == 200 && reply["admitted"].is_boolean(),
                DENIED,
            )?;
            let relock = Instant::now();
            let _account = c.state.lock().unwrap();
            hub_timing(
                "writer",
                "relock",
                relock,
                channel.deadline.saturating_duration_since(Instant::now()),
            );
            require(
                c.session().map_err(failure)?.revision == stored.revision,
                CONFLICT,
            )?;
            current()?;
            require(requested.elapsed() <= Duration::from_secs(2), UNAVAILABLE)?;
            return Ok((reply, received));
        }
        Err(DENIED)
    }
    pub(in crate::workspace::catalog) fn hub_request(
        &self,
        ctx: &Context,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        self.directory_request(ctx, path, body, None)
    }
    pub(in crate::workspace::catalog) fn refresh_bucket_keys(&self, ctx: &Context) -> Result<()> {
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let mut state = SessionState::acquire(&client.state);
        let stored = client.session().map_err(failure)?;
        Flow {
            h: self,
            c: client,
            ctx,
            state: &mut state,
            detail: &mut None,
            stored,
        }
        .keys(None)
        .map(drop)
        .map_err(failure)
    }
    pub(super) fn bucket_request(
        &self,
        access: &SyncAccess,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        require(access.current(), DENIED)?;
        let ctx = Context::default();
        let request =
            |path: &str, body| self.directory_request(&ctx, path, body, Some(&access.account_id));
        let proof = body
            .as_ref()
            .filter(|_| path == "sync/writer-proof")
            .cloned();
        let response = request(path, body);
        if response == Err(Error("authentication_required"))
            && let Some(proof) = proof
        {
            let space = string(&proof, "dataSpaceId");
            let device = string(&proof, "deviceId");
            require(is_id(space) && is_id(device), DENIED)?;
            let overview = display::devices(&request(
                &format!("account/devices?dataSpaceId={space}"),
                None,
            )?)
            .map_err(failure)?;
            let seats = overview["installations"].as_array().ok_or(BAD)?;
            let devices = overview["workspaceDevices"].as_array().ok_or(BAD)?;
            let installation = self.vault()?.installation.clone();
            if overview["truncated"]["workspaceDevices"] == false
                && seats.iter().any(|entry| {
                    entry["current"] == true && entry["installationId"] == installation
                })
                && !devices.iter().any(|entry| entry["deviceId"] == device)
            {
                let live = self.cloud_mode(&ctx)?;
                require(
                    access.current()
                        && live["accountId"] == access.account_id
                        && live["installationId"] == installation,
                    DENIED,
                )?;
                require(
                    live["mode"] == "bucket"
                        && live["pending"].is_null()
                        && live["memberGen"].as_u64() == string(&proof, "memberGen").parse().ok()
                        && live["term"].as_u64() == string(&proof, "term").parse().ok(),
                    Error("hub_selection_changed"),
                )?;
                return Err(Error("device_revoked"));
            }
        }
        let result = response?;
        if path == "sync/mode" {
            access.observe(sync::HubFence::from_mode(&result)?)?;
        }
        require(access.current(), DENIED)?;
        Ok(result)
    }
    pub fn bucket_account(&self) -> Result<sync::bucket::Account<'_>> {
        let access = self.sync_access().map_err(failure)?;
        let vault = self.vault()?;
        let account = access.account_id.clone();
        let witness = access.clone();
        let directory = access.clone();
        Ok(sync::bucket::Account {
            network: Some(sync::bucket::Network {
                cache: &self.lan,
                locate: Box::new(move |epoch| self.cache_peer(&directory, epoch)),
            }),
            permits: Box::new(move |mode_term, member_gen| {
                witness.permits(sync::HubFence {
                    mode_term,
                    member_gen,
                })
            }),
            account,
            issuer: ORIGIN.to_string(),
            installation: vault.installation.clone(),
            keys: self.accounts.signing_history()?,
            request: Box::new(move |path, body| self.bucket_request(&access, path, body)),
        })
    }
    fn directory_request(
        &self,
        ctx: &Context,
        path: &str,
        body: Option<Value>,
        expected_account: Option<&str>,
    ) -> Result<Value> {
        if body.is_none() && path.starts_with("hub/devices?writer=") {
            return self.writer_admission(ctx, path).map(|(reply, _)| reply);
        }
        let c = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let access = self.sync_access().map_err(failure)?;
        require(
            expected_account.is_none_or(|id| id == access.account_id),
            DENIED,
        )?;
        let installation = c.vault.installation.clone();
        let mut renewed = None;
        loop {
            let start = Instant::now();
            let mut state = SessionState::acquire(&c.state);
            hub_timing(path, "lock", start, Duration::ZERO);
            let stored = c.session().map_err(failure)?;
            require(
                access.current()
                    && stored.value["account"]["accountId"] == access.account_id
                    && renewed
                        .as_ref()
                        .is_none_or(|revision| *revision == stored.revision),
                CONFLICT,
            )?;
            let requested = Instant::now();
            let mut flow = Flow {
                h: self,
                c,
                ctx,
                state: &mut state,
                detail: &mut None,
                stored,
            };
            let response = flow.request(path, body.clone(), true);
            require(
                access.current()
                    && c.vault.installation == installation
                    && !self.closed.load(Ordering::Acquire),
                DENIED,
            )?;
            if response == Err(AUTH)
                && renewed.is_none()
                && (expected_account.is_none() || body.is_none() && path == "sync/mode")
            {
                let stored = flow.stored;
                drop(state);
                renewed = Some(self.renew_admission(ctx, c, stored, requested)?);
                continue;
            }
            return response.map_err(failure);
        }
    }
    pub(in crate::workspace::catalog) fn writer_confirmation(
        &self,
        query: String,
    ) -> Result<impl Fn() -> Result<Instant>> {
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let publication = query.contains("&publish=");
        let session = client.session().map_err(failure)?;
        let access = self.sync_access().map_err(failure)?;
        let path = format!("/api/reeflat/{query}");
        Ok(move || {
            require(access.current(), DENIED)?;
            if publication {
                let (reply, received) = self.writer_admission(&Context::default(), &query)?;
                return match reply["admitted"].as_bool() {
                    Some(true) => Ok(received),
                    Some(false) => Err(Error("device_revoked")),
                    None => Err(DENIED),
                };
            }
            let response = client
                .transport
                .send(AccountRequest {
                    path: &path,
                    access: string(&session.value, "accessToken"),
                    installation: Some(&client.vault.header),
                    body: None,
                    timeout: Duration::from_secs(2),
                })
                .map_err(|_| UNAVAILABLE)?;
            let received = Instant::now();
            require(
                access.current() && response.status == 200 && response.bytes.len() <= 1024,
                DENIED,
            )?;
            match argument(&response.bytes)?["admitted"].as_bool() {
                Some(true) => Ok(received),
                Some(false) => Err(Error("device_revoked")),
                None => Err(DENIED),
            }
        })
    }
    fn local_secret(&self, account: &str) -> Result<Value> {
        let saved = self.vault()?.load(SECRET, "")?.value;
        Ok(if saved["accountId"] == account {
            saved
        } else {
            Value::Null
        })
    }
    pub(super) fn store_key(&self, key: &SyncKey, account: &str, remote: &str) -> Result<()> {
        let vault = self.vault()?;
        let prior = vault.load(SECRET, "")?;
        let session = vault.load(SESSION, "")?;
        require(session.value["account"]["id"] == account, DENIED)?;
        let next = json!({"accountId":account,"key":key.export(),"remoteAddress":remote});
        vault.save(SECRET, "", &prior, next, Some(&session.revision))?;
        Ok(())
    }
    pub(in crate::workspace::catalog) fn hosting_status(&self) -> Result<Value> {
        let binding = self.setting(BINDING)?.unwrap_or_default();
        let secret = match self.sync_access() {
            Ok(a) => self.local_secret(&a.account_id)?,
            Err(_) => Value::Null,
        };
        Ok(
            json!({"changed":binding["spaceChanged"]==true,"configured":!secret.is_null(),"revoked":binding["revoked"]==true,"blank":binding.is_null()&&super::super::synchronization::mode::empty(&self.root.inner.lock().unwrap())?,"role":binding["role"],"remoteAddress":string(&secret,"remoteAddress"),"active":binding["spaceChanged"]!=true&&self.channel.lock().unwrap().as_ref().is_some_and(|c|c.deadline>Instant::now())}),
        )
    }
    pub(in crate::workspace::catalog) fn configure_sync(
        &self,
        ctx: &Context,
        v: &Value,
    ) -> Result<()> {
        let access = self.sync_access().map_err(failure)?;
        let password = string(v, "password");
        let remote = string(v, "remoteAddress");
        if !remote.is_empty() {
            hub_origin(remote)?;
        }
        let binding = self.setting(BINDING)?.unwrap_or_default();
        if binding["role"] == "client" {
            let stored = self.local_secret(&access.account_id)?;
            let saved = if password.is_empty() {
                Some(SyncKey::import(string(&stored, "key"))?)
            } else {
                None
            };
            let (route, key) = self.preview_hub(ctx, password, saved)?;
            require(
                route["spaceId"] == self.space
                    && route["epoch"] == binding["epoch"]
                    && route["serverKey"] == binding["serverKey"],
                CONFLICT,
            )?;
            self.store_key(&key, &access.account_id, remote)?;
            self.resolve_directory(ctx, &binding)?;
            return Ok(());
        }
        require(
            matches!(self.options.backend.as_str(), "docker" | "windows")
                && (binding.is_null() || binding["accountId"] == access.account_id),
            DENIED,
        )?;
        let selection = self.hub_request(ctx, "hub/selection", None)?;
        let selected = &selection["selection"];
        require(
            selected.is_null() || selected["hubId"] == self.vault()?.installation,
            Error("hub_selection_changed"),
        )?;
        let prior = self.local_secret(&access.account_id)?;
        let key = if prior.is_null() {
            if !selected.is_null() {
                let devices = self.sync_credentials(ctx, true)?;
                let item = devices
                    .as_array()
                    .and_then(|rows| rows.iter().find(|d| d["id"] == selected["hubId"]))
                    .ok_or(UNAVAILABLE)?;
                open_route(item, &access.account_id, password, None)?.1
            } else {
                SyncKey::derive(password, None)?
            }
        } else {
            let saved = string(&prior, "key");
            if password.is_empty() {
                SyncKey::import(saved)?
            } else {
                let raw = B64.decode(saved).map_err(|_| BAD)?;
                let old = SyncKey::derive(string(v, "currentPassword"), raw.get(..16)).map_err(
                    |error| match error {
                        Error("invalid_sync_password") => Error("sync_old_password_mismatch"),
                        other => other,
                    },
                )?;
                require(old.export() == saved, Error("sync_old_password_mismatch"))?;
                SyncKey::derive(password, None)?
            }
        };
        ctx.check_current().map_err(|_| DENIED)?;
        self.store_key(&key, &access.account_id, remote)?;
        self.activate_hosted_hub()?;
        for _ in 0..30 {
            if !self.hub_address.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.publish_directory(ctx, &self.setting(BINDING)?.ok_or(CONFLICT)?)
    }
    fn channel_fence(
        &self,
        ctx: &Context,
        generation: &str,
        epoch: &str,
        hub_id: &str,
    ) -> Result<sync::HubFence> {
        let live = self.cloud_mode(ctx)?;
        let peer = &live["hub"];
        let pending = &live["pending"];
        require(
            live["mode"] == "hub"
                && peer["hubId"] == hub_id
                && peer["epoch"] == epoch
                && peer["generation"] == generation
                && number(peer, "leaseUntil") > timestamp_ms()
                && (pending.is_null()
                    || shape(pending, "targetMode generation hubId", "")
                        && pending["targetMode"] == "hub"),
            Error("hub_selection_changed"),
        )?;
        sync::HubFence::from_mode(&live)
    }
    pub(in crate::workspace::catalog) fn confirm_hub_channel(
        &self,
        ctx: &Context,
        channel: &Channel,
        binding: &Value,
    ) -> Result<()> {
        let hub_id = if binding["role"] == "hub" {
            self.vault()?.installation.as_str()
        } else {
            string(binding, "deviceId")
        };
        let live =
            self.channel_fence(ctx, &channel.generation, string(binding, "epoch"), hub_id)?;
        require(
            live == channel.fence
                && channel.deadline > Instant::now()
                && self.sync_access().map_err(failure)?.account_id == binding["accountId"],
            EXPIRED,
        )
    }
    fn install_channel(
        &self,
        ctx: &Context,
        active: &Value,
        key: SyncKey,
        route: &Value,
    ) -> Result<()> {
        let mut next = channel(active, key, route)?;
        next.fence = self.channel_fence(
            ctx,
            &next.generation,
            string(route, "epoch"),
            string(route, "deviceId"),
        )?;
        require(
            next.term <= next.fence.mode_term && next.deadline > Instant::now(),
            CONFLICT,
        )?;
        let mut slot = self.channel.lock().unwrap();
        require(
            slot.as_ref().is_none_or(|c| {
                c.term < next.term
                    || c.term == next.term
                        && c.generation == next.generation
                        && c.fence.member_gen <= next.fence.member_gen
                        && c.fence.mode_term <= next.fence.mode_term
            }),
            CONFLICT,
        )?;
        *slot = Some(Arc::new(next));
        Ok(())
    }
    pub(in crate::workspace::catalog) fn publish_directory(
        &self,
        ctx: &Context,
        binding: &Value,
    ) -> Result<()> {
        self.publish_selected_directory(ctx, binding, None)
    }
    pub(in crate::workspace::catalog) fn publish_selected_directory(
        &self,
        ctx: &Context,
        binding: &Value,
        state: Option<&Value>,
    ) -> Result<()> {
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        require(binding["accountId"] == *account, DENIED)?;
        let secret = self.local_secret(account)?;
        let key = SyncKey::import(string(&secret, "key"))?;
        let vault = self.vault()?;
        let route = self.candidate_route(binding)?;
        require(route["serverKey"] == binding["serverKey"], CONFLICT)?;
        let identity = identity(&route)?;
        let device = &vault.installation;
        if binding["revoked"] == true || self.channel.lock().unwrap().is_none() {
            self.sync_credentials(ctx, false)?;
        }
        self.advertise(ctx, &route)?;
        let mut selection = match state {
            Some(state) => state["selection"].clone(),
            None => self.hub_request(ctx, "hub/selection", None)?["selection"].take(),
        };
        if selection["phase"] == "active"
            && selection["hubId"] == *device
            && selection["epoch"] != binding["epoch"]
            && binding["replaces"] == selection["generation"]
        {
            selection = self.hub_request(
                ctx,
                "hub/selection?handover=replace",
                Some(json!({"previous":selection["generation"],"generation":id()?,"hubId":device})),
            )?["selection"]
                .take();
        }
        if selection.is_null() {
            let generation = id()?;
            selection = self.hub_request(
                ctx,
                "hub/selection",
                Some(json!({"previous":"","generation":generation,"hubId":device})),
            )?["selection"]
                .take();
            require(
                selection["generation"] == generation,
                Error("hub_selection_changed"),
            )?;
        }
        require(
            selection["hubId"] == *device && selection["hubIdentity"] == identity,
            Error("hub_selection_changed"),
        )?;
        let mut baseline =
            json!({"generation":selection["generation"],"digest":selection["baseline"]});
        if selection["baseline"] == "" {
            baseline["digest"] = json!(
                self.root
                    .inner
                    .lock()
                    .unwrap()
                    .verified_cut(string(binding, "epoch"))?
            );
            self.hub_request(ctx, "hub/selection/stage", Some(baseline.clone()))?;
        }
        let active = self.hub_request(ctx, "hub/selection/activate", Some(baseline))?;
        require(
            active["active"]["generation"] == selection["generation"],
            CONFLICT,
        )?;
        self.install_channel(ctx, &active["active"], key, &route)
    }
    pub fn sealed_header(&self, challenge: &[u8]) -> Result<sync::Response> {
        require(challenge.len() == 32, DENIED)?;
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        require(binding["revoked"] != true, DENIED)?;
        let waiting = binding["role"] == "receiver";
        let key = if waiting {
            let access = self.sync_access().map_err(failure)?;
            require(binding["accountId"] == access.account_id, DENIED)?;
            Arc::new(SyncKey::import(string(
                &self.local_secret(&access.account_id)?,
                "key",
            ))?)
        } else {
            require(self.authority()?.is_some(), DENIED)?;
            let channel = self.channel.lock().unwrap().clone().ok_or(EXPIRED)?;
            channel.scope("header")?;
            channel.key.clone()
        };
        let account = string(&binding, "accountId");
        let scope = encode(&(
            "header",
            account,
            &self.vault()?.installation,
            identity(&binding)?,
            challenge,
        ))?;
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let summary = space_summary(&s)?;
        let body = key.seal(
            &scope,
            &encode(&json!({"protocol":2,"requiredFeatures":sync::required_features(),"waiting":waiting,"stamp":transfer_stamp(&s)?,"spaceId":self.space,"epoch":binding["epoch"],"transferReceipt":binding["transferReceipt"],"summary":summary}))?,
        )?;
        Ok(sync::Response {
            status: 200,
            media: "application/octet-stream",
            stream: None,
            body,
        })
    }
    pub(super) fn preview_hub(
        &self,
        ctx: &Context,
        password: &str,
        saved: Option<SyncKey>,
    ) -> Result<(Value, SyncKey)> {
        let selection = self.hub_request(ctx, "hub/selection", None)?;
        self.preview_selected_hub(ctx, password, saved, &selection["active"])
    }
    fn preview_selected_hub(
        &self,
        ctx: &Context,
        password: &str,
        saved: Option<SyncKey>,
        active: &Value,
    ) -> Result<(Value, SyncKey)> {
        let access = self.sync_access().map_err(failure)?;
        let devices = self.sync_credentials(ctx, true)?;
        let own = &self.vault()?.installation;
        let mut candidates = devices.as_array().ok_or(BAD)?.iter().filter(|row| {
            if active.is_object() {
                row["id"] == active["hubId"]
            } else {
                row["location"]["capability"] == "hub" && row["id"] != *own
            }
        });
        let row = candidates.next().ok_or(Error("hub_not_found"))?;
        require(candidates.next().is_none(), CONFLICT)?;
        let (mut route, key) = open_route(row, &access.account_id, password, saved)?;
        if active.is_object() {
            require(is_id(string(active, "generation")), CONFLICT)?;
        }
        route["generation"] = active["generation"].clone();
        require(
            if active.is_object() {
                route["waiting"] != true && active["hubIdentity"] == identity(&route)?
            } else {
                route["waiting"] == true
            },
            CONFLICT,
        )?;
        Ok((route, key))
    }
    pub(in crate::workspace::catalog) fn resolve_directory(
        &self,
        ctx: &Context,
        binding: &Value,
    ) -> Result<Value> {
        self.resolve_selected_directory(ctx, binding, None)
    }
    pub(in crate::workspace::catalog) fn resolve_selected_directory(
        &self,
        ctx: &Context,
        binding: &Value,
        state: Option<&Value>,
    ) -> Result<Value> {
        let account = string(binding, "accountId");
        let secret = self.local_secret(account)?;
        let fresh;
        let state = match state {
            Some(snapshot) => snapshot,
            None => {
                fresh = self.hub_request(ctx, "hub/selection", None)?;
                &fresh
            }
        };
        let active = &state["active"];
        if active.is_object() && active["epoch"] != binding["epoch"] {
            self.channel.lock().unwrap().take();
            return Err(Error("hub_space_changed"));
        }
        let (route, key) = self.preview_selected_hub(
            ctx,
            "",
            Some(SyncKey::import(string(&secret, "key"))?),
            active,
        )?;
        let next = selected_binding(binding, &route)?;
        self.install_matching_channel(ctx, binding, active, &route, key)?;
        if let Err(error) = self.persist_selected_binding(binding, &next) {
            if error != CONFLICT {
                return Err(error);
            }
            let latest = self.hub_request(ctx, "hub/selection", None)?;
            require(
                ["generation", "term", "hubId", "epoch", "hubIdentity"]
                    .iter()
                    .all(|field| latest["active"][*field] == active[*field])
                    && self.setting(BINDING)?.as_ref() == Some(&next)
                    && self
                        .channel
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|current| {
                            next["generation"] == current.generation
                                && current.deadline > Instant::now()
                        }),
                CONFLICT,
            )?;
        }
        Ok(next)
    }
    fn persist_selected_binding(&self, binding: &Value, next: &Value) -> Result<()> {
        let selected = |channel: &Channel| {
            next["generation"] == channel.generation && channel.deadline > Instant::now()
        };
        let installed = self
            .channel
            .lock()
            .unwrap()
            .clone()
            .filter(|c| selected(c))
            .ok_or(CONFLICT)?;
        let saved = if binding == next {
            self.setting(BINDING)
                .and_then(|value| require(value.as_ref() == Some(binding), CONFLICT))
        } else {
            self.save(BINDING, Some(binding), next)
        };
        if let Err(error) = saved {
            let current = self.setting(BINDING);
            if !matches!(&current, Ok(Some(value)) if value == next) {
                let mut slot = self.channel.lock().unwrap();
                if slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, &installed)) {
                    slot.take();
                }
            }
            return Err(error);
        }
        require(
            self.channel
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(selected),
            CONFLICT,
        )
    }
    pub(in crate::workspace::catalog) fn renewal_channel(
        &self,
        ctx: &Context,
        active: &Value,
        binding: &Value,
        previous: &Arc<Channel>,
    ) -> Result<Option<Arc<Channel>>> {
        if active["epoch"] != binding["epoch"]
            || active["hubId"] != binding["deviceId"]
            || active["hubIdentity"] != identity(binding)?
            || active["generation"] != previous.generation
            || binding["generation"] != previous.generation
            || active["term"].as_u64() != Some(previous.term)
        {
            return Ok(None);
        }
        let mut next = channel_with_key(active, previous.key.clone(), binding)?;
        next.fence = self.channel_fence(
            ctx,
            &next.generation,
            string(binding, "epoch"),
            string(binding, "deviceId"),
        )?;
        if previous.fence != next.fence {
            return Ok(None);
        }
        if previous.deadline > Instant::now() + Duration::from_secs(11)
            && previous.deadline <= next.deadline
        {
            return Ok(Some(previous.clone()));
        }
        Ok(Some(Arc::new(next)))
    }
    pub(in crate::workspace::catalog) fn session_revision(&self) -> Result<String> {
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        Ok(client.session().map_err(failure)?.revision)
    }
}
fn selected_binding(binding: &Value, route: &Value) -> Result<Value> {
    require(is_id(string(route, "generation")), CONFLICT)?;
    let mut next = binding.clone();
    for field in [
        "address",
        "remoteAddress",
        "serverKey",
        "deviceId",
        "displayName",
        "generation",
    ] {
        next[field] = route[field].clone();
    }
    Ok(next)
}
fn channel(active: &Value, key: SyncKey, route: &Value) -> Result<Channel> {
    channel_with_key(active, Arc::new(key), route)
}
fn channel_with_key(active: &Value, key: Arc<SyncKey>, route: &Value) -> Result<Channel> {
    let term = active["term"].as_u64().ok_or(BAD)?;
    let generation = string(active, "generation");
    require(
        term > 0
            && is_id(generation)
            && active["phase"] == "active"
            && active["hubId"] == route["deviceId"]
            && active["hubIdentity"] == identity(route)?,
        CONFLICT,
    )?;
    let remaining = number(active, "leaseUntil").saturating_sub(timestamp_ms());
    require((1..=75000).contains(&remaining), EXPIRED)?;
    Ok(Channel {
        fence: sync::HubFence::default(),
        key,
        generation: generation.into(),
        term,
        deadline: Instant::now() + Duration::from_millis(remaining.min(45000) as u64),
    })
}

#[test]
fn selected_channel_generation_is_saved_once_and_late_routes_do_not_replace_it() -> Result<()> {
    let (dir, _proof, root) = crate::workspace::tests::create()?;
    let host = super::tests::migration_host(root, &dir.path().join("settings"))?;
    let binding = json!({"role":"client","epoch":id()?,"generation":id()?,"memberGeneration":id()?,
        "deviceId":id()?,"serverKey":digest("pin"),"address":"https://example.org",
        "remoteAddress":"","displayName":"Hub"});
    host.save(BINDING, None, &binding)?;
    let mut route = binding.clone();
    route["generation"] = Value::Null;
    assert_eq!(selected_binding(&binding, &route), Err(CONFLICT));
    route["generation"] = json!("bad");
    assert_eq!(selected_binding(&binding, &route), Err(CONFLICT));
    route["generation"] = json!(id()?);
    let next = selected_binding(&binding, &route)?;
    let lease = json!({"term":2,"generation":route["generation"],"hubId":route["deviceId"],
        "phase":"active","hubIdentity":identity(&route)?,"leaseUntil":timestamp_ms()+30000});
    let key = SyncKey::derive("locally-retained", None)?;
    let active = Arc::new(channel(&lease, key, &route)?);
    *host.channel.lock().unwrap() = Some(active.clone());
    host.persist_selected_binding(&binding, &next)?;
    let revision = host.hub_revision.load(Ordering::Acquire);
    assert_eq!(host.setting(BINDING)?, Some(route.clone()));
    host.persist_selected_binding(&next, &next)?;
    assert_eq!(host.hub_revision.load(Ordering::Acquire), revision);
    assert_eq!(
        host.persist_selected_binding(&next, &binding),
        Err(CONFLICT)
    );
    assert!(Arc::ptr_eq(
        host.channel.lock().unwrap().as_ref().unwrap(),
        &active
    ));
    let mut winner = next.clone();
    winner["generation"] = json!(id()?);
    host.save(BINDING, Some(&next), &winner)?;
    assert_eq!(
        host.persist_selected_binding(&binding, &next),
        Err(CONFLICT)
    );
    assert_eq!(host.setting(BINDING)?, Some(winner));
    assert!(host.channel.lock().unwrap().is_none());
    Ok(())
}

#[cfg(test)]
#[test]
fn route_is_bound_to_account_installation_and_active_generation() -> Result<()> {
    let account = id()?;
    let device = B64.encode([1; 32]);
    let route = json!({"epoch":id()?,"serverKey":digest("pinned"),"address":"http://10.0.0.1:8787","spaceId":id()?,"displayName":"Private owner","deviceId":device});
    let scope = encode(&("header", &account, &device, identity(&route)?, [2u8; 32]))?;
    let key = SyncKey::derive("amber-cedar", None)?;
    let packet = key.seal(&scope, &encode(&route)?)?;
    let other = SyncKey::derive("bad-pass", Some(SyncKey::salt(&packet)?))?;
    assert_eq!(other.open(&scope, &packet), Err(WRONG));
    assert_eq!(key.open(b"replay", &packet), Err(WRONG));
    let opened = argument(&key.open(&scope, &packet)?)?;
    let mut lease = json!({"term":1,"generation":id()?,"hubId":device,"phase":"active","hubIdentity":identity(&opened)?,"leaseUntil":timestamp_ms()+30000});
    let first = channel(&lease, SyncKey::import(&key.export())?, &opened)?;
    let packet = first.key.seal(&first.scope("request")?, b"private")?;
    lease["term"] = json!(2);
    let next = channel(&lease, SyncKey::import(&key.export())?, &opened)?;
    assert!(next.key.open(&next.scope("request")?, &packet).is_err());
    lease["leaseUntil"] = json!(timestamp_ms() + 46500);
    let capped = channel(&lease, SyncKey::import(&key.export())?, &opened)?;
    assert!(capped.deadline <= Instant::now() + Duration::from_secs(45));
    lease["leaseUntil"] = json!(timestamp_ms() + 80000);
    assert!(matches!(
        channel(&lease, SyncKey::import(&key.export())?, &opened),
        Err(EXPIRED)
    ));
    lease["leaseUntil"] = json!(timestamp_ms() - 1);
    assert!(matches!(channel(&lease, key, &opened), Err(EXPIRED)));
    Ok(())
}

impl Host {
    pub(in crate::workspace::catalog) fn join_directory(
        &self,
        ctx: &Context,
        v: &Value,
    ) -> Result<Value> {
        require(
            matches!(
                self.options.backend.as_str(),
                "android" | "windows" | "docker"
            ) && self.setting(BINDING)?.is_none_or(|binding| {
                binding["spaceChanged"] == true
                    && binding["revoked"] != true
                    && matches!(string(v, "action"), "preview" | "merge" | "replace")
            }),
            DENIED,
        )?;
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let revision = self.hub_revision.load(Ordering::Acquire);
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let (parent, secrets, old, blank, stamp, local, initial) = {
            let stores = self.root.inner.lock().unwrap();
            let blank = super::super::synchronization::mode::empty(&stores)?;
            let counts = stores.sync_counts("")?;
            require(counts["drafts"] == 0 && counts["unknown"] == 0, CONFLICT)?;
            (
                stores.path.clone(),
                stores.secrets.clone(),
                stores.g.clone(),
                blank,
                stores.db[1].total_changes(),
                space_summary(&stores)?,
                (sync::fence(&stores.db)?, stores.sync_binding()?),
            )
        };
        let mut choice = self.preview.lock().unwrap();
        if v["action"] == "preview" {
            choice.take();
            let changed = self.setting(BINDING)?.is_some();
            let saved = if changed {
                Some(SyncKey::import(string(
                    &self.local_secret(account)?,
                    "key",
                ))?)
            } else {
                None
            };
            let (mut route, key) = self.preview_hub(ctx, string(v, "password"), saved)?;
            require(!blank || route["waiting"] != true, Error("hub_not_found"))?;
            route["localStamp"] = json!(stamp);
            route["wasBlank"] = json!(blank);
            let review = id()?;
            let result = json!({"name":route["displayName"],"summary":route["summary"],"review":review,"local":local,"blank":blank,"same":route["spaceId"]==self.space,"canPublish":!changed && matches!(self.options.backend.as_str(),"windows"|"docker")});
            *choice = Some((route, key, review));
            return Ok(result);
        }
        let (route, key, review) = choice.as_ref().ok_or(CONFLICT)?;
        require(
            v["review"] == *review
                && route["accountId"] == *account
                && route["wasBlank"] == blank
                && route["localStamp"] == stamp,
            CONFLICT,
        )?;
        let action = string(v, "action");
        let state = self.hub_request(ctx, "hub/selection", None)?;
        require(
            state["active"]["generation"] == route["generation"]
                && (state["active"]["hubId"] == route["deviceId"]
                    || state["active"].is_null() && route["waiting"] == true),
            CONFLICT,
        )?;
        let published;
        let route = if action == "publish" {
            require(
                !blank
                    && matches!(self.options.backend.as_str(), "windows" | "docker")
                    && route["spaceId"] != self.space,
                DENIED,
            )?;
            published = self.push_space(ctx, route, key, stamp)?;
            &published
        } else {
            require(
                route["waiting"] != true
                    && if blank {
                        action == "join"
                    } else {
                        matches!(action, "merge" | "replace") && route["spaceId"] != self.space
                    },
                INVALID,
            )?;
            route
        };
        let mut route = route.clone();
        route.as_object_mut().ok_or(BAD)?.remove("localStamp");
        route.as_object_mut().ok_or(BAD)?.remove("wasBlank");
        let route = &route;
        let credentials = client.session().map_err(failure)?;
        require(
            credentials.value["account"]["accountId"] == *account,
            DENIED,
        )?;
        let options = self.options.clone();
        let transport = client.transport.clone();
        let stage = Staging::new(parent.parent().ok_or(UNSAFE)?)?;
        let device = review.as_str();
        let generation;
        let admission;
        let space = string(route, "spaceId");
        {
            let root = Arc::new(Root::open(
                &stage.path,
                Intent::Join { space, device },
                secrets.clone(),
            )?);
            let host =
                Host::with_account(root.clone(), options, builtin_packages()?, Some(transport))?;
            let c = host.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
            {
                let mut state = SessionState::acquire(&c.state);
                let mut flow = Flow {
                    h: &host,
                    c,
                    ctx,
                    detail: &mut None,
                    state: &mut state,
                    stored: c.session().map_err(failure)?,
                };
                flow.save(credentials.value).map_err(failure)?;
            }
            host.store_key(key, account, "")?;
            root.prepare_sync_identity()?;
            host.save(BINDING, None, route)?;
            let drain = || -> Result<()> {
                let mut failures = 0;
                loop {
                    ctx.check_current().map_err(|_| DENIED)?;
                    let binding = host.setting(BINDING)?.ok_or(CONFLICT)?;
                    let began = Instant::now();
                    match host.sync_client(ctx, &binding, false) {
                        Ok(()) if !root.replication_pending(string(route, "epoch"))? => {
                            return Ok(());
                        }
                        Ok(()) => failures = 0,
                        Err(error @ Error("peer_unreachable")) => {
                            host.replica_lease.lock().unwrap().take();
                            require(failures < 4, error)?;
                            std::thread::sleep(Duration::from_millis(200 << failures));
                            failures += 1;
                        }
                        Err(Error("hub_lease_expired" | "cold_changed" | "sync_lease_refresh")) => {
                            host.replica_lease.lock().unwrap().take();
                            if began.elapsed() >= Duration::from_secs(5) {
                                failures = 0;
                            } else {
                                failures += 1;
                            }
                            require(failures < 3, UNAVAILABLE)?;
                        }
                        Err(error) => return Err(error),
                    }
                }
            };
            drain()?;
            if action == "merge" {
                let binding = host.setting(BINDING)?.ok_or(CONFLICT)?;
                transfer::merge_pages(self, space, &root, &binding, drain)?;
            }
            {
                let stores = root.inner.lock().unwrap();
                stores.check()?;
                let status = super::super::synchronization::mode::progress(&stores)?;
                require(
                    [
                        "pendingReceive",
                        "pendingSend",
                        "pendingMaterialization",
                        "validationFailed",
                    ]
                    .iter()
                    .all(|field| status[*field] == 0),
                    Error("sync_incomplete"),
                )?;
                let visible: i64 = stores.db[1].query_row(
                    "SELECT coalesce(max(visible_seq),0) FROM sync_cursor WHERE epoch=?",
                    [string(route, "epoch")],
                    |r| r.get(0),
                )?;
                require(
                    visible >= number(&route["summary"], "sequence"),
                    Error("sync_incomplete"),
                )?;
                generation = stores.g.clone();
            }
            admission = host.replica_lease.lock().unwrap().clone().ok_or(EXPIRED)?;
            host.close();
        }
        let prepared = PreparedJoin::inspect(&parent, &stage, &generation)?;
        let channel = &admission.channel;
        self.confirm_hub_channel(ctx, channel, route)?;
        admission.confirm()?;
        let approved = Instant::now();
        ctx.check_current().map_err(|_| DENIED)?;
        let _account = client.state.lock().unwrap();
        require(
            access.current() && client.session().map_err(failure)?.revision == credentials.revision,
            CONFLICT,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        require(
            stores.g == old
                && sync::fence(&stores.db)?[1..] == initial.0[1..]
                && stores.sync_binding()? == initial.1
                && stores.sync_counts("")?["drafts"] == 0
                && stores.sync_counts("")?["unknown"] == 0
                && stores.db[1].total_changes() == stamp
                && super::super::synchronization::mode::empty(&stores)? == blank,
            Error("space_not_empty"),
        )?;
        prepared.publish(&mut stores, || {
            ctx.check_current().map_err(|_| DENIED)?;
            require(
                access.permits(channel.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && channel.deadline > Instant::now()
                    && approved.elapsed() < Duration::from_secs(2),
                CONFLICT,
            )
        })?;
        if self.options.backend == "windows" {
            WorkspaceIndex::open(&self.options.settings)?.remember(&parent, &stores.g.space_id)?;
        }
        choice.take();
        Ok(json!({"joined":true}))
    }
}
struct PreparedFile {
    origin: PathBuf,
    destination: PathBuf,
    proof: sync::FileProof,
    hash: String,
}
impl PreparedFile {
    fn inspect(
        origin: PathBuf,
        destination: PathBuf,
        hash: &str,
        checked_by_closure: bool,
    ) -> Result<Self> {
        let path = if present(&destination)? {
            destination.clone()
        } else {
            origin
        };
        let proof = sync::proof(&open_file(&path)?)?;
        if !checked_by_closure || path == destination {
            require(recovery::hash_file(&path)?.1 == hash, CONFLICT)?;
        }
        require(sync::proof(&open_file(&path)?)? == proof, CHANGED)?;
        Ok(Self {
            origin: path,
            destination,
            proof,
            hash: hash.into(),
        })
    }
    fn install(&self) -> Result<()> {
        require(
            sync::proof(&open_file(&self.origin)?)? == self.proof,
            CHANGED,
        )?;
        if self.origin != self.destination {
            let folder = self.destination.parent().ok_or(UNSAFE)?;
            backup::ensure_dir(folder)?;
            let pin = Pin::new(folder)?;
            move_private(&self.origin, &self.destination)?;
            pin.sync()?;
        }
        Ok(())
    }
}
struct PreparedJoin {
    pending: PendingGeneration,
    files: BTreeMap<PathBuf, PreparedFile>,
    references: Vec<(PathBuf, Vec<u8>)>,
}
impl PreparedJoin {
    fn inspect(parent: &Path, stage: &Staging, generation: &Generation) -> Result<Self> {
        require(!present(&generation.directory(parent))?, CONFLICT)?;
        let db = database::connections(&generation.directory(&stage.path), false)?;
        let mut files = BTreeMap::new();
        let mut objects = db[1].prepare(
            "SELECT relative_path,content_hash FROM file_objects WHERE NOT EXISTS (SELECT 1 FROM file_payloads p WHERE p.object_id=file_objects.object_id) UNION ALL SELECT '.platform/attachments/'||sha256,sha256 FROM sparse_objects",
        )?;
        let mut rows = objects.query([])?;
        while let Some(row) = rows.next()? {
            let relative: String = row.get(0)?;
            let hash: String = row.get(1)?;
            require(relative.split('/').all(leaf) && valid_digest(&hash), UNSAFE)?;
            let destination = parent.join("files").join(&relative);
            let source = stage.path.join("files").join(&relative);
            files.insert(
                destination.clone(),
                PreparedFile::inspect(source, destination, &hash, true)?,
            );
        }
        let mut references = vec![];
        let transfers = parent.join("files/.platform/transfers");
        for file in entries(&stage.path.join("files/.platform/transfers"))? {
            let Some(name) = file.file_name().and_then(|p| p.to_str()) else {
                continue;
            };
            let destination = transfers.join(name);
            if let Some(hash) = name.strip_suffix(".ref").filter(|h| valid_digest(h)) {
                let bytes = read(&file, 512)?;
                let relative = std::str::from_utf8(&bytes).map_err(|_| UNSAFE)?;
                let path = referenced(parent, hash, relative)?;
                if let Some(target) = files.get(&path) {
                    require(target.hash == hash, CONFLICT)?;
                    references.push((destination, bytes));
                }
            } else if valid_digest(name) {
                files.insert(
                    destination.clone(),
                    PreparedFile::inspect(file.clone(), destination, name, false)?,
                );
            }
        }
        recovery::closure(&stage.path, &db[1], generation)?;
        drop(rows);
        drop(objects);
        drop(db);
        let pending = PendingGeneration::prepare(parent, stage, generation)?;
        Ok(Self {
            pending,
            files,
            references,
        })
    }
    fn publish(self, stores: &mut Stores, current: impl Fn() -> Result<()>) -> Result<()> {
        current()?;
        for file in self.files.values() {
            file.install()?;
        }
        for (reference, bytes) in self.references {
            replace(&reference, &bytes)?;
        }
        self.pending.publish(stores, || {
            for file in self.files.values() {
                require(
                    sync::proof(&open_file(&file.destination)?)? == file.proof,
                    CHANGED,
                )?;
            }
            current()
        })
    }
}
