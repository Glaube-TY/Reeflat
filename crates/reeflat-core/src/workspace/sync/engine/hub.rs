use super::*;
use crate::account::{Binding, KeyHistory};
use ring::hmac;
use std::fs::OpenOptions;
const AUTH: Error = Error("unauthenticated");
const REVOKED: Error = Error("device_revoked");
const MEMBERSHIP: Error = Error("membership_required");
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct Member {
    pub(super) generation: String,
    pub(super) public_key: String,
    pub(super) revoked: bool,
    #[serde(default)]
    pub(super) retired: bool,
    #[serde(default)]
    platform: String,
}
#[derive(Clone, Copy)]
pub(crate) struct WriteApproval<'a> {
    pub remote: &'a dyn Fn() -> Result<Instant>,
    pub order: Option<&'a Mutex<()>>,
    pub current: &'a dyn Fn() -> Result<()>,
}
impl<'a> WriteApproval<'a> {
    pub(in crate::workspace::sync) fn direct(remote: &'a dyn Fn() -> Result<Instant>) -> Self {
        Self {
            remote,
            order: None,
            current: &|| Ok(()),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecisionSource<'a> {
    Peer(Option<&'a [u8]>),
    LocalQueue(Option<i64>),
}
pub struct SyncHub {
    pub(super) root: Arc<Root>,
    pub(super) epoch: String,
    account: String,
    issuer: String,
    keys: KeyHistory,
    pub(super) signing: SigningKey,
    server_key: String,
    secret: hmac::Key,
    nonces: Mutex<BTreeMap<String, i64>>,
    pub(super) writer: Mutex<[GroupControl; 2]>,
    metrics: Mutex<Vec<Measurement>>,
    pub(super) exports: Mutex<BTreeMap<String, super::generation::Export>>,
    pub(in crate::workspace::sync) preparing_export: Mutex<()>,
    published: (Mutex<i64>, std::sync::Condvar),
}
pub fn renewal_due(welcome: &Value, ms: i64) -> Result<bool> {
    Ok(ms.saturating_add(12000)
        >= serde_json::from_value::<Sequence>(welcome["leaseExpiresAtMs"].clone())?.0)
}
pub(super) fn member(db: &Connection, epoch: &str, device: &str) -> Result<Option<Member>> {
    let row: Option<String> = db
        .query_row(
            "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
            params![format!("sync-v1-members:{epoch}"), device],
            |r| r.get(0),
        )
        .optional()?;
    row.map(|s| serde_json::from_str(&s).map_err(Error::from))
        .transpose()
}
fn write_member(db: &Connection, epoch: &str, device: &str, m: &Member) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
        params![
            format!("sync-v1-members:{epoch}"),
            device,
            serde_json::to_string(m)?,
            now()
        ],
    )?;
    Ok(())
}
fn public(s: &str) -> Result<Vec<u8>> {
    B64.decode(s).map_err(|_| AUTH)
}
impl SyncHub {
    pub fn new(
        root: Arc<Root>,
        epoch: String,
        account: String,
        issuer: String,
        keys: KeyHistory,
    ) -> Result<Self> {
        root.prepare_sync_identity()?;
        let key = server_fingerprint(root.signing_identity()?.verifying_key().as_bytes());
        Self::with_server_key(root, epoch, account, issuer, keys, key)
    }
    pub fn with_server_key(
        root: Arc<Root>,
        epoch: String,
        account: String,
        issuer: String,
        keys: KeyHistory,
        server_key: String,
    ) -> Result<Self> {
        require(hash_valid(&server_key), INVALID)?;
        require(
            is_id(&epoch) && !account.is_empty() && !issuer.is_empty(),
            INVALID,
        )?;
        root.prepare_sync_identity()?;
        let signing = root.signing_identity()?;
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|_| BAD)?;
        let s = root.inner.lock().unwrap();
        s.check()?;
        require(!s.offline, DENY)?;
        s.db[1].execute(
            "INSERT OR IGNORE INTO sync_cursor(space_id,epoch) VALUES(?,?)",
            [&s.g.space_id, &epoch],
        )?;
        drop(s);
        Ok(Self {
            root,
            epoch,
            account,
            issuer,
            keys,
            signing,
            server_key,
            secret: hmac::Key::new(hmac::HMAC_SHA256, &secret),
            nonces: Mutex::default(),
            writer: Mutex::default(),
            metrics: Mutex::default(),
            exports: Mutex::default(),
            preparing_export: Mutex::new(()),
            published: Default::default(),
        })
    }
    pub fn server_key(&self) -> String {
        self.server_key.clone()
    }
    pub fn approve(&self, device: &str, key: &str) -> Result<String> {
        let _order = self.writer.lock().unwrap();
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        s.check_peer(&self.epoch, device)?;
        self.admit(&s.db[0], device, key, "")
    }
    fn admit(&self, db: &Connection, device: &str, key: &str, platform: &str) -> Result<String> {
        require(is_id(device) && public(key)?.len() == 32, AUTH)?;
        if let Some(m) = member(db, &self.epoch, device)? {
            require(!m.revoked, REVOKED)?;
            require(m.public_key == key, AUTH)?;
            if !platform.is_empty() && m.platform != platform {
                db.execute("UPDATE app_settings SET value_json=json_set(value_json,'$.platform',?) WHERE scope=? AND setting_key=?",params![platform,format!("sync-v1-members:{}",self.epoch),device])?;
            }
            return Ok(m.generation);
        }
        let m = Member {
            generation: id()?,
            public_key: key.into(),
            revoked: false,
            retired: false,
            platform: platform.into(),
        };
        write_member(db, &self.epoch, device, &m)?;
        Ok(m.generation)
    }
    pub fn revoke(&self, device: &str) -> Result<Value> {
        let _order = self.writer.lock().unwrap();
        self.root.revoke_member(&self.epoch, device)
    }
    fn token(&self, kind: &str, value: &Value) -> Result<String> {
        let bytes = encode(value)?;
        let signature = hmac::sign(
            &self.secret,
            &[
                format!("reeflat-workspace-sync:2:{kind}").as_bytes(),
                &bytes,
            ]
            .concat(),
        );
        Ok(format!("{}.{}", B64.encode(bytes), B64.encode(signature)))
    }
    fn read_token(&self, kind: &str, token: &str) -> Result<Value> {
        require(token.len() <= 8192, AUTH)?;
        let (a, b) = token.split_once('.').ok_or(AUTH)?;
        let body = public(a)?;
        hmac::verify(
            &self.secret,
            &[format!("reeflat-workspace-sync:2:{kind}").as_bytes(), &body].concat(),
            &public(b)?,
        )
        .map_err(|_| AUTH)?;
        parse(&body)
    }
    pub(crate) fn grant(&self, token: &str, ms: i64) -> Result<Value> {
        let grant = self.read_token("lease", token)?;
        let s = self.root.inner.lock().unwrap();
        self.granted_member(&s, &grant, ms)?;
        Ok(grant)
    }
    fn granted_member(&self, s: &Stores, grant: &Value, ms: i64) -> Result<Member> {
        s.check()?;
        require(
            grant["expires"].as_i64().is_some_and(|end| end > ms)
                && grant["spaceId"] == s.g.space_id
                && grant["accountId"] == self.account
                && grant["epoch"] == self.epoch,
            AUTH,
        )?;
        require(
            s.db[1]
                .prepare("SELECT 1 FROM sync_cursor WHERE epoch=?")?
                .exists([&self.epoch])?,
            AUTH,
        )?;
        let m = member(&s.db[0], &self.epoch, text(grant, "deviceId"))?.ok_or(DENY)?;
        require(!m.revoked && grant["generation"] == m.generation, REVOKED)?;
        s.check_peer(&self.epoch, text(grant, "deviceId"))?;
        Ok(m)
    }
    pub fn handshake(
        &self,
        r: &Value,
        join: bool,
        transport_allowed: bool,
        ms: i64,
    ) -> Result<Value> {
        self.handshake_checked(r, join, transport_allowed, ms, &|| Ok(()))
    }
    fn handshake_checked(
        &self,
        r: &Value,
        join: bool,
        transport_allowed: bool,
        ms: i64,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<Value> {
        let message = signing_bytes(r, &self.server_key(), join)?;
        let device = text(r, "deviceId");
        let nonce = text(r, "nonce");
        let space = text(r, "spaceId");
        require(
            is_id(space)
                && is_id(device)
                && is_id(nonce)
                && (!r.get("platform").is_some_and(|p| p != "") || plugin_key(text(r, "platform"))),
            INVALID,
        )?;
        require(transport_allowed, AUTH)?;
        let g = self.root.generation();
        require(join || space == g.space_id, DENY)?;
        require(
            r["epoch"].is_null() || r["epoch"] == self.epoch,
            Error("epoch_mismatch"),
        )?;
        let claims = self
            .keys
            .verify(
                text(r, "entitlement"),
                &Binding {
                    account_id: self.account.clone(),
                    device_id: device.into(),
                    data_space_id: space.into(),
                },
                ms / 1000,
            )
            .map_err(|_| MEMBERSHIP)?;
        require(
            claims.issuer == self.issuer
                && claims.issued_at <= ms / 1000 + 5
                && claims.issued_at + 120 > ms / 1000,
            MEMBERSHIP,
        )?;
        let expires = (claims.issued_at + 120) * 1000;
        let key = text(r, "devicePublicKey");
        verify_signature(
            &public(key)?,
            &message,
            &public(text(r, "deviceSignature"))?,
        )
        .map_err(|_| AUTH)?;
        if join {
            let s = self.root.inner.lock().unwrap();
            s.check()?;
            s.check_peer(&self.epoch, device)?;
            if let Some(m) = member(&s.db[0], &self.epoch, device)? {
                require(!m.revoked, REVOKED)?;
                require(m.public_key == key, AUTH)?;
            }
            let mut nonces = self.nonces.lock().unwrap();
            nonces.retain(|_, end| *end > ms);
            require(
                nonces.len() < 4096 && nonces.insert(nonce.into(), expires).is_none(),
                AUTH,
            )?;
            return Ok(
                json!({"requiredFeatures":required_features(),"protocol":2,"spaceId":g.space_id,"epoch":self.epoch}),
            );
        }
        let after: Sequence = serde_json::from_value(r["afterSeq"].clone())?;
        let domains = r["domains"].as_object().ok_or(INVALID)?;
        require(
            domains.len() <= 128
                && domains
                    .iter()
                    .all(|(k, n)| plugin_key(k) && n.as_u64().is_some_and(|v| v > 0)),
            INVALID,
        )?;
        let supported = json!({"platform":1,"content":1});
        let eligible = domains
            .iter()
            .filter(|(name, version)| supported[name.as_str()] == **version)
            .collect::<BTreeMap<_, _>>();
        let _order = self.writer.lock().unwrap();
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        s.check_peer(&self.epoch, device)?;
        current()?;
        require(
            s.sync_binding()?.is_null() || s.g.device_id != device,
            REVOKED,
        )?;
        let core = s.db[0].unchecked_transaction()?;
        let admitting = member(&core, &self.epoch, device)?.is_none();
        let generation = self.admit(&core, device, key, text(r, "platform"))?;
        let mut maintenance = s.handshake_seal(
            &self.epoch,
            device,
            &generation,
            after,
            &r["position"],
            admitting,
        )?;
        maintenance["directory"] = members::first(&core, &self.epoch)?;
        current()?;
        core.commit()?;
        let (latest, floor, _) = cursor(&s.db[1], space, &self.epoch)?;
        let lease=self.token("lease",&json!({"readOnly":false,"accountId":self.account,"spaceId":space,"epoch":self.epoch,"deviceId":device,"generation":generation,"domains":eligible,"writerKey":key,"hubBinding":r["hubBinding"],"expires":expires}))?;
        Ok(
            json!({"inlineFile":1,"requiredFeatures":required_features(),"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor),"protocol":2,"spaceId":space,"serverTimeMs":Sequence(ms),"domains":supported,"lease":lease,"hubDevice":s.g.device_id,"hubSigningKey":STANDARD.encode(self.signing.verifying_key().as_bytes()),"leaseExpiresAtMs":Sequence(expires),"baselineRequired":after.0<floor,"maintenance":maintenance}),
        )
    }
    pub(crate) fn local_publication(&self, ms: i64) -> Result<(String, String)> {
        let _order = self.writer.lock().unwrap();
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let epoch = &self.epoch;
        let binding = s.sync_binding()?;
        require(binding["epoch"] == *epoch && binding["role"] == "hub", DENY)?;
        let generation = s.administrator(epoch)?;
        if s.db[1]
            .prepare(
                "SELECT 1 FROM sync_cursor WHERE space_id=? AND epoch=? AND visible_seq<latest_seq",
            )?
            .exists([&s.g.space_id, epoch])?
        {
            flush_state(&s.g.directory(&s.path))?;
            let tx = s.db[1].unchecked_transaction()?;
            let complete = publish_log(&tx, &s.g.space_id, epoch)?;
            tx.commit()?;
            require(complete, PENDING)?;
        }
        require(!s.offline, DENY)?;
        let mut d = maintenance::decision(&s.db[1], epoch, "hub")?;
        if d["stage"] == "pending" {
            d = s.mutate_decision(epoch, "hub", |d, counts| s.seal(d, counts, ""))?;
        }
        require(d["stage"] == "active", PENDING)?;
        compact(&s, epoch, ms / 1000)?;
        let token=self.token("lease",&json!({"readOnly":false,"accountId":self.account,"spaceId":s.g.space_id,"epoch":epoch,"deviceId":s.g.device_id,"generation":generation,"domains":{"platform":1,"content":1},"expires":ms+120000}))?;
        Ok((generation, token))
    }
    pub(crate) fn receipt(&self, token: &str, query: &Value, ms: i64) -> Result<Value> {
        let grant = self.grant(token, ms)?;
        let id = text(query, "requestId");
        let hash = text(query, "requestHash");
        require(
            is_id(id) && hash_valid(hash) && query["epoch"] == self.epoch,
            INVALID,
        )?;
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let row=stores.db[1].query_row("SELECT body_sha256,result FROM hub_sync_receipts WHERE writer_id=? AND request_id=?",params![text(&grant,"deviceId"),id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?;
        let receipt: Value = if let Some((prior, raw)) = row {
            require(prior == hash, CONFLICT)?;
            parse(&raw)?
        } else {
            Value::Null
        };
        Ok(json!({"query":query,"receipt":receipt}))
    }
    pub fn measurements(&self) -> Vec<Measurement> {
        self.metrics.lock().unwrap().clone()
    }
    pub fn push(&self, token: &str, frames: &[&[u8]], ms: i64) -> Result<Vec<Value>> {
        self.push_checked(
            token,
            frames,
            ms,
            WriteApproval::direct(&|| Ok(Instant::now())),
        )
    }
    pub(in crate::workspace::sync) fn push_checked(
        &self,
        token: &str,
        frames: &[&[u8]],
        ms: i64,
        approval: WriteApproval<'_>,
    ) -> Result<Vec<Value>> {
        self.decide(token, frames, ms, approval, DecisionSource::Peer(None))
    }
    #[cfg(test)]
    pub(crate) fn consume_local(
        &self,
        token: &str,
        authorize: &dyn Fn() -> Result<()>,
        ms: i64,
    ) -> Result<usize> {
        self.consume_ready(None, token, authorize, ms)
    }
    pub(crate) fn consume_ready(
        &self,
        queue: Option<&Mutex<WindowQueue>>,
        token: &str,
        authorize: &dyn Fn() -> Result<()>,
        ms: i64,
    ) -> Result<usize> {
        authorize()?;
        let consumed = self.root.drain_history(&self.epoch)?;
        let (mut page, large) = self.root.prepared_queues(&self.epoch)?;
        if let Some(batch) = large
            && page.iter().map(|b| b.len() + 4).sum::<usize>() + batch.len() + 4 < ENVELOPE
            && match queue {
                None => true,
                Some(jobs) => jobs.lock().unwrap().local_ready(&self.epoch, &batch)?,
            }
        {
            page.push(batch);
        }
        if page.is_empty() {
            return Ok(0);
        }
        let candidates: Vec<&[u8]> = page.iter().map(Vec::as_slice).collect();
        let approval = WriteApproval {
            remote: &|| authorize().map(|()| Instant::now()),
            order: None,
            current: authorize,
        };
        Ok(self
            .decide(
                token,
                &candidates,
                ms,
                approval,
                DecisionSource::LocalQueue(consumed),
            )?
            .len())
    }
    fn decide(
        &self,
        token: &str,
        frames: &[&[u8]],
        ms: i64,
        approval: WriteApproval<'_>,
        source: DecisionSource<'_>,
    ) -> Result<Vec<Value>> {
        require(
            (1..=64).contains(&frames.len())
                && frames.iter().map(|f| f.len() + 4).sum::<usize>() < ENVELOPE,
            LIMIT,
        )?;
        let arrival = Instant::now();
        let request_time =
            || ms.saturating_add(i64::try_from(arrival.elapsed().as_millis()).unwrap_or(i64::MAX));
        let grant = self.grant(token, request_time())?;
        let device = text(&grant, "deviceId");
        let s = self.root.inner.lock().unwrap();
        let base = s.path.clone();
        let origin = s.g.clone();
        let authority = s.sync_binding()?;
        let local_cursor = match source {
            DecisionSource::Peer(_) => None,
            DecisionSource::LocalQueue(consumed) => Some(consumed),
        };
        if local_cursor.is_some() {
            require(
                authority["role"] == "hub"
                    && authority["epoch"] == self.epoch
                    && origin.device_id == device,
                DENY,
            )?;
        }
        let mut local_head = local_cursor.flatten();
        let key = public(
            &member(&s.db[0], &self.epoch, device)?
                .ok_or(DENY)?
                .public_key,
        )?;
        drop(s);
        let mut batches = vec![];
        for body in frames {
            require(body.len() <= MAX_BATCH, LIMIT)?;
            let b: Batch = serde_json::from_slice(body)?;
            require(
                b.epoch == self.epoch
                    && is_id(&b.request_id)
                    && !b.units.is_empty()
                    && b.units.iter().map(|u| u.changes.len()).sum::<usize>() <= 128,
                INVALID,
            )?;
            for u in &b.units {
                require(
                    u.transaction.writer_id == device
                        && u.transaction.member_generation == grant["generation"]
                        && (u
                            .changes
                            .iter()
                            .all(|c| grant["domains"].get(&c.domain).is_some())
                            || grant["domains"]["content"] == 1
                                && grant["domains"]["platform"] == 1
                                && u.signed_records()),
                    DENY,
                )?;
                u.verify(text(&grant, "spaceId"), &self.epoch, &key)?;
                if let DecisionSource::Peer(Some(bytes)) = source {
                    require(frames.len() == 1, INVALID)?;
                    install_inline(&self.root, &b.units, bytes)?;
                }
                for blob in u.changes.iter().flat_map(|c| &c.blobs) {
                    verify_object(&base, blob)?
                }
                managed::references::preflight(&base, u)?;
            }
            let mut changed = BTreeSet::new();
            for change in b.units.iter().flat_map(|u| &u.changes) {
                require(changed.insert(change.key()), INVALID)?;
            }
            let file = b
                .units
                .iter()
                .flat_map(|u| &u.changes)
                .any(|c| !c.blobs.is_empty() || c.kind == "managed-file");
            batches.push((file, b, digest(body)))
        }
        let mut replies = vec![];
        let mut remaining = batches.as_slice();
        let mut yield_to_local = false;
        while let Some((file, _, _)) = remaining.first() {
            if yield_to_local {
                std::thread::sleep(Duration::from_millis(20));
            }
            let start = Instant::now();
            let tree = format!("op/notes/tree/{}", digest("null"));
            let cold = remaining[0].1.units.iter().all(|u| {
                u.rule == "notes" && u.transaction.dependencies.iter().any(|d| d.key == tree)
            });
            let mut take = remaining
                .iter()
                .take(self.writer.lock().unwrap()[usize::from(*file)].size(*file, cold))
                .take_while(|(f, _, _)| f == file)
                .count();
            let mut attempts = 0;
            let (_publication, mut controls, s, approved, echo_only) = loop {
                attempts += 1;
                let consumed = match local_cursor {
                    Some(cursor) => cursor,
                    None => self.root.drain_history(&self.epoch)?,
                };
                let mut barrier = if local_cursor.is_none() {
                    gaps::Barrier::from_history(&self.root, consumed)?
                } else {
                    gaps::Barrier::default()
                };
                let approved = (approval.remote)()?;
                let publication = approval.order.map(|order| order.lock().unwrap());
                (approval.current)()?;
                let controls = self.writer.lock().unwrap();
                let s = if local_cursor.is_some() {
                    self.root.projection_slot()
                } else {
                    self.root.inner.lock().unwrap()
                };
                let active = self.granted_member(&s, &grant, request_time())?;
                require(public(&active.public_key)? == key, REVOKED)?;
                require(s.g == origin && s.sync_binding()? == authority, CONFLICT)?;
                require(
                    device == s.g.device_id || !s.baseline_has_local_edits(&self.epoch)?,
                    PENDING,
                )?;
                let pending = match Root::history_drained(&s, consumed) {
                    Ok(()) => false,
                    Err(PENDING) if local_cursor.is_none() => {
                        barrier.catch_up(&s)?;
                        remaining[..take].iter().any(|(_, batch, _)| {
                            batch.units.iter().any(|unit| barrier.blocked(unit))
                        })
                    }
                    Err(PENDING) => true,
                    Err(error) => return Err(error),
                };
                if approved.elapsed() <= Duration::from_millis(100)
                    && (!pending || local_cursor.is_some())
                {
                    break (publication, controls, s, approved, pending);
                }
                require(attempts < 3, PENDING)?;
            };
            let lock_start = Instant::now();
            if let Some(observed) = &mut local_head {
                let latest = local_history::latest(&s.db[1])?;
                yield_to_local = latest > *observed;
                *observed = latest;
            }
            let g = s.g.clone();
            let path = s.path.clone();
            let tx = s.db[1].unchecked_transaction()?;
            let mut stop = false;
            let mut changes = Vec::new();
            for (index, (_, batch, hash)) in remaining[..take].iter().enumerate() {
                tx.execute_batch("SAVEPOINT sync_item")?;
                if local_cursor.is_some() {
                    require(tx.prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND body_sha256=? AND status IN ('queued','sent')")?.exists(params![self.epoch,batch.request_id,hash])?, CONFLICT)?;
                }
                let receipt = match commit(&s, &path, &g.space_id, device, batch, hash, echo_only) {
                    Ok((value, committed)) => {
                        if local_cursor.is_some() {
                            let seq: Sequence = serde_json::from_value(value["serverSeq"].clone())?;
                            require(tx.execute("UPDATE sync_outbox SET status='terminal',server_seq=? WHERE epoch=? AND request_id=? AND body_sha256=? AND (server_seq IS NULL OR server_seq=?)",params![seq.0,self.epoch,batch.request_id,hash,seq.0])? == 1, CONFLICT)?;
                        }
                        tx.execute_batch("RELEASE sync_item")?;
                        changes.extend(committed);
                        value
                    }
                    Err(error) => {
                        tx.execute_batch("ROLLBACK TO sync_item; RELEASE sync_item")?;
                        if replies.is_empty() {
                            return Err(error);
                        }
                        take = index;
                        stop = true;
                        break;
                    }
                };
                stop = receipt["results"].as_array().is_none_or(|results| {
                    results.len() != 1
                        || !matches!(
                            text(&results[0], "state"),
                            "accepted" | "merged" | "unchanged"
                        )
                });
                replies.push(receipt);
                if stop
                    || (yield_to_local && lock_start.elapsed() >= Duration::from_micros(800))
                    || (approval.order.is_some() && approved.elapsed() >= Duration::from_millis(50))
                {
                    take = index + 1;
                    break;
                }
            }
            (approval.current)()?;
            if approval.order.is_some() && approved.elapsed() > Duration::from_millis(100) {
                controls[usize::from(*file)].observe(approved.elapsed(), take);
                return Err(PENDING);
            }
            require(
                grant["expires"]
                    .as_i64()
                    .is_some_and(|expires| expires > request_time()),
                AUTH,
            )?;
            tx.commit()?;
            let held = lock_start.elapsed();
            drop(s);
            let flush = Instant::now();
            flush_state(&g.directory(&path))?;
            let sync = flush.elapsed();
            let mut s = if local_cursor.is_some() {
                self.root.projection_slot()
            } else {
                self.root.inner.lock().unwrap()
            };
            let publish = Instant::now();
            s.check()?;
            require(g == s.g, CONFLICT)?;
            let tx = s.db[1].transaction()?;
            let complete = publish_log(&tx, &g.space_id, &self.epoch)?;
            tx.commit()?;
            require(complete, PENDING)?;
            s.changed();
            let visible = cursor(&s.db[1], &g.space_id, &self.epoch)?.0;
            drop(s);
            self.root.committed(&changes);
            let mut watermark = self.published.0.lock().unwrap();
            if visible > *watermark {
                *watermark = visible;
                self.published.1.notify_all();
            }
            drop(watermark);
            let longest = held.max(publish.elapsed());
            let total = start.elapsed();
            let next = controls[usize::from(*file)].observe(longest.max(total), take);
            let mut metrics = self.metrics.lock().unwrap();
            if metrics.len() >= 256 {
                metrics.remove(0);
            }
            metrics.push(Measurement {
                group: take,
                held_us: longest.as_micros(),
                sync_us: sync.as_micros(),
                total_us: total.as_micros(),
                next,
            });
            remaining = &remaining[take..];
            if stop {
                break;
            }
        }
        Ok(replies)
    }
    pub fn pull(&self, token: &str, after: Sequence, limit: usize, ms: i64) -> Result<Value> {
        let grant = self.grant(token, ms)?;
        let s = self.root.inner.lock().unwrap();
        let db = &s.db[1];
        let (latest, floor, _) = cursor(db, &s.g.space_id, &self.epoch)?;
        require((0..=latest).contains(&after.0) && limit > 0, INVALID)?;
        let archived = after.0 < floor
            && !db
                .prepare("SELECT 1 FROM hub_sync_log WHERE server_seq=? AND published=1")?
                .exists([after.0 + 1])?;
        if archived && after.0 == 0 && generation::history_base(db, &self.epoch)? == 1 {
            let baseline=self.token("baseline",&json!({"deviceId":grant["deviceId"],"epoch":self.epoch,"hubBinding":grant["hubBinding"],"spaceId":s.g.space_id,"accountId":self.account,"sequence":Sequence(1),"after":"","expires":ms/1000+600}))?;
            return Ok(
                json!({"error":"baseline_required","epoch":self.epoch,"checkpointSeq":Sequence(1),"baselineToken":baseline,"expiresInSeconds":600}),
            );
        }
        let mut stmt = db.prepare(if archived {
            "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=?4 AND type='cold-log' AND entity_id>printf('%020d',?1) AND entity_id<=printf('%020d',?2) ORDER BY entity_id LIMIT ?3"
        } else {
            "SELECT body FROM hub_sync_log WHERE published=1 AND server_seq>? AND server_seq<=? ORDER BY server_seq LIMIT ?"
        })?;
        let mut rows = if archived {
            stmt.query(params![after.0, floor, limit.min(512), self.epoch])?
        } else {
            stmt.query(params![after.0, latest, limit.min(512)])?
        };
        let mut entries = vec![];
        let mut bytes = 256;
        let mut values = 7;
        while let Some(row) = rows.next()? {
            let body: Vec<u8> = row.get(0)?;
            bytes += body.len() + 1;
            if bytes > wire::FRAME {
                require(!entries.is_empty(), LIMIT)?;
                break;
            }
            let entry = parse(&body)?;
            if archived {
                let expected = after.0.checked_add(entries.len() as i64 + 1).ok_or(BAD)?;
                let sequence: Sequence = serde_json::from_value(entry["seq"].clone())?;
                require(sequence.0 == expected, INTEGRITY)?;
            }
            values += json_values(&entry);
            if values > 65536 {
                require(!entries.is_empty(), LIMIT)?;
                break;
            }
            entries.push(entry)
        }
        require(after.0 == latest || !entries.is_empty(), MISSING)?;
        Ok(
            json!({"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor.min(after.0)),"entries":entries,"nextAfterSeq":Sequence(after.0+entries.len() as i64),"hasMore":after.0+(entries.len() as i64)<latest}),
        )
    }
}
fn json_values(value: &Value) -> usize {
    1 + match value {
        Value::Array(items) => items.iter().map(json_values).sum::<usize>(),
        Value::Object(fields) => fields.values().map(json_values).sum::<usize>(),
        _ => 0,
    }
}
fn compact(s: &Stores, epoch: &str, at: i64) -> Result<()> {
    s.check_sync_write(epoch)?;
    let tx = s.db[1].unchecked_transaction()?;
    let (visible, floor, _) = cursor(&tx, &s.g.space_id, epoch)?;
    let first = tx.query_row("SELECT min(server_seq) FROM hub_sync_log", [], |row| {
        row.get::<_, Option<i64>>(0)
    })?;
    let Some(first) = first else {
        return require(visible == floor, MISSING);
    };
    let lower = first.checked_sub(1).ok_or(INTEGRITY)?;
    require(lower <= floor, MISSING)?;
    if visible <= lower
        || !tx
            .prepare("SELECT 1 FROM sync_cursor WHERE epoch=? AND visible_seq=latest_seq")?
            .exists([epoch])?
    {
        return Ok(());
    }
    let mut through = lower;
    let mut bytes = 0u64;
    {
        let mut page = tx.prepare("SELECT server_seq,created_at,length(body),published FROM hub_sync_log WHERE server_seq>? AND server_seq<=? ORDER BY server_seq LIMIT 32")?;
        let mut rows = page.query([lower, visible])?;
        while let Some(row) = rows.next()? {
            let seq = row.get::<_, i64>(0)?;
            if through == lower
                && visible - lower < 100000
                && row.get::<_, i64>(1)? > at.saturating_sub(30 * 86400)
            {
                return Ok(());
            }
            require(seq == through + 1 && row.get::<_, bool>(3)?, MISSING)?;
            bytes = bytes.checked_add(row.get(2)?).ok_or(LIMIT)?;
            if through > lower && bytes > 1 << 20 {
                break;
            }
            through = seq;
        }
    }
    require(through > lower, MISSING)?;
    let archived = tx.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) SELECT 0,?1,'cold-log',printf('%020d',server_seq),body FROM hub_sync_log WHERE server_seq>?2 AND server_seq<=?3 AND published=1",params![epoch,lower,through])?;
    require(archived as i64 == through - lower, INTEGRITY)?;
    require(
        tx.execute(
            "DELETE FROM hub_sync_log WHERE server_seq>? AND server_seq<=?",
            [lower, through],
        )? == archived,
        INTEGRITY,
    )?;
    require(
        tx.execute(
            "UPDATE sync_cursor SET floor_seq=? WHERE space_id=? AND epoch=? AND floor_seq=?",
            params![through.max(floor), s.g.space_id, epoch, floor],
        )? == 1,
        CONFLICT,
    )?;
    tx.commit()?;
    Ok(())
}
fn flush_state(directory: &Path) -> Result<()> {
    let wal = directory.join("state.sqlite-wal");
    let path = if present(&wal)? {
        wal
    } else {
        directory.join("state.sqlite")
    };
    ancestry(&path)?;
    OpenOptions::new().write(true).open(path)?.sync_all()?;
    Ok(())
}
fn publish_log(tx: &Connection, space: &str, epoch: &str) -> Result<bool> {
    let (visible, latest): (i64, i64) = tx.query_row(
        "SELECT visible_seq,latest_seq FROM sync_cursor WHERE space_id=? AND epoch=?",
        [space, epoch],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut end = visible;
    {
        let mut query = tx.prepare(
            "SELECT server_seq FROM hub_sync_log WHERE server_seq>? AND server_seq<=? ORDER BY server_seq",
        )?;
        let mut rows = query.query(params![visible, latest])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            if end.checked_add(1) != Some(seq) {
                break;
            }
            end = seq;
        }
    }
    if end != visible {
        tx.execute("UPDATE hub_sync_log SET published=1 WHERE published=0 AND server_seq>? AND server_seq<=?", params![visible,end])?;
        require(tx.execute("UPDATE sync_cursor SET visible_seq=? WHERE space_id=? AND epoch=? AND visible_seq=?", params![end,space,epoch,visible])? == 1, CONFLICT)?;
    }
    Ok(end == latest)
}
#[cfg(test)]
#[test]
fn recovery_publishes_only_contiguous_durable_decisions() -> Result<()> {
    let (_space, _proof, root) = crate::workspace::tests::create()?;
    let path: std::path::PathBuf;
    {
        let s = root.inner.lock().unwrap();
        let db = &s.db[1];
        path = std::path::PathBuf::from(db.path().ok_or(BAD)?);
        let tx = db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO sync_cursor(space_id,epoch,latest_seq) VALUES('test','first',3)",
            [],
        )?;
        for (seq, id) in [(1, "op-a"), (2, "op-b"), (3, "op-c")] {
            tx.execute(
                "INSERT INTO hub_sync_receipts VALUES('writer',?,'digest',X'7B7D',?)",
                params![id, seq],
            )?;
            if seq != 2 {
                tx.execute(
                    "INSERT INTO hub_sync_log VALUES(?,'writer',?,X'7B7D',0,1)",
                    params![seq, id],
                )?;
            }
        }
        tx.commit()?;
    }
    drop(root);
    let mut reopened = Connection::open(&path)?;
    let tx = reopened.transaction()?;
    assert!(!publish_log(&tx, "test", "first")?);
    tx.commit()?;
    assert_eq!(cursor(&reopened, "test", "first")?.0, 1);
    assert_eq!(
        reopened.query_row(
            "SELECT count(*) FROM hub_sync_log WHERE published=1",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    let tx = reopened.transaction()?;
    tx.execute(
        "INSERT INTO hub_sync_log VALUES(2,'writer','op-b',X'7B7D',0,1)",
        [],
    )?;
    assert!(publish_log(&tx, "test", "first")?);
    tx.commit()?;
    drop(reopened);
    let reopened = Connection::open(path)?;
    assert_eq!(cursor(&reopened, "test", "first")?.0, 3);
    assert_eq!(
        reopened.query_row(
            "SELECT count(*) FROM hub_sync_log WHERE published=1",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    Ok(())
}
fn commit(
    s: &Stores,
    path: &Path,
    space: &str,
    device: &str,
    b: &Batch,
    hash: &str,
    echo_only: bool,
) -> Result<(Value, Vec<Value>)> {
    let db = &s.db[1];
    if let Some((old, receipt)) = db
        .query_row(
            "SELECT body_sha256,result FROM hub_sync_receipts WHERE writer_id=? AND request_id=?",
            [device, &b.request_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()?
    {
        require(old == hash, CONFLICT)?;
        return Ok((parse(&receipt)?, vec![]));
    }
    s.check_sync_write(&b.epoch)?;
    let seq=Sequence(db.query_row("UPDATE sync_cursor SET latest_seq=latest_seq+1 WHERE space_id=? AND epoch=? RETURNING latest_seq",[space,&b.epoch],|r|r.get(0))?);
    commit_entry(db, path, device, b, hash, echo_only, seq)
}

pub(super) fn commit_entry(
    db: &Connection,
    path: &Path,
    device: &str,
    b: &Batch,
    hash: &str,
    echo_only: bool,
    seq: Sequence,
) -> Result<(Value, Vec<Value>)> {
    let mut results = vec![];
    let mut events = vec![];
    let mut units = vec![];
    for u in &b.units {
        require(transaction(db, &u.transaction.id)?.is_none(), CONFLICT)?;
        for blob in u.changes.iter().flat_map(|c| &c.blobs) {
            require(
                open_file(&object(path, &blob.sha256)?)?.metadata()?.len() == blob.bytes.0 as u64,
                MISSING,
            )?
        }
        for check in u.changes.iter().filter(|change| u.pending_check(change)) {
            let row = read_entity(db, &check.domain, &check.kind, &check.entity_id)?;
            require(
                row["deleted"] == false
                    && row["conflicts"] == json!([])
                    && row["fields"]["reeflatCollectionSchema"]["value"].is_string(),
                DENY,
            )?;
        }
        let (unit, mut result) = project_checked(db, path, u, None, echo_only)?;
        let unit = unit.ok_or(BAD)?;
        let echo = result.as_object_mut().ok_or(BAD)?.remove("echo") == Some(json!(true));
        results.push(result);
        if !echo {
            for change in &unit.original.changes {
                events.push(change.invalidation(db, &b.request_id, seq.0)?);
            }
        }
        units.push(unit)
    }
    let entry = Entry {
        seq,
        writer_id: device.into(),
        request_id: b.request_id.clone(),
        units,
    };
    let body = encode(&entry)?;
    require(body.len() < wire::FRAME - 256, LIMIT)?;
    db.execute(
        "INSERT INTO hub_sync_log VALUES(?,?,?,?,0,?)",
        params![seq.0, device, b.request_id, body, now()],
    )?;
    let receipt = json!({"requestId":b.request_id,"serverSeq":seq,"results":results});
    db.execute(
        "INSERT INTO hub_sync_receipts VALUES(?,?,?,?,?)",
        params![device, b.request_id, hash, encode(&receipt)?, seq.0],
    )?;
    Ok((receipt, events))
}
pub type StreamPack = Box<dyn FnOnce(&mut dyn Write) -> Result<()> + Send>;
pub struct Response {
    pub stream: Option<StreamPack>,
    pub status: u16,
    pub media: &'static str,
    pub body: Vec<u8>,
}
fn answer(status: u16, v: Value) -> Result<Response> {
    Ok(Response {
        status,
        stream: None,
        media: "application/json",
        body: encode(&v)?,
    })
}
impl Root {
    pub fn hosted_server_key(&self) -> Result<String> {
        let binding = {
            let state = self.inner.lock().unwrap();
            state.check()?;
            state.sync_binding()?
        };
        if binding["role"] == "hub" {
            let key = text(&binding, "serverKey");
            self.check_hosted_pin(key)?;
            return Ok(key.to_owned());
        }
        self.prepare_sync_identity()?;
        Ok(server_fingerprint(
            self.signing_identity()?.verifying_key().as_bytes(),
        ))
    }
    pub fn check_hosted_pin(&self, pin: &str) -> Result<()> {
        require(hash_valid(pin), INVALID)?;
        let s = self.inner.lock().unwrap();
        s.check()?;
        let binding = s.sync_binding()?;
        require(
            binding.is_null()
                || binding["role"] == "client"
                    && server_fingerprint(s.sync_key()?.verifying_key().as_bytes()) == pin
                || (binding["role"] == "hub" || binding["role"] == "receiver")
                    && binding["serverKey"] == pin,
            CONFLICT,
        )
    }
}
pub fn server_fingerprint(key: &[u8]) -> String {
    digest(
        [
            &[
                0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
            ][..],
            key,
        ]
        .concat(),
    )
}
impl SyncHub {
    pub fn serve(
        &self,
        method: &str,
        target: &str,
        authorization: &str,
        body: &[u8],
        transport_allowed: bool,
        ms: i64,
    ) -> Response {
        self.serve_checked(
            method,
            target,
            authorization,
            body,
            if transport_allowed {
                Some(WriteApproval::direct(&|| Ok(Instant::now())))
            } else {
                None
            },
            ms,
        )
    }
    pub(crate) fn serve_checked(
        &self,
        method: &str,
        target: &str,
        authorization: &str,
        body: &[u8],
        confirm: Option<WriteApproval<'_>>,
        ms: i64,
    ) -> Response {
        self.route(method, target, authorization, body, confirm, ms)
            .unwrap_or_else(|e| {
                let status = match e {
                    VERSION => 426,
                    Error("baseline_expired") => 410,
                    AUTH => 401,
                    DENY | MEMBERSHIP | REVOKED | RETIRED => 403,
                    PENDING | UNSETTLED => 423,
                    CONFLICT
                    | MISSING
                    | Error("epoch_mismatch" | "cold_changed" | "cold_unavailable") => 409,
                    LIMIT => 413,
                    Error("not_found") => 404,
                    _ => 400,
                };
                answer(
                    status,
                    json!({"error":e.0,"requestId":null,"retryable":matches!(e,PENDING|UNSETTLED|Error("cold_changed"))}),
                )
                .unwrap()
            })
    }
    fn route(
        &self,
        method: &str,
        target: &str,
        authorization: &str,
        body: &[u8],
        confirm: Option<WriteApproval<'_>>,
        ms: i64,
    ) -> Result<Response> {
        let (endpoint, query) = hub_target(method, target)?;
        let query = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<BTreeMap<_, _>>();
        if method == "POST" && matches!(endpoint, "handshake" | "space-join") {
            require(body.len() <= 16384, LIMIT)?;
            return match self.handshake_checked(
                &parse(body)?,
                endpoint == "space-join",
                confirm.is_some(),
                ms,
                &|| (confirm.ok_or(AUTH)?.current)(),
            ) {
                Err(RETIRED) if endpoint == "handshake" => {
                    let s = self.root.inner.lock().unwrap();
                    answer(
                        403,
                        json!({"error":RETIRED.0,"retryable":false,"details":retirement_details(&s.db[1],&self.epoch)?}),
                    )
                }
                welcome => answer(200, welcome?),
            };
        }
        let confirm = confirm.ok_or(AUTH)?;
        let token = authorization.strip_prefix("Bearer ").ok_or(AUTH)?;
        let grant = self.grant(token, ms)?;
        match (method, endpoint) {
            ("GET", "capabilities") => answer(200, capabilities()),
            ("POST", "members") => {
                require(body.len() <= 1024, LIMIT)?;
                let cursor = parse(body)?;
                let stores = self.root.inner.lock().unwrap();
                self.granted_member(&stores, &grant, ms)?;
                let page = members::next(&stores.db[0], &self.epoch, &cursor)?;
                (confirm.current)()?;
                answer(200, page)
            }
            ("POST", "receipt") => answer(200, self.receipt(token, &parse(body)?, ms)?),
            ("POST", "push") => answer(
                200,
                self.push_checked(token, &[body], ms, confirm)?.remove(0),
            ),
            ("POST", "push-window") => {
                let (message, companion) = split_inline(body)?;
                let reply = answer(
                    200,
                    json!({"receipts":self.decide(token,&frames(message)?,ms,confirm,DecisionSource::Peer(companion))?}),
                )?;
                require(reply.body.len() <= 2 << 20, LIMIT)?;
                Ok(reply)
            }
            ("GET", "pull") => {
                let limit = query
                    .get("limit")
                    .map_or(Ok(32), |s| s.parse::<usize>().map_err(|_| INVALID))?;
                require((1..=128).contains(&limit), INVALID)?;
                if let Some(token) = query.get("baselineToken") {
                    let expired = Error("baseline_expired");
                    let mut baseline = self.read_token("baseline", token).map_err(|_| expired)?;
                    require(
                        baseline["deviceId"] == grant["deviceId"]
                            && baseline["spaceId"] == grant["spaceId"]
                            && baseline["hubBinding"] == grant["hubBinding"]
                            && baseline["epoch"] == self.epoch
                            && baseline["accountId"] == self.account
                            && baseline["expires"].as_i64().is_some_and(|n| n > ms / 1000),
                        expired,
                    )?;
                    if let Some(page) = query.get("pageToken") {
                        let mut next = self.read_token("page", page).map_err(|_| expired)?;
                        let after = next["after"].take();
                        next["after"] = json!("");
                        require(next == baseline, expired)?;
                        baseline["after"] = after
                    }
                    let seq: Sequence = serde_json::from_value(baseline["sequence"].clone())?;
                    let s = self.root.inner.lock().unwrap();
                    let (domain, kind, entity, offset): (String, String, String, u64) =
                        if baseline["after"] == "" {
                            Default::default()
                        } else {
                            serde_json::from_value(baseline["after"].clone())?
                        };
                    let db = &s.db[1];
                    let mut stmt=db.prepare("SELECT domain,type,entity_id,rowid,length(body) FROM hub_sync_checkpoint WHERE checkpoint_seq=? AND (domain,type,entity_id)>=(?,?,?) ORDER BY domain,type,entity_id LIMIT ?")?;
                    let mut results =
                        stmt.query(params![seq.0, domain, kind, entity, limit + 1])?;
                    let mut rows = vec![];
                    let mut size = 1024;
                    let mut next = Value::Null;
                    let mut window = Value::Null;
                    while let Some(row) = results.next()? {
                        let key = (
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        );
                        let length = row.get::<_, u64>(4)?;
                        let position = if rows.is_empty() && window.is_null() {
                            offset
                        } else {
                            0
                        };
                        let cursor = |at: u64| json!([key.0, key.1, key.2, at]);
                        require(position < length, INTEGRITY)?;
                        if !window.is_null()
                            || rows.len() == limit
                            || !rows.is_empty() && size + length > WINDOW_BYTES as u64
                        {
                            next = cursor(0);
                            break;
                        }
                        let mut block =
                            vec![0; (length - position).min(WINDOW_BYTES as u64) as usize];
                        db.blob_open(
                            rusqlite::MAIN_DB,
                            "hub_sync_checkpoint",
                            "body",
                            row.get(3)?,
                            true,
                        )?
                        .read_at_exact(&mut block, position as usize)?;
                        if length > WINDOW_BYTES as u64 {
                            let through = position + block.len() as u64;
                            window = json!({"format":"checkpoint-window-v1","key":key,"offset":position,"bytes":length,"sha256":digest(&block),"body":STANDARD.encode(block)});
                            if through < length {
                                next = cursor(through);
                                break;
                            }
                        } else {
                            require(position == 0, INTEGRITY)?;
                            size += length + 1;
                            rows.push(serde_json::from_slice::<Value>(&block)?);
                        }
                    }
                    let mut reply = json!({"epoch":self.epoch,"checkpointSeq":seq,"entities":rows,"nextPageToken":null});
                    if !next.is_null() {
                        baseline["after"] = next;
                        reply["nextPageToken"] = json!(self.token("page", &baseline)?);
                    }
                    if !window.is_null() {
                        reply["entityWindow"] = window
                    }
                    return answer(200, reply);
                }
                let after: Sequence = serde_json::from_value(json!(query.get("afterSeq")))?;
                let page = self.pull(token, after, limit, ms)?;
                if query.get("inline").is_some_and(|v| v == "1")
                    && let Some([entry]) = page["entries"].as_array().map(Vec::as_slice)
                    && let Some([item]) = entry["units"].as_array().map(Vec::as_slice)
                    && let Ok(unit) = serde_json::from_value::<Unit>(item["original"].clone())
                    && inline_file(std::slice::from_ref(&unit)).is_some()
                {
                    let message = encode(&page)?;
                    if let Some(bytes) =
                        inline_bytes(&self.root, std::slice::from_ref(&unit), message.len())?
                    {
                        return Ok(Response {
                            status: 200,
                            media: "application/octet-stream",
                            stream: None,
                            body: attach_inline(&message, &bytes)?,
                        });
                    }
                }
                answer(if page["error"].is_null() { 200 } else { 410 }, page)
            }
            ("GET", "events") => {
                if let Some(raw) = query.get("afterSeq") {
                    let after = serde_json::from_value::<Sequence>(json!(raw))?.0;
                    let wait = query
                        .get("waitMs")
                        .ok_or(INVALID)?
                        .parse::<u64>()
                        .map_err(|_| INVALID)?;
                    require(wait <= 1500, INVALID)?;
                    let mut hint = self.published.0.lock().unwrap();
                    *hint = (*hint).max(self.root.watermark(&self.epoch)?.0);
                    let (hint, _) = self
                        .published
                        .1
                        .wait_timeout_while(hint, Duration::from_millis(wait), |n| *n <= after)
                        .unwrap();
                    let latest = *hint;
                    drop(hint);
                    self.grant(token, ms.checked_add(wait as i64).ok_or(LIMIT)?)?;
                    let confirmed = (confirm.remote)()?;
                    require(confirmed.elapsed() < Duration::from_millis(100), PENDING)?;
                    (confirm.current)()?;
                    return answer(
                        200,
                        json!({"epoch":self.epoch,"latestSeq":Sequence(latest)}),
                    );
                }
                let (latest, floor, _) = self.root.watermark(&self.epoch)?;
                let event = json!({"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor)});
                Ok(Response {
                    status: 200,
                    stream: None,
                    media: "text/event-stream",
                    body: format!("id: {latest}\nevent: latest\ndata: {event}\n\n").into_bytes(),
                })
            }
            ("GET", "cold-v2") => {
                require(
                    grant["domains"]["platform"] == 1 && grant["domains"]["content"] == 1,
                    DENY,
                )?;
                self.export_window(token, ms, &grant, &query)
            }
            ("GET", "cold-v1" | "cold-v1/pack") => {
                require(
                    grant["domains"]["platform"] == 1 && grant["domains"]["content"] == 1,
                    Error("cold_unavailable"),
                )?;
                let (cut, stream) = self.prepare_pack(token, ms)?;
                if endpoint == "cold-v1" {
                    return answer(200, json!(cut));
                }
                require(query.get("cut") == Some(&cut.id()?), Error("cold_changed"))?;
                Ok(Response {
                    status: 200,
                    stream: Some(stream),
                    media: COLD_MEDIA,
                    body: vec![],
                })
            }
            ("POST", "object-window") => {
                let mut bytes = body;
                let request = ObjectWindow::decode(&mut bytes)?;
                require(
                    request.epoch == self.epoch && hash_valid(&request.blob.sha256),
                    DENY,
                )?;
                let blob = &request.blob;
                let result = if request.download {
                    require(bytes.is_empty(), INVALID)?;
                    let offset = request.offset.ok_or(INVALID)?.0 as u64;
                    read_part(
                        &mut self.root.sync_object(blob)?,
                        blob.bytes.0 as u64,
                        offset,
                    )?
                } else {
                    require(request.offset.is_some() || bytes.is_empty(), INVALID)?;
                    let scope = digest(encode(&(&self.epoch, text(&grant, "deviceId")))?);
                    let next = self.root.receive_part(
                        &scope,
                        blob,
                        request.offset.map(|n| (n.0 as u64, bytes)),
                    )?;
                    encode(&Sequence(next as i64))?
                };
                Ok(Response {
                    status: 200,
                    media: "application/octet-stream",
                    stream: None,
                    body: result,
                })
            }
            ("POST", "blob-window") => {
                let blocks = frames(body)?;
                let mut seen = BTreeSet::new();
                let mut objects = vec![];
                for block in blocks {
                    require(block.len() >= 64, INVALID)?;
                    let (hash, bytes) = block.split_at(64);
                    require(bytes.len() <= 65536, LIMIT)?;
                    let hash = std::str::from_utf8(hash).map_err(|_| INVALID)?;
                    require(
                        seen.insert(hash) && digest(bytes) == hash,
                        Error("invalid_blob_digest"),
                    )?;
                    objects.push((
                        Blob {
                            sha256: hash.into(),
                            bytes: Sequence(bytes.len() as i64),
                        },
                        bytes,
                    ));
                }
                for (blob, bytes) in objects {
                    self.root.store_sync_object(&blob, bytes)?
                }
                Ok(Response {
                    status: 204,
                    stream: None,
                    media: "application/octet-stream",
                    body: vec![],
                })
            }
            ("POST", "blobs/missing") => {
                require(body.len() <= 16384, LIMIT)?;
                let request = parse(body)?;
                require(request["epoch"] == self.epoch, Error("epoch_mismatch"))?;
                let mut blobs: Vec<Blob> = serde_json::from_value(request["blobs"].clone())?;
                require(
                    blobs.len() <= 128
                        && blobs
                            .iter()
                            .all(|b| hash_valid(&b.sha256) && b.bytes.0 >= 0),
                    INVALID,
                )?;
                blobs.retain(|b| self.root.sync_object(b).is_err());
                answer(200, json!({"missing":blobs}))
            }
            ("GET" | "PUT", path) if path.starts_with("blobs/") => {
                let hash = &path[6..];
                let dest = object(&self.root.inner.lock().unwrap().path, hash)?;
                if method == "GET" {
                    require(open_file(&dest)?.metadata()?.len() <= 65536, LIMIT)?;
                    let body = read(&dest, 65536)?;
                    require(digest(&body) == hash, INTEGRITY)?;
                    return Ok(Response {
                        status: 200,
                        stream: None,
                        media: "application/octet-stream",
                        body,
                    });
                }
                require(body.len() <= 65536, LIMIT)?;
                let exists = present(&dest)?;
                self.root.store_sync_object(
                    &Blob {
                        sha256: hash.into(),
                        bytes: Sequence(body.len() as i64),
                    },
                    body,
                )?;
                Ok(Response {
                    status: if exists { 204 } else { 201 },
                    stream: None,
                    media: "application/octet-stream",
                    body: vec![],
                })
            }
            _ => Err(Error("not_found")),
        }
    }
}
impl Root {
    pub fn signed_probe(
        &self,
        server: &str,
        epoch: Option<&str>,
        entitlement: &str,
        domains: Option<Value>,
    ) -> Result<Value> {
        self.signed_channel_probe(server, epoch, entitlement, domains, None)
    }
    pub(in crate::workspace) fn signed_channel_probe(
        &self,
        server: &str,
        epoch: Option<&str>,
        entitlement: &str,
        domains: Option<Value>,
        channel: Option<&Channel>,
    ) -> Result<Value> {
        let public = self.prepare_sync_identity()?;
        let g = self.generation();
        let mut r = json!({"requiredFeatures":required_features(),"protocol":2,"spaceId":g.space_id,"deviceId":g.device_id,"entitlement":entitlement,"nonce":id()?,"devicePublicKey":public,"deviceSignature":""});
        let join = domains.is_none();
        if let Some(channel) = channel {
            r["hubBinding"] = json!(channel.binding()?);
        }
        if let Some(domains) = domains {
            r["domains"] = domains;
            let epoch_name = epoch.unwrap_or_default();
            let s = self.inner.lock().unwrap();
            s.check()?;
            let after = cursor(&s.db[1], &g.space_id, epoch_name)?.2;
            r["afterSeq"] = json!(Sequence(after));
            if s.sync_binding()?["serverKey"] == server
                && let Some(position) = s.position(epoch_name, after)?
            {
                r["position"] = position
            }
            r["platform"] = json!(std::env::consts::OS);
            r["epoch"] = json!(epoch)
        } else if let Some(epoch) = epoch {
            r["epoch"] = json!(epoch)
        }
        r["deviceSignature"] = json!(
            B64.encode(
                self.signing_identity()?
                    .sign(&signing_bytes(&r, server, join)?)
                    .to_bytes()
            )
        );
        Ok(r)
    }
}
impl Root {
    pub(crate) fn member_generation(&self, epoch: &str) -> Result<Option<String>> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        Ok(member(&s.db[0], epoch, &s.g.device_id)?
            .filter(|m| !m.revoked && !m.retired)
            .map(|m| m.generation))
    }
    pub(crate) fn revoke_member(&self, epoch: &str, device: &str) -> Result<Value> {
        let signing = self.signing_identity()?;
        let s = self.inner.lock().unwrap();
        s.check()?;
        let m = member(&s.db[0], epoch, device)?.ok_or(DENY)?;
        require(!m.revoked, REVOKED)?;
        let seal = json!({"epoch":epoch,"deviceId":device,"generation":m.generation,"publicKey":m.public_key,"latestSeq":Sequence(cursor(&s.db[1],&s.g.space_id,epoch)?.0)});
        let proof = json!({"seal":seal,"signature":STANDARD.encode(signing.sign(&encode(&seal)?).to_bytes())});
        s.db[1].execute("INSERT OR REPLACE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'member',?,?)",params![format!("sealed:{epoch}"),m.generation,encode(&proof)?])?;
        require(s.db[0].execute("UPDATE app_settings SET value_json=json_set(value_json,'$.revoked',json('true')) WHERE scope=? AND setting_key=?",params![format!("sync-v1-members:{epoch}"),device])?==1,DENY)?;
        Ok(proof)
    }
}
