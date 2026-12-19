use ed25519_dalek::{Signature, VerifyingKey};
use reeflat_contract::Fault;
use serde::Deserialize;
use std::{fs::File, io::Read, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plugin {
    pub native: String,
    pub web: String,
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, Fault> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| Fault::Invalid)?;
    if bytes.len() as u64 > limit {
        return Err(Fault::Invalid);
    }
    Ok(bytes)
}

pub fn load(directory: &Path) -> Result<Plugin, Fault> {
    let key = read(&directory.join("publisher.pub"), 32)?;
    verify(&key, &read(&directory.join("plugin.json"), 256 * 1024)?)
}

fn verify(key: &[u8], content: &[u8]) -> Result<Plugin, Fault> {
    let key = VerifyingKey::from_bytes(key.try_into().map_err(|_| Fault::Invalid)?)
        .map_err(|_| Fault::Invalid)?;
    let envelope: Envelope = serde_json::from_slice(content).map_err(|_| Fault::Invalid)?;
    let signature = Signature::from_slice(&envelope.signature).map_err(|_| Fault::Invalid)?;
    key.verify_strict(envelope.payload.as_bytes(), &signature)
        .map_err(|_| Fault::Invalid)?;
    let plugin: Plugin = serde_json::from_str(&envelope.payload).map_err(|_| Fault::Invalid)?;
    for source in [&plugin.native, &plugin.web] {
        if source.trim().is_empty() || source.len() > 128 * 1024 || source.contains('\0') {
            return Err(Fault::Invalid);
        }
    }
    Ok(plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn signature_covers_both_targets() {
        let signer = SigningKey::from_bytes(&[9; 32]);
        let payload = r#"{"native":"mount(App)","web":"render()"}"#;
        let package=serde_json::json!({"payload":payload,"signature":signer.sign(payload.as_bytes()).to_bytes().to_vec()}).to_string();
        let key = signer.verifying_key();
        assert!(verify(key.as_bytes(), package.as_bytes()).is_ok());
        assert!(
            verify(
                key.as_bytes(),
                package.replace("render", "other").as_bytes()
            )
            .is_err()
        );
        assert!(verify(key.as_bytes(), &[0, 255, 1]).is_err());
        assert!(verify(&[1; 32], package.as_bytes()).is_err());
    }
}
