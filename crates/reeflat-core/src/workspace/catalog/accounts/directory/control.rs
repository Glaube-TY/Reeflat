use super::*;

const STALE_MODE: Error = Error("hub_selection_changed");
const MODE_FIELDS: &str =
    "expectedMode expectedTerm requestId targetMode generation hubId digest offline";

fn intent_term(intent: &Value) -> Result<u64> {
    let expected = string(intent, "expectedMode");
    let target = string(intent, "targetMode");
    let term = string(intent, "expectedTerm")
        .parse::<u64>()
        .map_err(|_| INVALID)?;
    require(
        shape(intent, MODE_FIELDS, "")
            && MODE_FIELDS
                .split_whitespace()
                .all(|key| intent[key].is_string())
            && matches!(expected, "none" | "hub" | "bucket")
            && matches!(target, "hub" | "bucket")
            && expected != target
            && term <= (1u64 << 53) - 3
            && term.to_string() == string(intent, "expectedTerm")
            && is_id(string(intent, "requestId"))
            && is_id(string(intent, "generation"))
            && valid_digest(string(intent, "digest"))
            && intent["offline"] == "false"
            && if target == "hub" {
                installation_id(string(intent, "hubId"))
            } else {
                intent["hubId"] == ""
            },
        INVALID,
    )?;
    Ok(term)
}

fn matches_transition(action: &str, intent: &Value, term: u64, live: &Value) -> bool {
    let pending = &live["pending"];
    if action == "commit" {
        let target = &live[string(intent, "targetMode")];
        live["term"] == term + 2
            && live["mode"] == intent["targetMode"]
            && pending.is_null()
            && target["generation"] == intent["generation"]
            && if intent["targetMode"] == "hub" {
                target["hubId"] == intent["hubId"] && target["head"] == intent["digest"]
            } else {
                target["digest"] == intent["digest"]
            }
    } else if live["term"] != term + 1 || live["mode"] != intent["expectedMode"] {
        false
    } else if action == "cancel" {
        pending.is_null()
    } else {
        pending["initiatedBy"] == live["installationId"]
            && pending["memberGen"] == live["memberGen"]
            && pending["expectedTerm"] == term
            && pending["offline"] == false
            && pending["notBefore"].is_u64()
            && pending["expiresAt"].is_u64()
            && number(pending, "expiresAt") > number(pending, "notBefore")
            && [
                "expectedMode",
                "requestId",
                "targetMode",
                "generation",
                "hubId",
                "digest",
            ]
            .iter()
            .all(|key| pending[*key] == intent[*key])
    }
}

impl sync::HubFence {
    pub(super) fn from_mode(live: &Value) -> Result<Self> {
        Ok(Self {
            mode_term: live["term"].as_u64().ok_or(BAD)?,
            member_gen: live["memberGen"].as_u64().ok_or(BAD)?,
        })
    }
}
impl Host {
    pub(in crate::workspace::catalog) fn cloud_mode(&self, ctx: &Context) -> Result<Value> {
        let access = self.sync_access().map_err(failure)?;
        let mut live = self.directory_request(ctx, "sync/mode", None, Some(&access.account_id))?;
        require(
            access.current()
                && live["term"].is_u64()
                && live["memberGen"].is_u64()
                && live["candidates"].is_array()
                && live
                    .get("pending")
                    .is_some_and(|p| p.is_null() || p.is_object())
                && match string(&live, "mode") {
                    "none" => live["hub"].is_null() && live["bucket"].is_null(),
                    "bucket" => {
                        live["hub"].is_null()
                            && is_id(string(&live["bucket"], "generation"))
                            && valid_digest(string(&live["bucket"], "digest"))
                    }
                    "hub" => {
                        live["bucket"].is_null()
                            && (live["pending"].is_object()
                                || installation_id(string(&live["hub"], "hubId"))
                                    && is_id(string(&live["hub"], "epoch"))
                                    && is_id(string(&live["hub"], "generation"))
                                    && valid_digest(string(&live["hub"], "head"))
                                    && live["hub"]["leaseUntil"].is_u64())
                    }
                    _ => false,
                },
            BAD,
        )?;
        access.observe(sync::HubFence::from_mode(&live)?)?;
        live["installationId"] = json!(self.vault()?.installation);
        live["accountId"] = json!(access.account_id);
        Ok(live)
    }

