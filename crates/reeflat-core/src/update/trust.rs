use super::*;
use crate::workspace::{ApplicationSettings, Error};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const RELEASE_ROOT_KEY: Option<&str> = Some("8E7/OxE388gD9u9KWE3Fid1Gd+yuRaEom3F/ZRIvbN4=");
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Floor {
    version: String,
    code: u64,
    generation: u64,
    authority: String,
    channels: BTreeMap<String, Checkpoint>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    sequence: u64,
    digest: String,
    content: String,
    version: String,
    code: u64,
}

const DENIED: Error = Error("update_unavailable");

pub(super) fn advance(
    directory: &Path,
    installed: &str,
    code: u64,
    candidate: Option<&Value>,
) -> Result<(), Fault> {
    let current = Version::parse(installed).map_err(|_| Fault::Invalid)?;
    ApplicationSettings::open(directory)
        .and_then(|settings| {
            settings.change("reeflat-release-floor", 4096, |raw| {
                let mut floor: Floor = if raw.is_empty() {
                    Floor::default()
                } else {
                    serde_json::from_slice(raw)?
                };
                if !floor.version.is_empty()
                    && (current < Version::parse(&floor.version).map_err(|_| DENIED)?
                        || code < floor.code)
                {
                    return Err(DENIED);
                }
                floor.version = installed.to_owned();
                floor.code = code;
                if let Some(doc) = candidate {
                    let channel = doc["channel"].as_str().ok_or(DENIED)?;
                    let generation = doc["delegation"]["generation"].as_u64().ok_or(DENIED)?;
                    let sequence = doc["sequence"].as_u64().ok_or(DENIED)?;
                    let hash =
                        |v: &Value| sha256(serde_json::to_vec(v)?.as_slice()).map_err(|_| DENIED);
                    let authority = hash(&doc["delegation"])?;
                    let digest = hash(doc)?;
                    let content = hash(&doc["assets"])?;
                    let version = doc["version"].as_str().ok_or(DENIED)?;
                    let offered = Version::parse(version).map_err(|_| DENIED)?;
                    let next_code = doc["assets"]["android"]["versionCode"]
                        .as_u64()
                        .unwrap_or(0);
                    if generation < floor.generation
                        || (generation == floor.generation && authority != floor.authority)
                    {
                        return Err(DENIED);
                    }
                    if let Some(previous) = floor.channels.get(channel) {
                        let prior = Version::parse(&previous.version).map_err(|_| DENIED)?;
                        if sequence < previous.sequence
                            || (sequence == previous.sequence && digest != previous.digest)
                            || offered < prior
                            || (offered == prior && previous.content != content)
                            || (next_code > 0
                                && previous.code > 0
                                && next_code.cmp(&previous.code) != offered.cmp(&prior))
                        {
                            return Err(DENIED);
                        }
                    }
                    floor.authority = authority;
                    floor.generation = generation;
                    floor.channels.insert(
                        channel.to_owned(),
                        Checkpoint {
                            sequence,
                            digest,
                            content,
                            version: version.to_owned(),
                            code: next_code,
                        },
                    );
                }
                let next = serde_json::to_vec(&floor)?;
                Ok(((), (raw != next).then_some(next)))
            })
        })
        .map_err(|_| Fault::Integrity)
}
