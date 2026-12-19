use crate::Fault;
use serde::{Deserialize, Serialize};

use sha2::{Digest, Sha256};
use std::{
    io::Read,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn sha256(mut reader: impl Read) -> Result<String, Fault> {
    let mut digest = Sha256::new();
    use std::fmt::Write;
    let mut buffer = [0; 32768];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| Fault::Storage)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(hex, "{byte:02x}").expect("string");
    }
    Ok(hex)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hlc {
    pub wall_ms: u64,
    pub logical: u32,
    pub node_id: String,
}

impl Hlc {
    pub fn new(node_id: String) -> Self {
        Self {
            wall_ms: 0,
            logical: 0,
            node_id,
        }
    }

    pub fn tick(&mut self) -> Result<Self, Fault> {
        self.advance(now_ms(), None)
    }

    pub fn observe(&mut self, remote: &Self) -> Result<Self, Fault> {
        self.advance(now_ms(), Some(remote))
    }

    pub fn advance(&mut self, physical_ms: u64, remote: Option<&Self>) -> Result<Self, Fault> {
        let previous = remote.map_or(&*self, |other| other.max(self));
        let (wall_ms, logical) = if physical_ms > previous.wall_ms {
            (physical_ms, 0)
        } else if let Some(next) = previous.logical.checked_add(1) {
            (previous.wall_ms, next)
        } else {
            (
                previous
                    .wall_ms
                    .checked_add(1)
                    .ok_or(Fault::ClockExhausted)?,
                0,
            )
        };
        self.wall_ms = wall_ms;
        self.logical = logical;
        Ok(self.clone())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceManifest {
    pub space_id: String,
    pub active: GenerationPointer,
    pub history: Vec<GenerationPointer>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPointer {
    pub id: String,
    pub meta: String,
    pub data: String,
    pub sync: String,
    pub local: String,
}