    pub(in crate::workspace::catalog) fn cloud_transition(
        &self,
        ctx: &Context,
        action: &str,
        intent: &Value,
        members: u64,
    ) -> Result<Value> {
        let path = match action {
            "handover" => "sync/mode/handover",
            "commit" => "sync/mode/commit",
            "cancel" => "sync/mode/cancel",
            _ => return Err(INVALID),
        };
        let term = intent_term(intent)?;
        let access = self.sync_access().map_err(failure)?;
        if action == "commit" && intent["targetMode"] == "hub" {
            require(intent["hubId"] == self.vault()?.installation, DENIED)?;
        }
        let before = self.cloud_mode(ctx)?;
        require(
            before["memberGen"] == members
                && before["accountId"] == access.account_id
                && if action == "handover" {
                    before["pending"].is_null()
                        && before["mode"] == intent["expectedMode"]
                        && before["term"] == term
                } else {
                    matches_transition("handover", intent, term, &before)
                },
            STALE_MODE,
        )?;
        let response =
            self.directory_request(ctx, path, Some(intent.clone()), Some(&access.account_id));
        if let Err(error) = response
            && (error != UNAVAILABLE || action == "cancel")
        {
            return Err(error);
        }
        let live = self.cloud_mode(ctx)?;
        require(
            access.current() && live["accountId"] == access.account_id,
            DENIED,
        )?;
        if live["memberGen"] != members || !matches_transition(action, intent, term, &live) {
            return Err(response.err().unwrap_or(STALE_MODE));
        }
        Ok(live)
    }

    fn mode_binding(&self) -> Result<Value> {
        let binding = self.setting(BINDING)?.ok_or(MISSING)?;
        require(binding["revoked"] != true, Error("device_revoked"))?;
        require(
            binding["accountId"] == self.sync_access().map_err(failure)?.account_id
                && binding["role"] == "hub"
                && binding["paused"] != true,
            DENIED,
        )?;
        Ok(binding)
    }

    pub(in crate::workspace::catalog) fn publish_mode_cut(
        &self,
        ctx: &Context,
        epoch: &str,
        cut: &str,
        request_id: &str,
    ) -> Result<Value> {
        require(
            is_id(epoch) && is_id(request_id) && valid_digest(cut),
            INVALID,
        )?;
        let binding = self.mode_binding()?;
        let account = string(&binding, "accountId");
        let state = self.directory_request(ctx, "hub/selection", None, Some(account))?;
        let active = &state["active"];
        require(
            active["phase"] == "active"
                && state["selection"] == *active
                && active["hubId"] == self.vault()?.installation
                && active["epoch"] == epoch
                && binding["epoch"] == epoch
                && active["hubIdentity"] == identity(&binding)?,
            STALE_MODE,
        )?;
        let renewed = self.directory_request(
            ctx,
            "hub/selection/activate",
            Some(json!({"generation":active["generation"],"digest":active["baseline"]})),
            Some(account),
        )?;
        require(
            renewed["active"]["generation"] == active["generation"],
            STALE_MODE,
        )?;
        let live = self.cloud_mode(ctx)?;
        require(
            live["pending"].is_null()
                && live["accountId"] == account
                && live["hub"]["generation"] == active["generation"]
                && number(&live["hub"], "leaseUntil") > timestamp_ms(),
            STALE_MODE,
        )?;
        let signer = self.enroll_hub_writer(ctx, account, &live)?;
        self.verify_restored_writer(ctx, account, sync::HubFence::from_mode(&live)?, &signer)?;
        if live["hub"]["head"] == cut {
            return Ok(live);
        }
        let version = active["version"].as_u64().ok_or(BAD)?;
        let claim = json!({"requestId":request_id,"generation":active["generation"],"version":version.to_string(),"digest":cut});
        let response =
            self.directory_request(ctx, "hub/selection/publish", Some(claim), Some(account));
        if let Err(error) = response
            && error != UNAVAILABLE
        {
            return Err(error);
        }
        let after = self.cloud_mode(ctx)?;
        require(
            after["accountId"] == account
                && after["term"] == live["term"]
                && after["memberGen"] == live["memberGen"]
                && after["pending"].is_null()
                && after["hub"]["generation"] == active["generation"]
                && after["hub"]["head"] == cut
                && number(&after["hub"], "leaseUntil") > timestamp_ms(),
            STALE_MODE,
        )?;
        Ok(after)
    }

