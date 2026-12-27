use super::*;
pub(super) use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use std::io::Write;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HubFence {
    pub mode_term: u64,
    pub member_gen: u64,
}
pub(crate) struct Channel {
    pub fence: HubFence,
    pub key: Arc<SyncKey>,
    pub generation: String,
    pub term: u64,
    pub deadline: std::time::Instant,
}
impl Channel {
    pub(crate) fn scope(&self, purpose: &str) -> Result<Vec<u8>> {
        require(
            self.deadline > std::time::Instant::now(),
            Error("hub_lease_expired"),
        )?;
        encode(&("hub", purpose, &self.generation, self.term, self.fence))
    }
    pub(crate) fn binding(&self) -> Result<String> {
        Ok(digest(self.scope("lease")?))
    }
    fn release_message(&self, target: &str, token: &str, body: &[u8]) -> Result<Vec<u8>> {
        encode(&(
            self.scope("publication")?,
            target,
            digest(token),
            digest(body),
        ))
    }
    pub(crate) fn verify_release<'a>(
        &self,
        target: &str,
        token: &str,
        public: &str,
        packet: &'a [u8],
    ) -> Result<&'a [u8]> {
        let (signature, body) = packet.split_at_checked(64).ok_or(INVALID)?;
        verify_signature(
            &B64.decode(public).map_err(|_| DENY)?,
            &self.release_message(target, token, body)?,
            signature,
        )?;
        Ok(body)
    }
    fn request(&self, target: &str, bearer: &str, body: Option<&[u8]>) -> Result<Vec<u8>> {
        let header = encode(&(target, bearer, body.is_some()))?;
        let mut plain = (header.len() as u32).to_be_bytes().to_vec();
        plain.extend(header);
        plain.extend(body.unwrap_or_default());
        self.key
            .seal_frames(REQUEST, &self.scope("request")?, &plain)
    }
    fn reply(&self, request: &[u8], status: u16, packet: &[u8]) -> Result<(u16, Vec<u8>)> {
        require(status != 426, VERSION)?;
        require(status == 200, Error("hub_lease_expired"))?;
        let mut plain = self
            .key
            .open_frames(RESPONSE, &self.scope(&digest(request))?, packet)?;
        require(plain.len() >= 2, INVALID)?;
        let status = u16::from_be_bytes([plain[0], plain[1]]);
        if status == 403 && parse(&plain[2..]).is_ok_and(|v| v["error"] == "device_revoked") {
            return Err(Error("device_revoked"));
        }
        Ok((status, plain.split_off(2)))
    }
}
impl Response {
    pub(crate) fn revoked() -> Result<Self> {
        Ok(Self {
            status: 403,
            media: "application/json",
            stream: None,
            body: encode(&json!({"error":"device_revoked"}))?,
        })
    }
}
pub mod bucket;
mod client;
mod protocol;
mod startup;
pub use client::*;
mod cold;
mod engine;
mod segments;
mod transport;
pub use cold::*;
pub use engine::*;
pub use protocol::*;
pub(crate) use segments::*;
pub use startup::*;
pub use transport::*;
#[cfg(test)]
pub(super) mod tests;
const LIMIT: Error = Error("batch_too_large");
const DENY: Error = Error("scope_denied");
const MISSING: Error = Error("missing_dependency");
const INTEGRITY: Error = Error("sync_object_integrity");
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn hash_valid(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(super) fn verify_signature(key: &[u8], msg: &[u8], sig: &[u8]) -> Result<()> {
    VerifyingKey::try_from(key)
        .map_err(|_| DENY)?
        .verify_strict(msg, &Signature::from_slice(sig).map_err(|_| DENY)?)
        .map_err(|_| DENY)
}
fn decode(s: &str) -> Result<Vec<u8>> {
    STANDARD.decode(s).map_err(|_| INVALID)
}
fn parse(bytes: &[u8]) -> Result<Value> {
    wire::decode_value(bytes).map_err(|_| INVALID)
}
impl Root {
    pub(super) fn signing_identity(&self) -> Result<SigningKey> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        s.sync_key()
    }
}
pub(super) struct SigningMaterial {
    public: Vec<u8>,
    protector: String,
    sealed: Vec<u8>,
}
impl SigningMaterial {
    pub(super) fn read(db: &Connection) -> Result<Self> {
        let (public,protector,sealed)=db.query_row("SELECT signing_public_key,signing_protector,signing_secret FROM local_device_identity WHERE singleton_key='local'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        Ok(Self {
            public,
            protector,
            sealed,
        })
    }
    pub(super) fn open(self, g: &Generation, secrets: &dyn SecretProtector) -> Result<SigningKey> {
        require(self.protector == secrets.kind(), DENY)?;
        let scope = format!("sync-signing:{}:{}:{}", g.core_id, g.space_id, g.device_id);
        let mut seed = secrets.unprotect(&scope, &self.sealed)?;
        let key = SigningKey::from_bytes(seed.as_slice().try_into().map_err(|_| BAD)?);
        seed.fill(0);
        require(
            key.verifying_key().to_bytes().as_slice() == self.public,
            DENY,
        )?;
        Ok(key)
    }
}
impl Stores {
    pub(super) fn sync_key(&self) -> Result<SigningKey> {
        SigningMaterial::read(&self.db[0])?.open(&self.g, self.secrets.as_ref())
    }
}
