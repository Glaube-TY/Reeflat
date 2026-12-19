use crate::{StagingPath, storage};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use reeflat_contract::{APP_VERSION, Fault, sha256};
use semver::Version;
use serde_json::{Value, json};
pub mod diagnostics;
pub mod handoff;
pub mod manifest;
mod trust;
use manifest::release_channel;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

struct Manifest {
    version: String,
    size: u64,
    sha256: String,
}

pub struct Update {
    manifest: Manifest,
    filename: String,
    signer: PublicKey,
    signature: Signature,
}

pub struct VerifiedSetup {
    version: String,
    path: PathBuf,
    digest: String,
    size: u64,
}

impl VerifiedSetup {
    pub fn begin_update(&self, directory: &Path) -> Result<(), Fault> {
        let target = Version::parse(&self.version).map_err(|_| Fault::Invalid)?;
        handoff::begin(
            directory,
            APP_VERSION,
            &self.version,
            release_channel(&target).ok_or(Fault::Invalid)?,
            reeflat_contract::now_ms(),
        )
        .map_err(storage)
    }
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
    pub fn release(bytes: &[u8], channel: &str) -> Result<Self, Fault> {
        let metadata = manifest::parse(bytes, channel).ok_or(Fault::Invalid)?;
        let decode = |v: &str| {
            String::from_utf8(STANDARD.decode(v).map_err(|_| Fault::Integrity)?)
                .map_err(|_| Fault::Integrity)
        };
        let key = decode(trust::compiled_key(&metadata).ok_or(Fault::Integrity)?)?;
        let signature = decode(
            metadata["platforms"]["windows-x86_64"]["signature"]
                .as_str()
                .ok_or(Fault::Invalid)?,
        )?;
        let signer = PublicKey::decode(&key).map_err(|_| Fault::Integrity)?;
        let signature = Signature::decode(&signature).map_err(|_| Fault::Integrity)?;
        Self::verified(&metadata, signer, signature)
    }
    fn verified(metadata: &Value, signer: PublicKey, signature: Signature) -> Result<Self, Fault> {
        let (size, hash) = manifest::installer_metadata(metadata).ok_or(Fault::Invalid)?;
        let version = metadata["version"].as_str().ok_or(Fault::Invalid)?;
        if Version::parse(version).map_err(|_| Fault::Invalid)?
            <= Version::parse(APP_VERSION).map_err(|_| Fault::Invalid)?
        {
            return Err(Fault::Invalid);
        }
        signer
            .verify_stream(&signature)
            .map_err(|_| Fault::Integrity)?;
        Ok(Self {
            manifest: Manifest {
                version: version.into(),
                size: size as u64,
                sha256: hash.into(),
            },
            filename: format!("Reeflat_{version}_x64-setup.exe"),
            signer,
            signature,
        })
    }
    pub fn parse(
        bytes: &[u8],
        manifest_signature: &str,
        channel: &str,
        public_key: &str,
    ) -> Result<Self, Fault> {
        let metadata = manifest::parse(bytes, channel).ok_or(Fault::Invalid)?;
        let signer = PublicKey::from_base64(public_key).map_err(|_| Fault::Integrity)?;
        let detached = Signature::decode(manifest_signature).map_err(|_| Fault::Integrity)?;
        signer
            .verify(bytes, &detached, false)
            .map_err(|_| Fault::Integrity)?;
        let encoded = metadata["platforms"]["windows-x86_64"]["signature"]
            .as_str()
            .ok_or(Fault::Invalid)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| Fault::Integrity)?;
        let signature = Signature::decode(std::str::from_utf8(&bytes).map_err(|_| Fault::Invalid)?)
            .map_err(|_| Fault::Integrity)?;
        Self::verified(&metadata, signer, signature)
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
            version: self.manifest.version.clone(),
            path,
            digest: self.manifest.sha256.clone(),
            size: total,
        })
    }
}
