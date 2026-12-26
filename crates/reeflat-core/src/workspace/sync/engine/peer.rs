use super::*;
const WAIT: Error = Error("peer_waiting_dependency");
const FORK: Error = Error("peer_stream_fork");
const REFRESH: Error = Error("peer_entitlement_refresh_required");
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PeerScope {
    pub required_features: Vec<String>,
    pub protocol: u8,
    pub space_id: String,
    pub mode_epoch: String,
}
impl PeerScope {
    pub fn new(space: &str, epoch: &str) -> Result<Self> {
        require(is_id(space) && is_id(epoch) && space != epoch, INVALID)?;
        Ok(Self {
            required_features: vec![SPARSE_FORMAT.into()],
            protocol: 2,
            space_id: space.into(),
            mode_epoch: epoch.into(),
        })
    }
}
fn signed<T: Serialize>(kind: &str, v: &T) -> Result<Vec<u8>> {
    encode(&("reeflat-workspace-peer:1", kind, v))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMember {
    #[serde(flatten)]
    pub scope: PeerScope,
    pub account_id: String,
    pub device_id: String,
    pub stream_id: String,
    pub generation: String,
    pub public_key: String,
    pub revision: Sequence,
    pub revoked: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SignedMember {
    #[serde(flatten)]
    pub member: PeerMember,
    pub signature: String,
}
impl SignedMember {
    pub fn check(&self, scope: &PeerScope, admin: &[u8]) -> Result<()> {
        let m = &self.member;
        require(
            &m.scope == scope
                && scope == &PeerScope::new(&scope.space_id, &scope.mode_epoch)?
                && is_id(&m.device_id)
                && is_id(&m.generation)
                && is_id(&m.stream_id)
                && m.stream_id != m.device_id
                && m.revision.0 > 0
                && decode(&m.public_key)?.len() == 32,
            DENY,
        )?;
        verify_signature(admin, &signed("member", m)?, &decode(&self.signature)?)
    }
    pub fn store(&self, s3: &S3, keys: &RelayKeys) -> Result<()> {
        let bytes = encode(self)?;
        let name = format!(
            "members/{}/{:020}-{}.enc",
            self.member.device_id,
            self.member.revision.0,
            keys.opaque("member", &Sha256::digest(&bytes))?
        );
        s3.put(keys, "member", &name, &bytes)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    #[serde(flatten)]
    scope: PeerScope,
    account_id: String,
    device_id: String,
    generation: String,
    stream_id: String,
    nonce: String,
    expires_at: i64,
    audience: String,
    role: String,
}
#[derive(Clone)]
pub struct PeerTrust {
    pub scope: PeerScope,
    pub account: String,
    pub administrator: Vec<u8>,
    pub verified_at: i64,
    pub paused: bool,
}
impl PeerTrust {
    fn check(&self, m: &SignedMember, ms: i64) -> Result<()> {
        require(
            !self.paused && (0..=604800).contains(&(ms / 1000 - self.verified_at)),
            REFRESH,
        )?;
        m.check(&self.scope, &self.administrator)?;
        require(
            !m.member.revoked && m.member.account_id == self.account,
            DENY,
        )
    }
    pub fn offer(
        &self,
        member: &SignedMember,
        audience: &str,
        role: &str,
        ms: i64,
    ) -> Result<Challenge> {
        self.check(member, ms)?;
        let m = &member.member;
        require(
            is_id(audience) && matches!(role, "server" | "client") && audience != m.device_id,
            DENY,
        )?;
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| BAD)?;
        Ok(Challenge {
            scope: self.scope.clone(),
            account_id: self.account.clone(),
            device_id: m.device_id.clone(),
            generation: m.generation.clone(),
            stream_id: m.stream_id.clone(),
            nonce: hex(&nonce),
            expires_at: ms + 120000,
            audience: audience.into(),
            role: role.into(),
        })
    }
    pub fn accept(
        &self,
        member: &SignedMember,
        challenge: Challenge,
        proof: &[u8],
        ms: i64,
    ) -> Result<DirectLease> {
        self.check(member, ms)?;
        let m = &member.member;
        require(
            challenge.scope == self.scope
                && challenge.account_id == self.account
                && challenge.device_id == m.device_id
                && challenge.generation == m.generation
                && challenge.stream_id == m.stream_id
                && (1..=120000).contains(&(challenge.expires_at - ms)),
            DENY,
        )?;
        verify_signature(
            &decode(&m.public_key)?,
            &signed("challenge", &challenge)?,
            proof,
        )?;
        Ok(DirectLease(challenge))
    }
}
pub struct DirectLease(Challenge);
impl DirectLease {
    pub fn sealed(
        &self,
        trust: &PeerTrust,
        member: &SignedMember,
        ms: i64,
        source: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        trust.check(member, ms)?;
        require(
            self.0.expires_at > ms
                && member.member.device_id == self.0.device_id
                && member.member.generation == self.0.generation
                && self.0.scope == trust.scope,
            DENY,
        )?;
        source()
    }
}
impl Root {
    pub fn sign_member(&self, m: PeerMember) -> Result<SignedMember> {
        let key = self.signing_identity()?;
        let signature = STANDARD.encode(key.sign(&signed("member", &m)?).to_bytes());
        let record = SignedMember {
            member: m,
            signature,
        };
        record.check(&record.member.scope, key.verifying_key().as_bytes())?;
        Ok(record)
    }
    pub fn answer_peer(
        &self,
        challenge: &Challenge,
        audience: &str,
        role: &str,
        ms: i64,
    ) -> Result<Vec<u8>> {
        let g = self.generation();
        require(
            challenge.scope.space_id == g.space_id
                && challenge.device_id == g.device_id
                && challenge.role == role
                && challenge.audience == audience
                && (1..=120000).contains(&(challenge.expires_at - ms)),
            DENY,
        )?;
        Ok(self
            .signing_identity()?
            .sign(&signed("challenge", challenge)?)
            .to_bytes()
            .to_vec())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mutation {
    request_id: String,
    unit: Unit,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerBatch {
    #[serde(flatten)]
    scope: PeerScope,
    stream_id: String,
    device_id: String,
    seq: Sequence,
    request_id: String,
    observed_heads: BTreeMap<String, Sequence>,
    units: Vec<Mutation>,
    blobs: Vec<Blob>,
}
#[derive(Serialize, Deserialize)]
struct SealedBatch {
    #[serde(flatten)]
    batch: PeerBatch,
    digest: String,
    signature: String,
}
fn blob_name(keys: &RelayKeys, hash: &str) -> Result<String> {
    require(hash_valid(hash), INVALID)?;
    let raw = (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&hash[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    Ok(format!("blobs/{}", keys.opaque("", &raw)?))
}
pub struct RelayStream<'a> {
    pub trust: &'a PeerTrust,
    pub member: &'a SignedMember,
    pub s3: &'a S3,
    pub keys: &'a RelayKeys,
}
impl RelayStream<'_> {
    fn head(&self) -> String {
        format!("writers/{}/head.enc", self.member.member.stream_id)
    }
    fn folder(&self) -> String {
        format!("writers/{}/batches", self.member.member.stream_id)
    }
    fn name(&self, seq: Sequence, hash: &[u8]) -> Result<String> {
        Ok(format!(
            "{}/{:020}-{}.enc",
            self.folder(),
            seq.0,
            self.keys.opaque("batch", hash)?
        ))
    }
    fn validate(&self, b: &PeerBatch, ms: i64) -> Result<()> {
        self.trust.check(self.member, ms)?;
        let m = &self.member.member;
        require(
            b.scope == self.trust.scope
                && b.device_id == m.device_id
                && b.stream_id == m.stream_id
                && b.seq.0 > 0
                && b.observed_heads.len() <= 128
                && b.observed_heads
                    .get(&b.stream_id)
                    .copied()
                    .unwrap_or_default()
                    .0
                    == b.seq.0 - 1
                && b.observed_heads.iter().all(|(k, n)| is_id(k) && n.0 > 0)
                && !b.units.is_empty()
                && b.units.iter().map(|u| u.unit.changes.len()).sum::<usize>() <= 128
                && is_id(&b.request_id),
            DENY,
        )?;
        let mut refs = BTreeMap::new();
        let mut requests = BTreeSet::new();
        for u in &b.units {
            let t = &u.unit.transaction;
            require(
                t.writer_id == m.device_id
                    && u.request_id == t.request_id
                    && requests.insert(&u.request_id)
                    && t.member_generation == m.generation,
                DENY,
            )?;
            u.unit.verify(
                &b.scope.space_id,
                &b.scope.mode_epoch,
                &decode(&m.public_key)?,
            )?;
            for blob in u.unit.changes.iter().flat_map(|c| &c.blobs) {
                refs.insert(&blob.sha256, blob.bytes);
            }
        }
        require(
            b.blobs.len() == refs.len()
                && b.blobs
                    .iter()
                    .all(|o| refs.remove(&o.sha256) == Some(o.bytes)),
            MISSING,
        )
    }
    pub fn publish(
        &self,
        root: &Root,
        batch: Batch,
        heads: BTreeMap<String, Sequence>,
        ms: i64,
    ) -> Result<String> {
        let m = &self.member.member;
        let stream = &m.stream_id;
        require(
            root.generation().device_id == m.device_id
                && batch.epoch == m.scope.mode_epoch
                && root.prepare_sync_identity()? == B64.encode(decode(&m.public_key)?),
            DENY,
        )?;
        let seq = Sequence(
            heads
                .get(stream)
                .copied()
                .unwrap_or_default()
                .0
                .checked_add(1)
                .ok_or(LIMIT)?,
        );
        let mut blobs = BTreeMap::new();
        for blob in batch
            .units
            .iter()
            .flat_map(|u| &u.changes)
            .flat_map(|c| &c.blobs)
        {
            blobs.insert(blob.sha256.clone(), blob.clone());
        }
        let b = PeerBatch {
            scope: m.scope.clone(),
            device_id: m.device_id.clone(),
            stream_id: stream.clone(),
            seq,
            request_id: batch.request_id,
            observed_heads: heads,
            units: batch
                .units
                .into_iter()
                .map(|unit| Mutation {
                    request_id: unit.transaction.request_id.clone(),
                    unit,
                })
                .collect(),
            blobs: blobs.into_values().collect(),
        };
        self.validate(&b, ms)?;
        let body = signed("batch", &b)?;
        require(body.len() <= MAX_BATCH, LIMIT)?;
        let name = self.name(seq, &Sha256::digest(&body))?;
        let names = self.s3.list(&self.folder())?;
        let prefix = format!("{}/{:020}-", self.folder(), seq.0);
        require(
            !names.iter().any(|n| n.starts_with(&prefix) && *n != name),
            FORK,
        )?;
        if seq.0 > 1 {
            let prior = format!("{}/{:020}-", self.folder(), seq.0 - 1);
            require(
                names.iter().filter(|k| k.starts_with(&prior)).count() == 1,
                WAIT,
            )?
        }
        for blob in &b.blobs {
            let mut bytes = vec![];
            root.sync_object(blob)?.read_to_end(&mut bytes)?;
            self.s3.put(
                self.keys,
                "blob",
                &blob_name(self.keys, &blob.sha256)?,
                &bytes,
            )?
        }
        let sealed = SealedBatch {
            batch: b,
            digest: digest(&body),
            signature: STANDARD.encode(root.signing_identity()?.sign(&body).to_bytes()),
        };
        self.s3.put(self.keys, "batch", &name, &encode(&sealed)?)?;
        self.s3.put(
            self.keys,
            "head",
            &self.head(),
            &encode(&json!({"sequence":seq,"key":name}))?,
        )?;
        Ok(name)
    }
    pub fn next(
        &self,
        root: &Root,
        heads: &BTreeMap<String, Sequence>,
        ms: i64,
        mut direct: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Option<Batch>> {
        self.trust.check(self.member, ms)?;
        require(
            root.generation().space_id == self.trust.scope.space_id,
            DENY,
        )?;
        let stream = &self.member.member.stream_id;
        let seq = Sequence(
            heads
                .get(stream)
                .copied()
                .unwrap_or_default()
                .0
                .checked_add(1)
                .ok_or(LIMIT)?,
        );
        let prefix = format!("{}/{:020}-", self.folder(), seq.0);
        let names = self.s3.list(&self.folder())?;
        let mut matches = names.iter().filter(|n| n.starts_with(&prefix));
        let Some(name) = matches.next() else {
            require(!names.iter().any(|n| n > &prefix), WAIT)?;
            return Ok(None);
        };
        require(matches.next().is_none(), FORK)?;
        let bytes = self
            .s3
            .fetch(self.keys, "batch", name, direct(name).as_deref())?;
        require(bytes.len() <= MAX_BATCH + 1024, LIMIT)?;
        let sealed: SealedBatch = serde_json::from_slice(&bytes)?;
        let b = sealed.batch;
        self.validate(&b, ms)?;
        let body = signed("batch", &b)?;
        require(
            b.seq == seq
                && sealed.digest == digest(&body)
                && *name == self.name(seq, &Sha256::digest(&body))?,
            FORK,
        )?;
        verify_signature(
            &decode(&self.member.member.public_key)?,
            &body,
            &decode(&sealed.signature)?,
        )?;
        require(
            b.observed_heads
                .iter()
                .all(|(k, v)| heads.get(k).is_some_and(|n| n >= v)),
            WAIT,
        )?;
        for blob in &b.blobs {
            let name = blob_name(self.keys, &blob.sha256)?;
            let raw = self
                .s3
                .fetch(self.keys, "blob", &name, direct(&name).as_deref())?;
            require(
                raw.len() == blob.bytes.0 as usize && digest(&raw) == blob.sha256,
                INTEGRITY,
            )?;
            root.store_sync_object(blob, raw.as_slice())?
        }
        Ok(Some(Batch {
            epoch: b.scope.mode_epoch,
            request_id: b.request_id,
            units: b.units.into_iter().map(|u| u.unit).collect(),
        }))
    }
}
pub const PEER_PREFIX: &str = "/api/sync/peer/";
pub struct LanPeer {
    root: Arc<Root>,
    trust: PeerTrust,
    approved: BTreeMap<String, SignedMember>,
    pending: BTreeMap<String, (std::net::IpAddr, Challenge)>,
    leases: BTreeMap<String, (std::net::IpAddr, DirectLease)>,
}
impl LanPeer {
    pub fn new(root: Arc<Root>, trust: PeerTrust) -> Result<Self> {
        require(root.generation().space_id == trust.scope.space_id, DENY)?;
        Ok(Self {
            root,
            trust,
            approved: BTreeMap::new(),
            pending: BTreeMap::new(),
            leases: BTreeMap::new(),
        })
    }
    pub fn update(&mut self, record: SignedMember) -> Result<()> {
        record.check(&self.trust.scope, &self.trust.administrator)?;
        let m = &record.member;
        let device = &m.device_id;
        require(
            m.account_id == self.trust.account
                && self
                    .approved
                    .get(device)
                    .map_or(self.approved.len() < 128, |old| {
                        m.revision > old.member.revision
                    }),
            DENY,
        )?;
        self.pending.retain(|_, (_, p)| p.device_id != *device);
        self.leases.retain(|_, (_, l)| l.0.device_id != *device);
        self.approved.insert(device.clone(), record);
        Ok(())
    }
    pub fn control(
        &mut self,
        target: &str,
        ip: std::net::IpAddr,
        bytes: &[u8],
        ms: i64,
    ) -> Result<Value> {
        require(bytes.len() <= 16384, LIMIT)?;
        let request = parse(bytes)?;
        let device = text(&request, "device");
        let remote = self.approved.get(device).ok_or(DENY)?;
        let local = self.root.generation().device_id;
        let own = self.approved.get(&local).ok_or(DENY)?;
        self.trust.check(own, ms)?;
        self.trust.check(remote, ms)?;
        self.pending.retain(|_, (_, p)| p.expires_at > ms);
        self.leases.retain(|_, (_, l)| l.0.expires_at > ms);
        match target.strip_prefix(PEER_PREFIX) {
            Some("offer") => {
                require(self.pending.len() < 256, LIMIT)?;
                let incoming: Challenge = serde_json::from_value(request["challenge"].clone())?;
                require(
                    incoming.scope == self.trust.scope
                        && incoming.generation == own.member.generation
                        && incoming.stream_id == own.member.stream_id
                        && incoming.account_id == self.trust.account,
                    DENY,
                )?;
                let signature = self.root.answer_peer(&incoming, device, "server", ms)?;
                let challenge = self.trust.offer(remote, &local, "client", ms)?;
                let result = json!({"signature":STANDARD.encode(signature),"challenge":challenge});
                self.pending
                    .insert(challenge.nonce.clone(), (ip, challenge));
                Ok(result)
            }
            Some("accept") => {
                let nonce = text(&request, "nonce");
                require(
                    self.pending
                        .get(nonce)
                        .is_some_and(|(addr, c)| *addr == ip && c.device_id == device)
                        && request["presence"].is_null(),
                    DENY,
                )?;
                let (_, challenge) = self.pending.remove(nonce).ok_or(DENY)?;
                let lease = self.trust.accept(
                    remote,
                    challenge,
                    &decode(text(&request, "signature"))?,
                    ms,
                )?;
                let mut entropy = [0; 32];
                getrandom::fill(&mut entropy).map_err(|_| BAD)?;
                let token = B64.encode(entropy);
                self.leases.retain(|_, (_, l)| l.0.device_id != device);
                self.leases.insert(token.clone(), (ip, lease));
                Ok(json!({"token":token}))
            }
            _ => Err(INVALID),
        }
    }
    pub fn sealed(
        &self,
        target: &str,
        ip: std::net::IpAddr,
        bearer: &str,
        ms: i64,
        fetch: impl FnOnce(&str) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let (addr, lease) = self
            .leases
            .get(bearer.strip_prefix("Bearer ").ok_or(DENY)?)
            .ok_or(DENY)?;
        require(*addr == ip, DENY)?;
        let query = target
            .strip_prefix("/api/sync/peer/sealed?")
            .ok_or(INVALID)?;
        let pairs = url::form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>();
        require(pairs.len() == 1 && pairs[0].0 == "key", INVALID)?;
        let key = pairs[0].1.as_ref();
        require(
            (key.starts_with("blobs/")
                || key.starts_with("writers/")
                || key.starts_with("members/")
                || key.starts_with("checkpoints/"))
                && key.len() < 1024
                && key.split('/').all(|k| {
                    !k.is_empty()
                        && k != "."
                        && k != ".."
                        && k.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                }),
            DENY,
        )?;
        lease.sealed(
            &self.trust,
            self.approved.get(&lease.0.device_id).ok_or(DENY)?,
            ms,
            || fetch(key),
        )
    }
}
impl RelayStream<'_> {
    pub fn receive(
        &self,
        root: &Root,
        ms: i64,
        direct: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Vec<Value>> {
        let name = format!("peer-heads:{}", self.trust.scope.mode_epoch);
        let snapshot = |db: &Connection| -> Result<BTreeMap<String, Sequence>> {
            Ok(serde_json::from_value(
                graph_value(db, &name)?.unwrap_or(json!({})),
            )?)
        };
        let (mut heads, generation, path) = {
            let s = root.inner.lock().unwrap();
            s.check()?;
            require(!s.offline, DENY)?;
            (snapshot(&s.db[1])?, s.g.clone(), s.path.clone())
        };
        let Some(batch) = self.next(root, &heads, ms, direct)? else {
            return Ok(vec![]);
        };
        let consumed = root.drain_history(&self.trust.scope.mode_epoch)?;
        let mut s = root.inner.lock().unwrap();
        s.check()?;
        Root::history_drained(&s, consumed)?;
        require(s.g == generation, CONFLICT)?;
        let tx = s.db[1].transaction()?;
        require(snapshot(&tx)? == heads, CONFLICT)?;
        let mut events = vec![];
        for u in &batch.units {
            require(transaction(&tx, &u.transaction.id)?.is_none(), FORK)?;
            if project_unit(&tx, &path, u, None)?.1["echo"] == true {
                continue;
            }
            for c in &u.changes {
                events.push(c.invalidation(&tx, &batch.request_id, 0)?)
            }
        }
        let head = heads
            .entry(self.member.member.stream_id.clone())
            .or_default();
        head.0 = head.0.checked_add(1).ok_or(LIMIT)?;
        if self.member.member.device_id == generation.device_id {
            require(tx.execute("UPDATE sync_outbox SET status='terminal',server_seq=? WHERE epoch=? AND request_id=? AND body_sha256=? AND status IN ('sent','queued')",params![head.0,batch.epoch,batch.request_id,digest(encode(&batch)?)])?==1,FORK)?;
        }
        save_graph(&tx, &name, &json!(heads))?;
        tx.commit()?;
        s.changed();
        drop(s);
        root.committed(&events);
        Ok(events)
    }
}
impl RelayStream<'_> {
    pub fn flush(&self, root: &Root, ms: i64) -> Result<usize> {
        let epoch = &self.trust.scope.mode_epoch;
        let name = format!("peer-heads:{epoch}");
        let mut count = 0;
        for raw in root.pending_batches(epoch)? {
            let batch: Batch = serde_json::from_slice(&raw)?;
            let heads = {
                let s = root.inner.lock().unwrap();
                s.check()?;
                require(
                    !s.offline && s.g.device_id == self.member.member.device_id,
                    DENY,
                )?;
                let db = &s.db[1];
                let prior = graph_value(db, &name)?.unwrap_or(json!({}));
                require(db.execute("UPDATE sync_outbox SET status='sent' WHERE request_id=? AND epoch=? AND body_sha256=? AND status IN ('queued','sent')",params![batch.request_id,epoch,digest(&raw)])?==1,CONFLICT)?;
                serde_json::from_value(prior)?
            };
            let request = batch.request_id.clone();
            self.publish(root, batch, heads, ms)?;
            self.receive(root, ms, |_| None)?;
            let stores = root.inner.lock().unwrap();
            require(stores.db[1].prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND status='terminal'")?.exists([epoch,&request])?,WAIT)?;
            count += 1;
        }
        Ok(count)
    }
}
