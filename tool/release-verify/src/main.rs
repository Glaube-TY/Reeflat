#[path = "../../../apps/desktop/src-tauri/src/updates/trust.rs"]
mod trust;
use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use std::{env, fs, io};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let [installer, version, key_id, signature_path] =
        <[String; 4]>::try_from(env::args().skip(1).collect::<Vec<_>>()).map_err(|_| {
            io::Error::other("expected installer, version, trusted key ID and signature")
        })?;
    let manifest = serde_json::json!({"platforms":{"windows-x86_64":{"keyId":key_id}}});
    let selected = trust::compiled_key(&manifest)
        .ok_or_else(|| io::Error::other("unknown or inactive key"))?;
    let key = PublicKey::decode(&String::from_utf8(STANDARD.decode(selected)?)?)?;
    let signature = Signature::decode(&fs::read_to_string(signature_path)?)?;
    key.verify(&fs::read(installer)?, &signature, false)?;
    let mut versions = signature
        .trusted_comment()
        .split('\t')
        .filter_map(|v| v.strip_prefix("version:"));
    if versions.next() != Some(version.as_str()) || versions.next().is_some() {
        return Err(io::Error::other("NSIS signature does not bind the release version").into());
    }
    Ok(())
}