    pub(in crate::workspace::catalog) fn offer_mode_hub(
        &self,
        ctx: &Context,
        epoch: &str,
    ) -> Result<Value> {
        require(
            is_id(epoch) && matches!(self.options.backend.as_str(), "windows" | "docker"),
            INVALID,
        )?;
        let access = self.sync_access().map_err(failure)?;
        if let Some(binding) = self.setting("bucket-binding")? {
            require(binding["revoked"] != true, Error("device_revoked"))?;
            require(binding["accountId"] == access.account_id, DENIED)?;
        }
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
            self.preparing_hub.store(false, Ordering::Release);
        }
        let route = self.candidate_route(&json!({"accountId":access.account_id,"epoch":epoch}))?;
        let expected = identity(&route)?;
        self.advertise(ctx, &route)?;
        let live = self.cloud_mode(ctx)?;
        require(
            access.current()
                && live["accountId"] == access.account_id
                && array(&live, "candidates").iter().any(|peer| {
                    peer["id"] == live["installationId"]
                        && peer["epoch"] == epoch
                        && peer["identity"] == expected
                }),
            UNAVAILABLE,
        )?;
        Ok(live)
    }

    pub(in crate::workspace::catalog) fn stop_mode_hub(&self) {
        self.channel.lock().unwrap().take();
        self.replica_lease.lock().unwrap().take();
        self.authority.lock().unwrap().take();
        self.preview.lock().unwrap().take();
        self.listener_changed();
    }

    pub(in crate::workspace::catalog) fn mode_hub_binding(
        &self,
        ctx: &Context,
        epoch: &str,
        generation: &str,
        password: &str,
    ) -> Result<Value> {
        require(
            is_id(epoch) && is_id(generation) && !password.is_empty(),
            INVALID,
        )?;
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        for name in [BINDING, "bucket-binding"] {
            if let Some(binding) = self.setting(name)?.filter(Value::is_object) {
                require(binding["revoked"] != true, Error("device_revoked"))?;
                require(binding["accountId"] == *account, DENIED)?;
            }
        }
        self.sync_credentials(ctx, false)?;
        let state = self.directory_request(ctx, "hub/selection", None, Some(account))?;
        let active = &state["active"];
        require(
            active["phase"] == "active"
                && state["selection"] == *active
                && active["epoch"] == epoch
                && active["generation"] == generation,
            STALE_MODE,
        )?;
        let (binding, key) = if active["hubId"] == self.vault()?.installation {
            require(
                matches!(self.options.backend.as_str(), "windows" | "docker"),
                DENIED,
            )?;
            let binding = json!({"role":"hub","accountId":account,"serverKey":self.candidate_pin()?,"epoch":epoch,"issuer":reeflat_contract::account::ISSUER});
            require(identity(&binding)? == active["hubIdentity"], STALE_MODE)?;
            (binding, SyncKey::derive(password, None)?)
        } else {
            let (route, key) = self.preview_selected_hub(ctx, password, None, active)?;
            require(
                route["epoch"] == epoch
                    && route["spaceId"] == self.space
                    && route["accountId"] == *account
                    && route["generation"] == generation,
                STALE_MODE,
            )?;
            (route, key)
        };
        let current = self.cloud_mode(ctx)?;
        require(
            access.current()
                && current["accountId"] == *account
                && current["pending"].is_null()
                && current["hub"]["generation"] == generation
                && current["hub"]["epoch"] == epoch,
            STALE_MODE,
        )?;
        let prior = self.local_secret(account)?;
        self.store_key(&key, account, string(&prior, "remoteAddress"))?;
        Ok(binding)
    }

    pub(in crate::workspace::catalog) fn start_mode_hub(&self, ctx: &Context) -> Result<()> {
        let binding = self.setting(BINDING)?.ok_or(MISSING)?;
        require(binding["revoked"] != true, Error("device_revoked"))?;
        require(
            binding["paused"] != true
                && binding["accountId"] == self.sync_access().map_err(failure)?.account_id,
            DENIED,
        )?;
        match string(&binding, "role") {
            "hub" => {
                self.activate_hosted_hub()?;
                self.publish_directory(ctx, &binding)
            }
            "client" => self.resolve_directory(ctx, &binding).map(drop),
            _ => Err(CONFLICT),
        }
    }

    pub(in crate::workspace::catalog) fn verify_hub_password(&self, password: &str) -> Result<()> {
        let binding = self.mode_binding()?;
        let secret = self.local_secret(string(&binding, "accountId"))?;
        let saved = string(&secret, "key");
        let raw = B64.decode(saved).map_err(|_| BAD)?;
        let key = SyncKey::derive(password, raw.get(..16)).map_err(|_| WRONG)?;
        require(key.export() == saved, WRONG)
    }

    pub(in crate::workspace::catalog) fn change_hub_password(
        &self,
        ctx: &Context,
        current: &str,
        next: &str,
    ) -> Result<()> {
        require(
            !current.is_empty() && current != next && (8..=1024).contains(&next.len()),
            INVALID,
        )?;
        let binding = self.mode_binding()?;
        let secret = self.local_secret(string(&binding, "accountId"))?;
        require(!string(&secret, "key").is_empty(), WRONG)?;
        self.configure_sync(ctx, &json!({"password":next,"currentPassword":current,"remoteAddress":string(&secret,"remoteAddress")}))
    }
}
