use crate::Space;
use ed25519_dalek::{Signature, VerifyingKey};
use reeflat_contract::{Fault, sha256};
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

pub enum Approval<'a> {
    Check,
    Confirm(&'a str),
    Provisioned,
}

pub enum Package<T> {
    Trusted(T),
    Pending(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub accent: String,
}

impl Space {
    fn package<T>(
        &self,
        directory: &Path,
        kind: &str,
        approval: Approval<'_>,
        decode: impl FnOnce(&str) -> Result<T, Fault>,
    ) -> Result<Package<T>, Fault> {
        if self.safe_mode()? {
            return Err(Fault::Busy);
        }
        let key = read(&directory.join("publisher.pub"), 32)?;
        let content = read(&directory.join(format!("{kind}.json")), 256 * 1024)?;
        let payload = verify(&key, &content)?;
        let value = decode(&payload)?;
        let fingerprint = sha256(
            kind.as_bytes()
                .chain(key.as_slice())
                .chain(content.as_slice()),
        )?;
        let slot = format!("trust:{kind}");
        let prior: Option<String> = self.local_value(&slot)?;
        if prior.as_ref() != Some(&fingerprint) {
            match approval {
                Approval::Confirm(expected) if expected == fingerprint => {}
                Approval::Provisioned if prior.is_none() => {}
                _ => return Ok(Package::Pending(fingerprint)),
            }
            self.save_local(&slot, &fingerprint)?;
        }
        Ok(Package::Trusted(value))
    }

    pub fn plugin(
        &self,
        directory: &Path,
        approval: Approval<'_>,
    ) -> Result<Package<Plugin>, Fault> {
        self.package(directory, "plugin", approval, decode_plugin)
    }

    pub fn provisioned_plugin(&self, directory: &Path) -> Result<Plugin, Fault> {
        match self.plugin(directory, Approval::Provisioned)? {
            Package::Trusted(plugin) => Ok(plugin),
            Package::Pending(_) => Err(Fault::Integrity),
        }
    }

    pub fn theme(&self, directory: &Path, approval: Approval<'_>) -> Result<Package<Theme>, Fault> {
        self.package(directory, "theme", approval, |payload| {
            let theme: Theme = serde_json::from_str(payload).map_err(|_| Fault::Invalid)?;
            if theme.accent.len() != 7
                || !theme.accent.starts_with('#')
                || !theme.accent.as_bytes()[1..]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                return Err(Fault::Invalid);
            }
            Ok(theme)
        })
    }
}

fn verify(key: &[u8], content: &[u8]) -> Result<String, Fault> {
    let key = VerifyingKey::from_bytes(key.try_into().map_err(|_| Fault::Invalid)?)
        .map_err(|_| Fault::Invalid)?;
    let envelope: Envelope = serde_json::from_slice(content).map_err(|_| Fault::Invalid)?;
    let signature = Signature::from_slice(&envelope.signature).map_err(|_| Fault::Invalid)?;
    key.verify_strict(envelope.payload.as_bytes(), &signature)
        .map_err(|_| Fault::Invalid)?;
    Ok(envelope.payload)
}

fn decode_plugin(payload: &str) -> Result<Plugin, Fault> {
    let plugin: Plugin = serde_json::from_str(payload).map_err(|_| Fault::Invalid)?;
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
