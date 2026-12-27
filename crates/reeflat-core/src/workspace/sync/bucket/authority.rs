use super::*;
use crate::account::KeyHistory;
use std::time::Instant;
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::workspace) struct Barrier {
    pub term: u64,
    pub member_gen: u64,
    pub generation: String,
    pub baseline: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    payload: String,
    signature: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seal {
    proof: Proof,
    signature: String,
}

type Request<'a> = dyn Fn(&str, Option<Value>) -> Result<Value> + Sync + 'a;
pub struct Account<'a> {
    pub(in crate::workspace) network: Option<Network<'a>>,
    pub(crate) account: String,
    pub(crate) installation: String,
    pub(crate) issuer: String,
    pub(crate) keys: KeyHistory,
    pub(crate) request: Box<Request<'a>>,
    pub(crate) permits: Box<dyn Fn(u64, u64) -> bool + Sync + 'a>,
}
pub(super) struct Reader<'a> {
    account: &'a Account<'a>,
    live: &'a Barrier,
    generation: Generation,
    principal: &'a Root,
    identity: Generation,
    binding: Value,
    deadline: Instant,
}
impl<'a> Reader<'a> {
    pub(super) fn admit(
        root: &Root,
        principal: &'a Root,
        account: &'a Account<'a>,
        live: &'a Barrier,
    ) -> Result<Self> {
        let mut reader = Self {
            account,
            principal,
            identity: principal.generation(),
            live,
            generation: root.generation(),
            binding: root.bucket_binding()?,
            deadline: Instant::now(),
        };
        reader.renew(root)?;
        Ok(reader)
    }
    pub(super) fn renew(&mut self, root: &Root) -> Result<()> {
        require(
            root.generation() == self.generation && self.account.mode()? == *self.live,
            STALE,
        )?;
        require(
            self.identity.space_id == self.generation.space_id
                && self.principal.generation() == self.identity,
            STALE,
        )?;
        let key = self.principal.signing_identity()?;
        let (_, deadline) = self.account.proof(&self.identity, self.live, &key)?;
        require(self.principal.generation() == self.identity, STALE)?;
        self.deadline = deadline;
        self.check(&root.inner.lock().unwrap())
    }
    pub(super) fn valid(&self) -> Result<()> {
        require(
            Instant::now() < self.deadline
                && (self.account.permits)(self.live.term, self.live.member_gen),
            STALE,
        )
    }
    pub(super) fn check(&self, stores: &Stores) -> Result<()> {
        let binding = stores.publication_binding()?.ok_or(STALE)?;
        require(
            stores.g == self.generation
                && !stores.offline
                && self.binding == binding
                && binding["accountId"] == self.account.account
                && binding["paused"] != true
                && binding["revoked"] != true,
            STALE,
        )?;
        self.valid()
    }
}

