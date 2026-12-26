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
    platform: String,
}
#[derive(Clone, Copy)]
pub(crate) struct WriteApproval<'a> {
    pub remote: &'a dyn Fn() -> Result<()>,
    pub order: Option<&'a Mutex<()>>,
    pub current: &'a dyn Fn() -> Result<()>,
}
impl<'a> WriteApproval<'a> {
    pub(in crate::workspace::sync) fn direct(remote: &'a dyn Fn() -> Result<()>) -> Self {
        Self {
            remote,
            order: None,
            current: &|| Ok(()),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecisionSource {
    Peer,
    LocalQueue,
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
        self.admit(&s.db[0], device, key, true, "")
    }
    fn admit(
        &self,
        db: &Connection,
        device: &str,
        key: &str,
        explicit: bool,
        platform: &str,
    ) -> Result<String> {
        require(is_id(device) && public(key)?.len() == 32, AUTH)?;
        if let Some(m) = member(db, &self.epoch, device)? {
            require(m.public_key == key, AUTH)?;
            if !m.revoked {
                if !platform.is_empty() && m.platform != platform {
                    db.execute("UPDATE app_settings SET value_json=json_set(value_json,'$.platform',?) WHERE scope=? AND setting_key=?",params![platform,format!("sync-v1-members:{}",self.epoch),device])?;
                }
                return Ok(m.generation);
            }
            require(explicit, REVOKED)?
        }
        let n:i64=db.query_row("SELECT count(*) FROM app_settings WHERE scope=? AND json_extract(value_json,'$.revoked')=0",[format!("sync-v1-members:{}",self.epoch)],|r|r.get(0))?;
        require(n < 128, DENY)?;
        let m = Member {
            generation: id()?,
            public_key: key.into(),
            revoked: false,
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
        let m = member(&s.db[0], &self.epoch, text(&grant, "deviceId"))?.ok_or(DENY)?;
        require(!m.revoked && grant["generation"] == m.generation, REVOKED)?;
        s.check_peer(&self.epoch, text(&grant, "deviceId"))?;
        Ok(grant)
    }
    pub fn handshake(
        &self,
        r: &Value,
        join: bool,
        transport_allowed: bool,
        ms: i64,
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
                json!({"requiredFeatures":[SPARSE_FORMAT],"protocol":2,"spaceId":g.space_id,"epoch":self.epoch}),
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
        require(
            s.sync_binding()?.is_null() || s.g.device_id != device,
            REVOKED,
        )?;
        let core = s.db[0].unchecked_transaction()?;
        let admitting = member(&core, &self.epoch, device)?.is_none();
        let generation = self.admit(&core, device, key, false, text(r, "platform"))?;
        let mut maintenance = s.handshake_seal(
            &self.epoch,
            device,
            &generation,
            after,
            &r["position"],
            admitting,
        )?;
        maintenance["peers"] = json!(database::rows(
            &core,
            &format!(
                "SELECT setting_key AS device,value_json AS membership FROM app_settings WHERE scope='sync-v1-members:{}' ORDER BY setting_key",
                self.epoch
            )
        )?);
        core.commit()?;
        let (latest, floor, _) = cursor(&s.db[1], space, &self.epoch)?;
        let lease=self.token("lease",&json!({"readOnly":false,"accountId":self.account,"spaceId":space,"epoch":self.epoch,"deviceId":device,"generation":generation,"domains":eligible,"expires":expires}))?;
        Ok(
            json!({"requiredFeatures":[SPARSE_FORMAT],"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor),"protocol":2,"spaceId":space,"serverTimeMs":Sequence(ms),"domains":supported,"lease":lease,"leaseExpiresAtMs":Sequence(expires),"baselineRequired":after.0<floor,"maintenance":maintenance}),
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
        let d = s.mutate_decision(epoch, "hub", |d, counts| s.seal(d, counts, ""))?;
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
        self.push_checked(token, frames, ms, WriteApproval::direct(&|| Ok(())))
    }
    pub(in crate::workspace::sync) fn push_checked(
        &self,
        token: &str,
        frames: &[&[u8]],
        ms: i64,
        approval: WriteApproval<'_>,
    ) -> Result<Vec<Value>> {
        self.decide(token, frames, ms, approval, DecisionSource::Peer)
    }
    pub(crate) fn consume_local(
        &self,
        token: &str,
        authorize: &dyn Fn() -> Result<()>,
        ms: i64,
    ) -> Result<usize> {
        authorize()?;
        let page = self.root.pending_batches(&self.epoch)?;
        if page.is_empty() {
            return Ok(0);
        }
        let candidates: Vec<&[u8]> = page.iter().map(Vec::as_slice).collect();
        let approval = WriteApproval {
            remote: authorize,
            order: None,
            current: authorize,
        };
        Ok(self
            .decide(token, &candidates, ms, approval, DecisionSource::LocalQueue)?
            .len())
    }
    fn decide(
        &self,
        token: &str,
        frames: &[&[u8]],
        ms: i64,
        approval: WriteApproval<'_>,
        source: DecisionSource,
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
        if source == DecisionSource::LocalQueue {
            require(
                authority["role"] == "hub"
                    && authority["epoch"] == self.epoch
                    && origin.device_id == device,
                DENY,
            )?;
        }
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
                for blob in u.changes.iter().flat_map(|c| &c.blobs) {
                    verify_object(&base, blob)?
                }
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
        while let Some((file, _, _)) = remaining.first() {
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
            let (_publication, mut controls, s, approved) = loop {
                attempts += 1;
                let consumed = self.root.drain_history(&self.epoch)?;
                (approval.remote)()?;
                let approved = Instant::now();
                let publication = approval.order.map(|order| order.lock().unwrap());
                (approval.current)()?;
                let controls = self.writer.lock().unwrap();
                self.grant(token, request_time())?;
                let s = self.root.inner.lock().unwrap();
                s.check()?;
                require(s.g == origin && s.sync_binding()? == authority, CONFLICT)?;
                require(
                    device == s.g.device_id || !s.baseline_has_local_edits(&self.epoch)?,
                    PENDING,
                )?;
                if approved.elapsed() <= Duration::from_millis(100)
                    && Root::history_drained(&s, consumed).is_ok()
                {
                    break (publication, controls, s, approved);
                }
                require(attempts < 3, PENDING)?;
            };
            let lock_start = Instant::now();
            let active = member(&s.db[0], &self.epoch, device)?.ok_or(DENY)?;
            require(
                !active.revoked
                    && active.generation == grant["generation"]
                    && public(&active.public_key)? == key,
                REVOKED,
            )?;
            let g = s.g.clone();
            let path = s.path.clone();
            let tx = s.db[1].unchecked_transaction()?;
            s.check_peer(&self.epoch, device)?;
            let mut stop = false;
            let mut changes = Vec::new();
            for (index, (_, batch, hash)) in remaining[..take].iter().enumerate() {
                tx.execute_batch("SAVEPOINT sync_item")?;
                if source == DecisionSource::LocalQueue {
                    require(tx.prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND body_sha256=? AND status IN ('queued','sent')")?.exists(params![self.epoch,batch.request_id,hash])?, CONFLICT)?;
                }
                let receipt = match commit(&s, &path, &g.space_id, device, batch, hash) {
                    Ok((value, committed)) => {
                        if source == DecisionSource::LocalQueue {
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
                if stop {
                    take = index + 1;
                    break;
                }
            }
            (approval.current)()?;
            require(
                approval.order.is_none() || approved.elapsed() <= Duration::from_millis(100),
                PENDING,
            )?;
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
            let mut s = self.root.inner.lock().unwrap();
            let publish = Instant::now();
            s.check()?;
            require(g == s.g, CONFLICT)?;
            let tx = s.db[1].transaction()?;
            let complete = publish_log(&tx, &g.space_id, &self.epoch)?;
            tx.commit()?;
            require(complete, PENDING)?;
            s.changed();
            drop(s);
            self.root.committed(&changes);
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
        if after.0 < floor {
            let baseline=self.token("baseline",&json!({"deviceId":grant["deviceId"],"epoch":self.epoch,"spaceId":s.g.space_id,"accountId":self.account,"sequence":Sequence(floor),"after":"","expires":ms/1000+600}))?;
            return Ok(
                json!({"error":"baseline_required","epoch":self.epoch,"checkpointSeq":Sequence(floor),"baselineToken":baseline,"expiresInSeconds":600}),
            );
        }
        require(after.0 <= latest && limit > 0, INVALID)?;
        let mut stmt=db.prepare("SELECT body FROM hub_sync_log WHERE published=1 AND server_seq>? AND server_seq<=? ORDER BY server_seq LIMIT ?")?;
        let mut entries = vec![];
        let mut bytes = 256;
        for row in stmt.query_map(params![after.0, latest, limit.min(512)], |r| {
            r.get::<_, Vec<u8>>(0)
        })? {
            let body = row?;
            bytes += body.len() + 1;
            if bytes > MAX_PULL {
                require(!entries.is_empty(), LIMIT)?;
                break;
            }
            entries.push(parse(&body)?)
        }
        Ok(
            json!({"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor),"entries":entries,"nextAfterSeq":Sequence(after.0+entries.len() as i64),"hasMore":after.0+(entries.len() as i64)<latest}),
        )
    }
}
fn compact(s: &Stores, epoch: &str, at: i64) -> Result<()> {
    let tx = s.db[1].unchecked_transaction()?;
    s.check_sync_write(epoch)?;
    tx.execute(
        "DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq>0 AND replaced_at<=?",
        [at - 600],
    )?;
    let (visible, floor, _) = cursor(&tx, &s.g.space_id, epoch)?;
    if visible>floor
        && tx.prepare("SELECT 1 FROM sync_cursor WHERE epoch=? AND visible_seq=latest_seq")?.exists([epoch])?
        && !tx.prepare("SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*'")?.exists([])?
        && (visible-floor>=100000||tx.prepare("SELECT 1 FROM hub_sync_log WHERE server_seq>? AND created_at<=?")?.exists([floor,at-30*86400])?)
    {
        let mut entities=tx.prepare("SELECT domain,type,entity_id FROM sync_entity_clock ORDER BY domain,type,entity_id")?;
        let mut rows=entities.query([])?;
        let mut saved=false;
        while let Some(r)=rows.next()?{
            let (domain,kind,key):(String,String,String)=(r.get(0)?,r.get(1)?,r.get(2)?);
            let entity=read_entity(&tx,&domain,&kind,&key)?;
            tx.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(?,?,?,?,?)",params![visible,domain,kind,key,encode(&entity)?])?;
            saved=true;
        }
        if saved{
            tx.execute("UPDATE hub_sync_checkpoint SET replaced_at=? WHERE checkpoint_seq=? AND checkpoint_seq>0 AND replaced_at IS NULL",[at,floor])?;
            tx.execute("DELETE FROM hub_sync_log WHERE server_seq<=?",[visible])?;
            tx.execute("UPDATE sync_cursor SET floor_seq=? WHERE space_id=? AND epoch=?",params![visible,s.g.space_id,epoch])?;
        }
    }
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
        let (unit, mut result) = project_unit(db, path, u, None)?;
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
    require(body.len() < MAX_PULL - 256, LIMIT)?;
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
                Some(WriteApproval::direct(&|| Ok(())))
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
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let endpoint = path
            .strip_prefix(PREFIX)
            .and_then(|p| p.strip_prefix('/'))
            .ok_or(Error("not_found"))?;
        let query = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<BTreeMap<_, _>>();
        if method == "POST" && matches!(endpoint, "handshake" | "space-join") {
            require(body.len() <= 16384, LIMIT)?;
            return match self.handshake(
                &parse(body)?,
                endpoint == "space-join",
                confirm.is_some(),
                ms,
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
            ("POST", "receipt") => answer(200, self.receipt(token, &parse(body)?, ms)?),
            ("POST", "push") => answer(
                200,
                self.push_checked(token, &[body], ms, confirm)?.remove(0),
            ),
            ("POST", "push-window") => {
                let reply = answer(
                    200,
                    json!({"receipts":self.push_checked(token,&frames(body)?,ms,confirm)?}),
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
                    let mut stmt=s.db[1].prepare("SELECT domain||':'||type||'/'||entity_id,body FROM hub_sync_checkpoint WHERE checkpoint_seq=? AND domain||':'||type||'/'||entity_id>? ORDER BY 1 LIMIT ?")?;
                    let mut rows = vec![];
                    let mut last = String::new();
                    let mut page = Value::Null;
                    let mut size = 1024;
                    for entry in stmt
                        .query_map(params![seq.0, text(&baseline, "after"), limit + 1], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                        })?
                    {
                        let (key, raw) = entry?;
                        size += raw.len() + 1;
                        if rows.len() == limit || size > MAX_PULL {
                            require(!rows.is_empty(), LIMIT)?;
                            baseline["after"] = json!(last);
                            page = json!(self.token("page", &baseline)?);
                            break;
                        }
                        last = key;
                        rows.push(parse(&raw)?)
                    }
                    return answer(
                        200,
                        json!({"epoch":self.epoch,"checkpointSeq":seq,"entities":rows,"nextPageToken":page}),
                    );
                }
                let after: Sequence = serde_json::from_value(json!(query.get("afterSeq")))?;
                let page = self.pull(token, after, limit, ms)?;
                answer(if page["error"].is_null() { 200 } else { 410 }, page)
            }
            ("GET", "events") => {
                let (latest, floor, _) = self.root.watermark(&self.epoch)?;
                let event = json!({"epoch":self.epoch,"latestSeq":Sequence(latest),"floorSeq":Sequence(floor)});
                Ok(Response {
                    status: 200,
                    stream: None,
                    media: "text/event-stream",
                    body: format!("id: {latest}\nevent: latest\ndata: {event}\n\n").into_bytes(),
                })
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
            ("POST", "blob-window") => {
                let blocks = frames(body)?;
                let mut seen = BTreeSet::new();
                let mut objects = vec![];
                for block in blocks {
                    require(block.len() >= 64, INVALID)?;
                    let (hash, bytes) = block.split_at(64);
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
                            .all(|b| hash_valid(&b.sha256) && b.bytes.0 <= MAX_OBJECT as i64),
                    INVALID,
                )?;
                blobs.retain(|b| self.root.sync_object(b).is_err());
                answer(200, json!({"missing":blobs}))
            }
            ("GET" | "PUT", path) if path.starts_with("blobs/") => {
                let hash = &path[6..];
                let dest = object(&self.root.inner.lock().unwrap().path, hash)?;
                if method == "GET" {
                    let body = read(&dest, MAX_OBJECT as u64)?;
                    require(digest(&body) == hash, INTEGRITY)?;
                    return Ok(Response {
                        status: 200,
                        stream: None,
                        media: "application/octet-stream",
                        body,
                    });
                }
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
        let public = self.prepare_sync_identity()?;
        let g = self.generation();
        let mut r = json!({"requiredFeatures":[SPARSE_FORMAT],"protocol":2,"spaceId":g.space_id,"deviceId":g.device_id,"entitlement":entitlement,"nonce":id()?,"devicePublicKey":public,"deviceSignature":""});
        let join = domains.is_none();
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
            .filter(|m| !m.revoked)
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
