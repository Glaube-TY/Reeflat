use crate::{
    account::{IssuerKey as TrustKey, KeyStatus},
    wire::Checked,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use std::collections::BTreeSet;
const UNTRUSTED: &str = "untrusted key set or key identifier";
pub fn valid_trust_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@+._:-".contains(&b))
}
fn material(key: &TrustKey) -> Option<Vec<u8>> {
    if key.public_key.len() > 2048 {
        return None;
    }
    if key.algorithm == "Ed25519" {
        let bytes = URL_SAFE_NO_PAD.decode(&key.public_key).ok()?;
        return (bytes.len() == 32).then_some(bytes);
    }
    let bytes = STANDARD.decode(&key.public_key).ok()?;
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    let (comment, body) = text.strip_suffix('\n').unwrap_or(&text).split_once('\n')?;
    let packet = STANDARD.decode(body).ok()?;
    (comment.starts_with("untrusted comment:") && packet.len() == 42 && packet.starts_with(b"Ed"))
        .then_some(packet)
}

pub fn select_trust_key<'a>(
    keys: &'a [TrustKey],
    purpose: &str,
    key_id: &str,
    min_generation: u32,
) -> Checked<&'a TrustKey> {
    let algorithm = match purpose {
        "windows-update" => "minisign",
        "account-entitlement" | "market-index" | "package-publisher" => "Ed25519",
        _ => return Err(UNTRUSTED),
    };
    if keys.len() > 32 || min_generation == 0 || !valid_trust_id(key_id) {
        return Err(UNTRUSTED);
    }
    let mut ids = BTreeSet::new();
    let mut materials = BTreeSet::new();
    let mut chosen = None;
    for key in keys {
        if key.purpose != purpose
            || key.algorithm != algorithm
            || !valid_trust_id(&key.key_id)
            || !(1..=i32::MAX as u32).contains(&key.generation)
            || !ids.insert(&key.key_id)
            || !materials.insert(material(key).ok_or(UNTRUSTED)?)
        {
            return Err(UNTRUSTED);
        }
        if key.key_id == key_id
            && key.status == KeyStatus::Active
            && key.generation >= min_generation
        {
            chosen = Some(key)
        }
    }
    chosen.ok_or(UNTRUSTED)
}
