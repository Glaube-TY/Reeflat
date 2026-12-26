use super::super::synchronization::timestamp_ms;
use super::*;
use sync::{Channel, SyncKey, hub_origin};
mod reachability;
mod transfer;
use transfer::{apply_import, check_import};

const SECRET: &str = "sync-secret";
const BINDING: &str = "sync-v1-binding";
const WRONG: Error = Error("sync_password_mismatch");
const EXPIRED: Error = Error("hub_lease_expired");
pub(super) fn failure(e: Failure) -> Error {
    match e {
        Failure::Account("authentication_required") => Error("authentication_required"),
        Failure::Account("device_revoked") => Error("device_revoked"),
        Failure::DeviceLimit => Error("device_limit_reached"),
        Failure::Api { status: 403, .. } | Failure::Account("entitlement_required") => {
            Error("entitlement_required")
        }
        Failure::Api { status: 409, .. } => Error("hub_selection_changed"),
        _ => UNAVAILABLE,
    }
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
    require(
        header["epoch"] == location["epoch"] && header["summary"].is_object(),
        BAD,
    )?;
    let route = json!({"waiting":header["waiting"],"stamp":header["stamp"],"accountId":account,"deviceId":device,"role":"client","displayName":item["displayName"],"address":client.address,"remoteAddress":client.remote_address,"serverKey":client.server_key,"spaceId":header["spaceId"],"epoch":header["epoch"],"summary":header["summary"]});
    validate_route(&route)?;
    Ok((route, key))
}
impl Flow<'_> {
    fn hub(&mut self, path: &str, body: Option<Value>) -> Result<Value> {
        let result = self.request(path, body.clone(), true);
        if matches!(result, Err(AUTH)) {
            self.current(false).map_err(failure)?;
            return self.request(path, body, true).map_err(failure);
        }
        result.map_err(failure)
    }
    pub(super) fn directory(&mut self, access: &SyncAccess) -> Result<Value> {
        let response = self.hub("hub/devices", None)?;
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
                            "id displayName platform lastSeenAt location",
                            "availableUntil currentHub online",
                        )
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
            self.probe_before_selection(ctx, active, target)?;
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
    pub fn hub_candidate(&self) -> bool {
        self.options.backend == "windows"
            && self.setting(BINDING).ok().flatten().is_some_and(|b| {
                b["role"] == "client"
                    && b["paused"] != true
                    && b["revoked"] != true
                    && self
                        .sync_access()
                        .is_ok_and(|access| access.account_id == b["accountId"])
            })
    }
    fn candidate_route(&self, binding: &Value) -> Result<Value> {
        let pin = match self.hosted_pin.get() {
            Some(pin) => pin.clone(),
            None => {
                sync::server_fingerprint(self.root.signing_identity()?.verifying_key().as_bytes())
            }
        };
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
    ) -> Result<Value> {
        let account = string(binding, "accountId");
        require(
            self.sync_access().map_err(failure)?.account_id == account,
            DENIED,
        )?;
        let device = &self.vault()?.installation;
        let epoch = string(binding, "epoch");
        let state = self.hub_request(ctx, "hub/selection", None)?;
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
                let (mut route, _) =
                    self.preview_hub(ctx, "", Some(SyncKey::import(string(&secret, "key"))?))?;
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
                    self.flush_hosted(binding)?;
                    let cut = self.root.inner.lock().unwrap().verified_cut(epoch)?;
                    let staged = self.hub_request(
                        ctx,
                        "hub/selection/stage",
                        Some(json!({"generation":selection["generation"],"digest":cut})),
                    )?;
                    let key = SyncKey::import(string(&self.local_secret(account)?, "key"))?;
                    self.install_channel(&staged["active"], key, &self.candidate_route(binding)?)?;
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
                self.sync_client(ctx, binding, true)?;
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
    pub(in crate::workspace::catalog) fn hub_request(
        &self,
        ctx: &Context,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        let c = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let mut state = c.state.lock().unwrap();
        let access = self.sync_access().map_err(failure)?;
        let stored = c.session().map_err(failure)?;
        let mut flow = Flow {
            h: self,
            c,
            ctx,
            state: &mut state,
            detail: &mut None,
            stored,
        };
        let response = flow.hub(path, body)?;
        require(access.current(), DENIED)?;
        Ok(response)
    }
    pub(in crate::workspace::catalog) fn writer_confirmation(
        &self,
        query: String,
    ) -> Result<impl Fn() -> Result<()>> {
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let session = client.session().map_err(failure)?;
        let access = self.sync_access().map_err(failure)?;
        let path = format!("/api/reeflat/{query}");
        Ok(move || {
            require(access.current(), DENIED)?;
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
            require(
                access.current() && response.status == 200 && response.bytes.len() <= 1024,
                DENIED,
            )?;
            match argument(&response.bytes)?["admitted"].as_bool() {
                Some(true) => Ok(()),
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
                let old = SyncKey::derive(string(v, "currentPassword"), raw.get(..16))
                    .map_err(|_| WRONG)?;
                require(old.export() == saved, WRONG)?;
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
    fn install_channel(&self, active: &Value, key: SyncKey, route: &Value) -> Result<()> {
        let next = channel(active, key, route)?;
        let mut slot = self.channel.lock().unwrap();
        require(
            slot.as_ref().is_none_or(|c| {
                c.term < next.term || c.term == next.term && c.generation == next.generation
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
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        require(binding["accountId"] == *account, DENIED)?;
        let secret = self.local_secret(account)?;
        let key = SyncKey::import(string(&secret, "key"))?;
        let vault = self.vault()?;
        let route = self.candidate_route(binding)?;
        require(route["serverKey"] == binding["serverKey"], CONFLICT)?;
        let identity = identity(&route)?;
        self.advertise(ctx, &route)?;
        let device = &vault.installation;
        if self.channel.lock().unwrap().is_none() {
            self.sync_credentials(ctx, false)?;
        }
        let mut selection = self.hub_request(ctx, "hub/selection", None)?["selection"].take();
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
            selection = self.hub_request(
                ctx,
                "hub/selection",
                Some(json!({"previous":"","generation":id()?,"hubId":device})),
            )?["selection"]
                .take();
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
        self.install_channel(&active["active"], key, &route)
    }
    pub fn sealed_header(&self, challenge: &[u8]) -> Result<sync::Response> {
        require(challenge.len() == 32, DENIED)?;
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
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
            &encode(&json!({"waiting":waiting,"stamp":s.db[1].total_changes(),"spaceId":self.space,"epoch":binding["epoch"],"summary":summary}))?,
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
        let access = self.sync_access().map_err(failure)?;
        let selection = self.hub_request(ctx, "hub/selection", None)?;
        let active = &selection["active"];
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
        let account = string(binding, "accountId");
        let secret = self.local_secret(account)?;
        let state = self.hub_request(ctx, "hub/selection", None)?;
        let active = &state["active"];
        if active.is_object() && active["epoch"] != binding["epoch"] {
            self.channel.lock().unwrap().take();
            return Err(Error("hub_space_changed"));
        }
        let (route, key) =
            self.preview_hub(ctx, "", Some(SyncKey::import(string(&secret, "key"))?))?;
        self.install_matching_channel(binding, active, &route, key)?;
        let mut next = binding.clone();
        for field in [
            "address",
            "remoteAddress",
            "serverKey",
            "deviceId",
            "displayName",
        ] {
            next[field] = route[field].clone();
        }
        if &next != binding {
            self.save(BINDING, Some(binding), &next)?;
        }
        Ok(next)
    }
}
fn channel(active: &Value, key: SyncKey, route: &Value) -> Result<Channel> {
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
        key: Arc::new(key),
        generation: generation.into(),
        term,
        deadline: Instant::now() + Duration::from_millis(remaining.min(45000) as u64),
    })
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
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let (parent, secrets, old, blank, stamp, local) = {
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
        let space = string(route, "spaceId");
        {
            let root = Arc::new(Root::open(
                &stage.path,
                Intent::Join { space, device },
                secrets.clone(),
            )?);
            let host =
                Host::with_account(root.clone(), options, builtin_packages()?, Some(transport))?;
            generation = root.generation();
            let c = host.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
            {
                let mut state = c.state.lock().unwrap();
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
            host.sync_client(ctx, route, false)?;
            if action == "merge" {
                let batches = self.import_batches(space)?;
                let binding = host.setting(BINDING)?.ok_or(CONFLICT)?;
                check_import(&root, &batches)?;
                for (_, changes) in &batches {
                    for blob in changes.iter().flat_map(|change| &change.blobs) {
                        root.store_sync_object(blob, self.root.sync_object(blob)?)?;
                    }
                }
                apply_import(&root, &binding, batches, || {
                    ctx.check_current().map_err(|_| DENIED)?;
                    host.sync_client(ctx, &binding, false)
                })?;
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
                recovery::references(&stores.path, &stores.db[1])?;
            }
            host.close();
        }
        ctx.check_current().map_err(|_| DENIED)?;
        let _account = client.state.lock().unwrap();
        require(
            access.current() && client.session().map_err(failure)?.revision == credentials.revision,
            CONFLICT,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        require(
            stores.g == old
                && stores.db[1].total_changes() == stamp
                && super::super::synchronization::mode::empty(&stores)? == blank,
            Error("space_not_empty"),
        )?;
        commit_candidate(&mut stores, &stage, generation)?;
        if self.options.backend == "windows" {
            WorkspaceIndex::open(&self.options.settings)?.remember(&parent, &stores.g.space_id)?;
        }
        choice.take();
        Ok(json!({"joined":true}))
    }
}
fn commit_candidate(stores: &mut Stores, stage: &Staging, generation: Generation) -> Result<()> {
    let parent = stores.path.clone();
    let next = generation.directory(&parent);
    require(!present(&next)?, CONFLICT)?;
    let db = database::connections(&generation.directory(&stage.path), false)?;
    for object in database::rows(
        &db[1],
        "SELECT relative_path FROM file_objects UNION SELECT '.platform/attachments/'||sha256 AS relative_path FROM sparse_objects",
    )? {
        let relative = string(&object, "relative_path");
        require(relative.split('/').all(leaf), UNSAFE)?;
        let path = parent.join("files").join(relative);
        let folder = path.parent().ok_or(UNSAFE)?;
        backup::ensure_dir(folder)?;
        let pin = Pin::new(folder)?;
        if !present(&path)? {
            fs::rename(stage.path.join("files").join(relative), &path)?;
        }
        pin.sync()?;
    }
    for file in entries(&stage.path.join("files/.platform/transfers"))? {
        let Some(hash) = file
            .file_name()
            .and_then(|p| p.to_str())
            .filter(|h| valid_digest(h))
        else {
            continue;
        };
        let dest = parent.join("files/.platform/transfers").join(hash);
        if !present(&dest)? {
            fs::rename(&file, &dest)?;
        }
        require(recovery::hash_file(&dest)?.1 == hash, CONFLICT)?;
    }
    recovery::references(&parent, &db[1])?;
    drop(db);
    publish_join(stores, &stage.path, generation)?;
    Ok(())
}