pub(super) fn millis() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DENY)?
        .as_millis()
        .try_into()
        .map_err(|_| DENY)
}
fn bytes(value: &str) -> Result<Vec<u8>> {
    B64.decode(value).map_err(|_| DENY)
}
impl Account<'_> {
    pub(super) fn mode(&self) -> Result<Barrier> {
        let v = (self.request)("sync/mode", None)?;
        let generation = text(&v["bucket"], "generation");
        let baseline = text(&v["bucket"], "digest");
        let pending = &v["pending"];
        if v["term"].is_u64()
            && v["memberGen"].is_u64()
            && (v["mode"] == "hub"
                && v.get("pending") == Some(&Value::Null)
                && is_id(text(&v["hub"], "generation"))
                && is_id(text(&v["hub"], "epoch"))
                && hash_valid(text(&v["hub"], "head"))
                || v["mode"] == "bucket"
                    && is_id(generation)
                    && hash_valid(baseline)
                    && pending["expectedMode"] == "bucket"
                    && pending["targetMode"] == "hub"
                    && pending["memberGen"] == v["memberGen"]
                    && is_id(text(pending, "generation"))
                    && hash_valid(text(pending, "digest")))
        {
            return Err(MIGRATING);
        }
        require(
            v["mode"] == "bucket"
                && v.get("pending") == Some(&Value::Null)
                && is_id(generation)
                && hash_valid(baseline),
            STALE,
        )?;
        Ok(Barrier {
            term: v["term"].as_u64().ok_or(STALE)?,
            member_gen: v["memberGen"].as_u64().ok_or(STALE)?,
            generation: generation.into(),
            baseline: baseline.into(),
        })
    }
    pub(super) fn claims(
        &self,
        proof: &Proof,
        barrier: &Barrier,
        space: &str,
        fresh: bool,
    ) -> Result<Value> {
        require(proof.payload.len() <= 2048, DENY)?;
        let fields = parse(&bytes(&proof.payload)?)?;
        let key = self.keys.anchor(text(&fields, "keyId")).ok_or(DENY)?;
        require(
            key.status == reeflat_contract::account::KeyStatus::Active,
            DENY,
        )?;
        let issuer = crate::account::public_key(key).map_err(|_| DENY)?;
        verify_signature(
            issuer.as_bytes(),
            format!("Reeflat writer proof v1\n{}", proof.payload).as_bytes(),
            &bytes(&proof.signature)?,
        )?;
        let issued = fields["issuedAt"].as_u64().ok_or(DENY)?;
        let expires = fields["expiresAt"].as_u64().ok_or(DENY)?;
        let now = millis()?;
        require(
            fields["iss"] == self.issuer
                && fields["purpose"] == "reeflat.writer.v1"
                && fields["scope"] == "self_hosted_sync"
                && fields["accountId"] == self.account
                && fields["dataSpaceId"] == space
                && fields["mode"] == "bucket"
                && fields["memberGen"] == barrier.member_gen
                && fields["term"] == barrier.term
                && is_id(text(&fields, "deviceId"))
                && !text(&fields, "installationId").is_empty()
                && bytes(text(&fields, "publicKey"))?.len() == 32
                && (1..=30000).contains(&expires.saturating_sub(issued))
                && issued <= now + 30000
                && (!fresh || now < expires),
            DENY,
        )?;
        Ok(fields)
    }
    fn identity(&self, root: &Root, barrier: &Barrier) -> Result<SigningKey> {
        root.prepare_sync_identity()?;
        let key = root.signing_identity()?;
        let public = B64.encode(key.verifying_key().as_bytes());
        let challenge = (self.request)(
            "signing-keys/challenge",
            Some(json!({"purpose":"bind","publicKey":public})),
        );
        if challenge == Err(Error("key_challenge_rejected")) {
            self.proof(&root.generation(), barrier, &key)?;
            return Ok(key);
        }
        let challenge = challenge?;
        let message = text(&challenge, "message");
        let fields = parse(
            message
                .strip_prefix("Reeflat signing key v1\n")
                .ok_or(DENY)?
                .as_bytes(),
        )?;
        require(
            fields.as_object().is_some_and(|v| v.len() == 7)
                && fields["accountId"] == self.account
                && fields["installationId"] == self.installation
                && fields["purpose"] == "bind"
                && fields["publicKey"] == public
                && fields["memberGen"] == barrier.member_gen
                && fields["expiresAt"] == challenge["expiresAt"]
                && fields["expiresAt"].as_u64().ok_or(DENY)? > millis()?
                && bytes(text(&fields, "nonce"))?.len() == 32,
            DENY,
        )?;
        let bound = (self.request)(
            "signing-keys/bind",
            Some(
                json!({"signature":B64.encode(key.sign(message.as_bytes()).to_bytes()),"previousSignature":""}),
            ),
        )?;
        require(bound == json!({"bound":true}), DENY)?;
        Ok(key)
    }
    pub fn bind(&self, root: &Root) -> Result<()> {
        let barrier = self.mode()?;
        self.identity(root, &barrier).map(drop)
    }
    pub(in crate::workspace) fn confirm_restored_writer(
        &self,
        root: &Root,
        live: &Value,
    ) -> Result<()> {
        let barrier = self.mode()?;
        require(
            live["bucket"]["generation"] == barrier.generation
                && live["bucket"]["digest"] == barrier.baseline
                && live["term"] == barrier.term
                && live["memberGen"] == barrier.member_gen,
            STALE,
        )?;
        let key = self.identity(root, &barrier)?;
        let (_, deadline) = self.proof(&root.generation(), &barrier, &key)?;
        require(self.mode()? == barrier && Instant::now() < deadline, STALE)
    }
    pub(super) fn sign(
        &self,
        root: &Root,
        barrier: &Barrier,
        digest: &str,
    ) -> Result<(Seal, Instant)> {
        require(self.mode()? == *barrier, STALE)?;
        let key = root.signing_identity()?;
        let (proof, deadline) = self.proof(&root.generation(), barrier, &key)?;
        let signature = B64.encode(
            key.sign(format!("Reeflat manifest v1\n{}\n{digest}", proof.payload).as_bytes())
                .to_bytes(),
        );
        Ok((Seal { proof, signature }, deadline))
    }
    pub(in crate::workspace) fn confirm_candidate(
        &self,
        generation: &Generation,
        key: &SigningKey,
        barrier: &Barrier,
    ) -> Result<impl Fn() -> Result<()>> {
        require(self.mode()? == *barrier, STALE)?;
        let (_, deadline) = self.proof(generation, barrier, key)?;
        require(self.mode()? == *barrier, STALE)?;
        let current = move || {
            require(
                Instant::now() < deadline && (self.permits)(barrier.term, barrier.member_gen),
                STALE,
            )
        };
        current()?;
        Ok(current)
    }
    pub(super) fn proof(
        &self,
        g: &Generation,
        barrier: &Barrier,
        key: &SigningKey,
    ) -> Result<(Proof, Instant)> {
        let public = B64.encode(key.verifying_key().as_bytes());
        let body = json!({"deviceId":g.device_id,"dataSpaceId":g.space_id,"publicKey":public,"memberGen":barrier.member_gen.to_string(),"mode":"bucket","term":barrier.term.to_string()});
        let start = Instant::now();
        let proof: Proof =
            serde_json::from_value((self.request)("sync/writer-proof", Some(body))?)?;
        let claims = self.claims(&proof, barrier, &g.space_id, true)?;
        require(
            claims["deviceId"] == g.device_id
                && claims["installationId"] == self.installation
                && claims["publicKey"] == public,
            DENY,
        )?;
        let expires = claims["expiresAt"].as_u64().ok_or(DENY)?;
        let ttl = expires.saturating_sub(claims["issuedAt"].as_u64().ok_or(DENY)?);
        let deadline = start + Duration::from_millis(expires.saturating_sub(millis()?).min(ttl));
        Ok((proof, deadline))
    }
    pub(super) fn witness(&self, root: &Root, seal: &Seal, sum: &str) -> Result<Seal> {
        let proof = seal.proof.clone();
        let signature = B64.encode(
            root.signing_identity()?
                .sign(format!("Reeflat manifest v1\n{}\n{sum}", proof.payload).as_bytes())
                .to_bytes(),
        );
        Ok(Seal { proof, signature })
    }
    pub(super) fn verify(
        &self,
        seal: &Seal,
        barrier: &Barrier,
        space: &str,
        digest: &str,
        fresh: bool,
    ) -> Result<Value> {
        let claims = self.claims(&seal.proof, barrier, space, fresh)?;
        verify_signature(
            &bytes(text(&claims, "publicKey"))?,
            format!("Reeflat manifest v1\n{}\n{digest}", seal.proof.payload).as_bytes(),
            &bytes(&seal.signature)?,
        )?;
        Ok(claims)
    }
}
