use super::*;
impl Host {
    pub(super) fn relay_status(&self, s: &Value) -> Result<Value> {
        let active = string(s, "phase") == "ready";
        let paused = s["paused"] == true;
        let plan = self.setting("sync-mode-switch")?.unwrap_or_default();
        let mode = if self.setting(BINDING)?.is_some() {
            "hub"
        } else if active {
            "s3"
        } else {
            ""
        };
        let expired = active && !paused && now() - number(s, "verifiedAt") > 604800;
        let mut r = json!({"state":if paused||!active{"saved_local"}else if expired{"needs_attention"}else if s.get("lastChecked").is_some(){"relayed"}else{"waiting"},"mode":mode,"acceleration":s["noAcceleration"]!=true,"paused":paused,"administrator":active&&s["admission"]["administrator"]["deviceId"]==self.device,"phase":string(s,"phase")});
        if expired {
            r["code"] = json!("peer_entitlement_refresh_required")
        }
        for key in ["location", "lastChecked"] {
            if let Some(value) = s.get(key) {
                r[key] = value.clone()
            }
        }
        if !string(&plan, "stage").is_empty() {
            r["switchTarget"] = plan["target"].clone();
            r["switchStage"] = plan["stage"].clone()
        }
        Ok(r)
    }
    fn relay_secret(&self, key: &str, plain: &[u8]) -> Result<Value> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let scope = format!("s3-relay:{key}:{}:{}", self.space, self.device);
        Ok(json!(STANDARD.encode(s.secrets.protect(&scope, plain)?)))
    }
    fn relay_open(&self, saved: &Value, key: &str) -> Result<Vec<u8>> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let scope = format!("s3-relay:{key}:{}:{}", self.space, self.device);
        s.secrets.unprotect(
            &scope,
            &STANDARD.decode(string(saved, key)).map_err(|_| BAD)?,
        )
    }
    fn relay_client(&self, s: &Value) -> Result<S3> {
        let mut secret = self.relay_open(s, "credentials")?;
        let parsed = argument(&secret);
        secret.fill(0);
        S3::new(&s["location"], &parsed?)
    }
    fn new_member(
        &self,
        scope: PeerScope,
        account: &str,
        device: &str,
        public: String,
    ) -> Result<SignedMember> {
        self.root.sign_member(PeerMember {
            scope,
            account_id: account.into(),
            device_id: device.into(),
            public_key: public,
            generation: id()?,
            stream_id: id()?,
            revision: Sequence(1),
            revoked: false,
        })
    }
    pub(super) fn relay(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        require(
            shape(
                v,
                "context",
                "location credentials paused password recovery code fileId fingerprint branchId requestId mode enabled deviceId peerAddress planId sealPending",
            ) && matches!(string(v, "mode"), "" | "s3" | "none" | "hub")
                && string(v, "password").len() <= 1024
                && string(v, "code").len() <= 8192,
            INVALID,
        )?;
        if op.starts_with("mode-") {
            return self.mode(op, v);
        }
        let previous = self.setting(RELAY)?;
        let mut s = previous.clone().unwrap_or(json!({}));
        let ready = s["phase"] == "ready";
        let mut result = None;
        let password = string(v, "password");
        let device = string(v, "deviceId");
        if matches!(op, "configure" | "initialize" | "join" | "test") && v.get("location").is_some()
        {
            require(!ready || s["location"] == v["location"], CONFLICT)?;
            if !v["credentials"].is_null() {
                S3::new(&v["location"], &v["credentials"])?;
                let mut plain = encode(&v["credentials"])?;
                s["credentials"] = self.relay_secret("credentials", &plain)?;
                plain.fill(0);
                s["location"] = v["location"].clone()
            } else {
                require(s["location"] == v["location"], INVALID)?
            }
        }
        match op {
            "read" => return self.relay_status(&s),
            "configure" => {
                self.relay_client(&s)?;
            }
            "test" | "check" | "refresh" => {
                if op != "test" && s["paused"] == true {
                    return self.relay_status(&s);
                }
                self.relay_client(&s)?.list("")?;
                if op == "test" {
                    return self.relay_status(&s);
                }
                if ready && now() - number(&s, "verifiedAt") > 604800 {
                    self.sync_credentials(ctx, false)?;
                    s["verifiedAt"] = json!(now())
                }
                if ready {
                    self.transfer_relay(ctx, &mut s)?
                }
                s["lastChecked"] = json!(utc()?)
            }
            "pause" => s["paused"] = json!(v["paused"].as_bool().ok_or(INVALID)?),
            "acceleration" => s["noAcceleration"] = json!(!v["enabled"].as_bool().ok_or(INVALID)?),
            "device-code" => return Ok(json!(B64.encode(encode(&json!({"identity":self.device_proof(true)?,"platform":self.options.backend,"name":""}))?))),
            "initialize" | "join" => {
                require(!ready && self.setting(BINDING)?.is_none(), CONFLICT)?;
                let client = self.relay_client(&s)?;
                let access = self.sync_access().map_err(|_| DENIED)?;
                let identity = self.device_proof(true)?;
                let public = B64.decode(string(&identity, "publicKey")).map_err(|_| BAD)?;
                let mut master = [0; 32];
                let mut invite;
                let scope;
                if op == "initialize" {
                    require(client.list("")?.is_empty() && string(v, "recovery").is_empty(), CONFLICT)?;
                    let credential = self.sync_credentials(ctx, false)?;
                    scope = PeerScope::new(&self.space, &id()?)?;
                    getrandom::fill(&mut master).map_err(|_| BAD)?;
                    let member = self.new_member(scope.clone(), &access.account_id, &self.device, STANDARD.encode(&public))?;
                    let mut trust = json!(scope);
                    trust["accountId"] = json!(access.account_id);
                    trust["issuer"] = json!(reeflat_contract::account::ISSUER);
                    trust["entitlementKey"] = credential["key"].clone();
                    trust["administrator"] = json!(STANDARD.encode(&public));
                    invite = json!({"trust":trust,"administrator":member,"member":member});
                    let keys = RelayKeys::new(&master, &self.space, &scope.mode_epoch)?;
                    if !password.is_empty() {
                        invite["passwordWrapped"] = json!(STANDARD.encode(keys.wrap(&master, password)?))
                    }
                    let baseline = self.root.pending_batches(&scope.mode_epoch)?;
                    require(baseline.is_empty(), CONFLICT)?;
                    let record = encode(&invite)?;
                    let checkpoint = digest(&record);
                    member.store(&client, &keys)?;
                    client.put(&keys, "checkpoint", &format!("checkpoints/{checkpoint}.enc"), &record)?;
                    invite["checkpoint"] = json!(checkpoint);
                } else {
                    invite = argument(&B64.decode(string(v, "code")).map_err(|_| INVALID)?)?;
                    let trust = &invite["trust"];
                    scope = serde_json::from_value(trust.clone())?;
                    require(scope.space_id == self.space && trust["accountId"] == access.account_id, DENIED)?;
                    let admin = STANDARD.decode(string(trust, "administrator")).map_err(|_| BAD)?;
                    for field in ["administrator", "member"] {
                        let record: SignedMember = serde_json::from_value(invite[field].clone())?;
                        record.check(&scope, &admin)?;
                        require(
                            !record.member.revoked && record.member.account_id == access.account_id && if field == "member" { record.member.device_id == self.device && record.member.public_key == STANDARD.encode(&public) } else { record.member.public_key == trust["administrator"] },
                            DENIED,
                        )?;
                    }
                    let recovery = string(v, "recovery");
                    require(password.is_empty() != recovery.is_empty(), INVALID)?;
                    master = if password.is_empty() { RelayKeys::recover(recovery)? } else { RelayKeys::unwrap(&STANDARD.decode(string(&invite, "passwordWrapped")).map_err(|_| BAD)?, password, &self.space, &scope.mode_epoch)? };
                    let checkpoint = string(&invite, "checkpoint");
                    require(valid_digest(checkpoint), INVALID)?;
                    let keys = RelayKeys::new(&master, &self.space, &scope.mode_epoch)?;
                    let record = client.fetch(&keys, "checkpoint", &format!("checkpoints/{checkpoint}.enc"), None)?;
                    require(digest(&record) == checkpoint && argument(&record)?["trust"] == *trust, DENIED)?;
                    self.sync_credentials(ctx, false)?;
                }
                s["epoch"] = json!(scope.mode_epoch);
                s["master"] = self.relay_secret("master", &master)?;
                master.fill(0);
                s["admission"] = invite;
                s["phase"] = json!("ready");
                s["verifiedAt"] = json!(now());
                s["lastChecked"] = json!(utc()?);
                for key in ["member", "administrator"] {
                    let record = s["admission"][key].clone();
                    let name = string(&record, "deviceId").to_owned();
                    s["members"][name] = record
                }
            }
            "members" => {
                let rows = s["members"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
                return Ok(Value::Array(rows));
            }
            "address" => {
                require(ready && device != self.device && s["members"][device]["revoked"] == false && v["peerAddress"].is_object(), DENIED)?;
                s["peerAddresses"][device] = v["peerAddress"].clone()
            }
            "resolve-note" => return Err(Error("protocol_version")),
            "approve" | "revoke" | "recovery" => {
                require(ready && s["admission"]["administrator"]["deviceId"] == self.device, DENIED)?;
                let mut master: [u8; 32] = self.relay_open(&s, "master")?.try_into().map_err(|_| BAD)?;
                if op == "recovery" {
                    let recovery = RelayKeys::recovery(&master);
                    master.fill(0);
                    return Ok(json!(recovery));
                }
                let keys = RelayKeys::new(&master, &self.space, string(&s, "epoch"))?;
                master.fill(0);
                let client = self.relay_client(&s)?;
                let access = self.sync_access().map_err(|_| DENIED)?;
                require(s["admission"]["trust"]["accountId"] == access.account_id, DENIED)?;
                let record = if op == "revoke" {
                    require(device != self.device, DENIED)?;
                    let mut record: SignedMember = serde_json::from_value(s["members"][device].clone())?;
                    record.member.revoked = true;
                    record.member.revision.0 += 1;
                    self.root.sign_member(record.member)?
                } else {
                    let code = argument(&B64.decode(string(v, "code")).map_err(|_| INVALID)?)?;
                    let mut identity = code["identity"].clone();
                    let sig = B64.decode(string(&identity, "signature")).map_err(|_| INVALID)?;
                    identity.as_object_mut().ok_or(INVALID)?.remove("signature");
                    let public = B64.decode(string(&identity, "publicKey")).map_err(|_| INVALID)?;
                    super::super::sync::verify_signature(&public, &device_bytes(&identity)?, &sig)?;
                    let target = string(&identity, "deviceId");
                    require(identity["format"] == 1 && identity["kind"] == "device-identity" && identity["algorithm"] == "Ed25519" && is_id(target) && s["members"][target].is_null() && s["members"].as_object().is_some_and(|m| m.len() < 128), DENIED)?;
                    let member = self.new_member(serde_json::from_value(s["admission"]["trust"].clone())?, &access.account_id, target, STANDARD.encode(public))?;
                    let mut invite = s["admission"].clone();
                    invite["member"] = json!(member);
                    result = Some(json!(B64.encode(encode(&invite)?)));
                    member
                };
                record.store(&client, &keys)?;
                s["members"][&record.member.device_id] = json!(record)
            }
            _ => return Err(INVALID),
        }
        ctx.check_current().map_err(|_| DENIED)?;
        self.save(RELAY, previous.as_ref(), &s)?;
        result.map_or_else(|| self.relay_status(&s), Ok)
    }
}
impl Host {
    fn transfer_relay(&self, ctx: &Context, s: &mut Value) -> Result<()> {
        let client = self.relay_client(s)?;
        let mut master = self.relay_open(s, "master")?;
        let epoch = string(s, "epoch");
        let keys = RelayKeys::new(&master, &self.space, epoch)?;
        master.fill(0);
        let source = &s["admission"]["trust"];
        let trust = sync::PeerTrust {
            scope: PeerScope::new(&self.space, epoch)?,
            administrator: STANDARD
                .decode(string(source, "administrator"))
                .map_err(|_| BAD)?,
            account: string(source, "accountId").into(),
            verified_at: number(s, "verifiedAt"),
            paused: s["paused"] == true,
        };
        let mut members = BTreeMap::<String, SignedMember>::new();
        for key in client.list("members")? {
            ctx.check_current().map_err(|_| DENIED)?;
            let raw = client.fetch(&keys, "member", &key, None)?;
            let record: SignedMember = serde_json::from_slice(&raw)?;
            record.check(&trust.scope, &trust.administrator)?;
            let m = &record.member;
            require(
                m.account_id == trust.account
                    && key
                        == format!(
                            "members/{}/{:020}-{}.enc",
                            m.device_id,
                            m.revision.0,
                            keys.opaque("member", &Sha256::digest(&raw))?
                        ),
                DENIED,
            )?;
            if let Some(prev) = members.get(&m.device_id) {
                require(
                    m.revision.0 > prev.member.revision.0
                        && !prev.member.revoked
                        && m.generation == prev.member.generation
                        && m.public_key == prev.member.public_key,
                    CONFLICT,
                )?;
            }
            members.insert(m.device_id.clone(), record);
        }
        require(members.len() <= 128, DENIED)?;
        for (device, prior) in s["members"].as_object().ok_or(BAD)? {
            let current = members.get(device).ok_or(DENIED)?;
            let previous: SignedMember = serde_json::from_value(prior.clone())?;
            require(
                current.member.revision.0 >= previous.member.revision.0
                    && (current.member.revision.0 != previous.member.revision.0
                        || current.signature == previous.signature),
                DENIED,
            )?;
        }
        let own = members.get(&self.device).ok_or(DENIED)?;
        require(
            !own.member.revoked && own.member.generation == s["admission"]["member"]["generation"],
            DENIED,
        )?;
        let ms = timestamp_ms();
        let stream = |member| sync::RelayStream {
            trust: &trust,
            member,
            s3: &client,
            keys: &keys,
        };
        ctx.check_current().map_err(|_| DENIED)?;
        stream(own).flush(&self.root, ms)?;
        for record in members
            .values()
            .filter(|v| !v.member.revoked && v.member.device_id != self.device)
        {
            for _ in 0..16 {
                ctx.check_current().map_err(|_| DENIED)?;
                match stream(record).receive(&self.root, ms, |_| None) {
                    Ok(events) if !events.is_empty() => continue,
                    Ok(_) | Err(Error("peer_waiting_dependency")) => break,
                    Err(e) => return Err(e),
                }
            }
        }
        s["members"] = json!(members);
        Ok(())
    }
    pub(super) fn renew_relay(
        &self,
        s: &mut Value,
        epoch: &str,
        access: &SyncAccess,
    ) -> Result<()> {
        require(
            s["admission"]["administrator"]["deviceId"] == self.device
                && s["admission"]["trust"]["accountId"] == access.account_id
                && access.current(),
            DENIED,
        )?;
        let scope = PeerScope::new(&self.space, epoch)?;
        let mut member: SignedMember =
            serde_json::from_value(s["admission"]["administrator"].clone())?;
        member.member.scope = scope;
        member.member.generation = epoch.into();
        member.member.stream_id = epoch.into();
        member.member.revision = Sequence(1);
        let member = self.root.sign_member(member.member)?;
        let mut trust = s["admission"]["trust"].clone();
        trust["modeEpoch"] = json!(epoch);
        let mut invite = json!({"trust":trust,"administrator":member,"member":member});
        let prefix = string(&s["location"], "prefix");

        let mut location = s["location"].clone();
        location["prefix"] = json!(format!("{prefix}/generations/{epoch}"));
        s["location"] = location;
        let client = self.relay_client(s)?;
        let mut master = self.relay_open(s, "master")?;
        let keys = RelayKeys::new(&master, &self.space, epoch)?;
        master.fill(0);
        let record = encode(&invite)?;
        let checkpoint = digest(&record);
        member.store(&client, &keys)?;
        client.put(
            &keys,
            "checkpoint",
            &format!("checkpoints/{checkpoint}.enc"),
            &record,
        )?;
        invite["checkpoint"] = json!(checkpoint);
        s["members"] = json!({(self.device.clone()):member});
        s["admission"] = invite;
        s["epoch"] = json!(epoch);
        s["lastChecked"] = json!(utc()?);
        Ok(())
    }
}
