use crate::{StagingPath, storage};
use reeflat_contract::{APP_VERSION, Fault, sha256};
use semver::Version;
use serde_json::{Value, json};
pub use trust::RELEASE_ROOT_KEY;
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

pub struct Update {
    doc: Value,
    asset: &'static str,
    phase: &'static str,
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

pub const ANDROID_VERSION_CODE: u64 = 2;

pub fn record_installation(directory: &Path, code: u64) -> Result<(), Fault> {
    trust::advance(directory, APP_VERSION, code, None)
}

pub fn verify_archive(bytes: &[u8], channel: &str, key: &str) -> Result<Value, Fault> {
    manifest::authenticate(bytes, key, channel, reeflat_contract::now_ms()).ok_or(Fault::Integrity)
}

impl Update {
    pub fn release(
        bytes: &[u8],
        channel: &str,
        profile: &Path,
        android: bool,
    ) -> Result<Self, Fault> {
        let key = RELEASE_ROOT_KEY.ok_or(Fault::Invalid)?;
        Self::checked(bytes, channel, profile, android, key)
    }
    #[cfg(feature = "release-rehearsal")]
    pub fn rehearsal(
        bytes: &[u8],
        channel: &str,
        profile: &Path,
        android: bool,
        key: &str,
    ) -> Result<Self, Fault> {
        Self::checked(bytes, channel, profile, android, key)
    }
    fn checked(
        bytes: &[u8],
        channel: &str,
        profile: &Path,
        android: bool,
        key: &str,
    ) -> Result<Self, Fault> {
        let doc = verify_archive(bytes, channel, key)?;
        let asset = if android { "android" } else { "windowsSetup" };
        if doc["assets"][asset].is_null() {
            return Err(Fault::Invalid);
        }
        let candidate = Version::parse(doc["version"].as_str().ok_or(Fault::Invalid)?)
            .map_err(|_| Fault::Invalid)?;
        let installed = Version::parse(APP_VERSION).map_err(|_| Fault::Invalid)?;
        let phase = match candidate.cmp(&installed) {
            std::cmp::Ordering::Less if channel == "stable" && !installed.pre.is_empty() => "ahead",
            std::cmp::Ordering::Less => return Err(Fault::Integrity),
            std::cmp::Ordering::Equal => "current",
            std::cmp::Ordering::Greater => "available",
        };
        if android
            && phase != "ahead"
            && doc["assets"][asset]["versionCode"]
                .as_u64()
                .ok_or(Fault::Invalid)?
                .cmp(&ANDROID_VERSION_CODE)
                != candidate.cmp(&installed)
        {
            return Err(Fault::Integrity);
        }
        let result = Self { doc, asset, phase };
        result.refresh(profile)?;
        Ok(result)
    }
    pub fn refresh(&self, profile: &Path) -> Result<(), Fault> {
        if self.doc["expiresAt"]
            .as_u64()
            .is_none_or(|end| end <= reeflat_contract::now_ms())
        {
            return Err(Fault::Integrity);
        }
        trust::advance(
            profile,
            APP_VERSION,
            if self.asset == "android" {
                ANDROID_VERSION_CODE
            } else {
                0
            },
            Some(&self.doc),
        )
    }
    pub fn offer(&self) -> Value {
        let mut offer = self.doc["assets"][self.asset].clone();
        for field in ["notes", "channel", "version", "publishedAt"] {
            offer[field] = self.doc[field].clone()
        }
        offer["phase"] = json!(self.phase);
        offer
    }
    pub fn version(&self) -> &str {
        self.doc["version"].as_str().unwrap()
    }
    pub fn filename(&self) -> &str {
        self.doc["assets"][self.asset]["filename"].as_str().unwrap()
    }
    pub fn mirror(&self) -> String {
        format!(
            "{}/releases/{}/{}/{}",
            manifest::MIRROR,
            self.version(),
            self.doc["assets"][self.asset]["sha256"].as_str().unwrap(),
            self.filename()
        )
    }
    pub fn stage(
        &self,
        directory: &Path,
        mut source: impl Read,
        cancelled: impl Fn() -> bool,
    ) -> Result<VerifiedSetup, Fault> {
        if self.phase != "available" || self.asset != "windowsSetup" {
            return Err(Fault::Invalid);
        }
        let size = self.doc["assets"][self.asset]["size"].as_u64().unwrap();
        let digest = self.doc["assets"][self.asset]["sha256"].as_str().unwrap();
        let directory = directory.canonicalize().map_err(storage)?;
        let path = directory.join(self.filename());
        let (staging, mut writer) = StagingPath::create(&directory)?;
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
            if total > size {
                return Err(Fault::Integrity);
            }
            writer.write_all(&block[..count]).map_err(storage)?;
        }
        if total != size {
            return Err(Fault::Integrity);
        }
        writer.sync_all().map_err(storage)?;
        drop(writer);
        if sha256(File::open(&staging.0).map_err(storage)?)? != digest {
            return Err(Fault::Integrity);
        }
        if cancelled() {
            return Err(Fault::Busy);
        }
        if let Err(error) = fs::hard_link(&staging.0, &path)
            && (error.kind() != std::io::ErrorKind::AlreadyExists
                || !path
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.len() == size)
                || sha256(File::open(&path).map_err(storage)?)? != digest)
        {
            return Err(Fault::Integrity);
        }
        Ok(VerifiedSetup {
            version: self.version().to_owned(),
            path,
            digest: digest.to_owned(),
            size: total,
        })
    }
}
