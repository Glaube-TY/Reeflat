use crate::{StagingPath, storage};
use minisign_verify::{PublicKey, Signature};
use reeflat_contract::{APP_VERSION, Fault, sha256};
use semver::Version;
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    channel: String,
    version: String,
    size: u64,
    sha256: String,
    signature: String,
}

pub struct Update {
    manifest: Manifest,
    filename: String,
    signer: PublicKey,
    signature: Signature,
}

pub struct VerifiedSetup {
    path: PathBuf,
    digest: String,
    size: u64,
}

impl VerifiedSetup {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn check(&self, directory: &Path, reader: &File) -> Result<(), Fault> {
        if self.path.parent() != Some(directory.canonicalize().map_err(storage)?.as_path())
            || !fs::symlink_metadata(&self.path).map_err(storage)?.is_file()
            || self.path.canonicalize().map_err(storage)? != self.path
            || reader.metadata().map_err(storage)?.len() != self.size
            || sha256(reader)? != self.digest
        {
            return Err(Fault::Integrity);
        }
        Ok(())
    }
}

impl Update {
    pub fn parse(
        bytes: &[u8],
        manifest_signature: &str,
        channel: &str,
        public_key: &str,
    ) -> Result<Self, Fault> {
        if bytes.len() > 65536
            || manifest_signature.len() > 4096
            || manifest_signature.lines().count() != 4
        {
            return Err(Fault::Invalid);
        }
        let signer = PublicKey::from_base64(public_key).map_err(|_| Fault::Integrity)?;
        let detached = Signature::decode(manifest_signature).map_err(|_| Fault::Integrity)?;
        signer
            .verify(bytes, &detached, false)
            .map_err(|_| Fault::Integrity)?;
        let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| Fault::Invalid)?;
        let release = Version::parse(&manifest.version).map_err(|_| Fault::Invalid)?;
        let preview = release
            .pre
            .as_str()
            .strip_prefix("rc.")
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|v| v > 0);
        if release <= Version::parse(APP_VERSION).map_err(|_| Fault::Invalid)?
            || !release.build.is_empty()
            || manifest.channel != channel
            || !(channel == "stable" && release.pre.is_empty() || channel == "preview" && preview)
            || !(1..=256 * 1024 * 1024).contains(&manifest.size)
            || manifest.sha256.len() != 64
            || !manifest
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || manifest.signature.lines().count() != 4
            || !manifest.signature.starts_with("untrusted comment: ")
        {
            return Err(Fault::Invalid);
        }
        let filename = format!("Reeflat_{release}_x64-setup.exe");
        let signature = Signature::decode(&manifest.signature).map_err(|_| Fault::Integrity)?;
        if signature.trusted_comment()
            != format!(
                "reeflat nsis {channel} {filename} {} {}",
                manifest.size, manifest.sha256
            )
        {
            return Err(Fault::Integrity);
        }
        signer
            .verify_stream(&signature)
            .map_err(|_| Fault::Integrity)?;
        Ok(Self {
            manifest,
            filename,
            signer,
            signature,
        })
    }

    pub fn version(&self) -> &str {
        &self.manifest.version
    }
    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn stage(
        &self,
        directory: &Path,
        mut source: impl Read,
        cancelled: impl Fn() -> bool,
    ) -> Result<VerifiedSetup, Fault> {
        let directory = directory.canonicalize().map_err(storage)?;
        let path = directory.join(&self.filename);
        let (staging, mut writer) = StagingPath::create(&directory)?;
        let mut verifier = self
            .signer
            .verify_stream(&self.signature)
            .map_err(|_| Fault::Integrity)?;
        let mut block = [0; 65536];
        let mut total = 0;
        loop {
            if cancelled() {
                return Err(Fault::Busy);
            }
            let count = source.read(&mut block).map_err(storage)?;
            if count == 0 {
                break;
            }
            total += count as u64;
            if total > self.manifest.size {
                return Err(Fault::Integrity);
            }
            verifier.update(&block[..count]);
            writer.write_all(&block[..count]).map_err(storage)?;
        }
        if total != self.manifest.size {
            return Err(Fault::Integrity);
        }
        verifier.finalize().map_err(|_| Fault::Integrity)?;
        writer.sync_all().map_err(storage)?;
        drop(writer);
        if sha256(File::open(&staging.0).map_err(storage)?)? != self.manifest.sha256 {
            return Err(Fault::Integrity);
        }
        if cancelled() {
            return Err(Fault::Busy);
        }
        fs::hard_link(&staging.0, &path).map_err(storage)?;
        Ok(VerifiedSetup {
            path,
            digest: self.manifest.sha256.clone(),
            size: total,
        })
    }
}
