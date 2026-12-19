use super::*;
pub(super) use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use std::io::Write;
mod client;
mod protocol;
mod startup;
pub use client::*;
mod cold;
mod engine;
mod relay;
pub use cold::*;
pub use engine::*;
pub use protocol::*;
pub use relay::*;
pub use startup::*;
#[cfg(test)]
pub(super) mod tests;
const LIMIT: Error = Error("batch_too_large");
const DENY: Error = Error("scope_denied");
const MISSING: Error = Error("missing_dependency");
const INTEGRITY: Error = Error("relay_object_integrity");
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
impl Stores {
    pub(super) fn sync_key(&self) -> Result<SigningKey> {
        let s = self;
        let (public,kind,sealed):(Vec<u8>,String,Vec<u8>)=s.db[0].query_row("SELECT signing_public_key,signing_protector,signing_secret FROM local_device_identity WHERE singleton_key='local'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        require(kind == s.secrets.kind(), DENY)?;
        let scope = format!(
            "sync-signing:{}:{}:{}",
            s.g.core_id, s.g.space_id, s.g.device_id
        );
        let mut seed = s.secrets.unprotect(&scope, &sealed)?;
        let key = SigningKey::from_bytes(seed.as_slice().try_into().map_err(|_| BAD)?);
        seed.fill(0);
        require(key.verifying_key().to_bytes().as_slice() == public, DENY)?;
        Ok(key)
    }
}
