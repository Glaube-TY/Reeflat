use crate::Fault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn canonical_json(value: &Value) -> Vec<u8> {
    fn append(value: &Value, output: &mut Vec<u8>) {
        match value {
            Value::Object(fields) => {
                output.push(b'{');
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort_unstable();
                for (index, key) in keys.into_iter().enumerate() {
                    if index > 0 {
                        output.push(b',');
                    }
                    serde_json::to_writer(&mut *output, key).expect("string");
                    output.push(b':');
                    append(&fields[key], output);
                }
                output.push(b'}');
            }
            Value::Array(items) => {
                output.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        output.push(b',');
                    }
                    append(item, output);
                }
                output.push(b']');
            }
            Value::Number(number) if number.is_f64() => {
                let encoded = number.to_string();
                let normalized = encoded.strip_suffix(".0").unwrap_or(&encoded);
                output.extend_from_slice(if normalized == "-0" {
                    b"0"
                } else {
                    normalized.as_bytes()
                });
            }
            _ => serde_json::to_writer(output, value).expect("JSON scalar"),
        }
    }
    let mut bytes = Vec::new();
    append(value, &mut bytes);
    bytes
}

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

pub fn ordered_id() -> Result<String, Fault> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let base = now_ms().checked_mul(65536).ok_or(Fault::ClockExhausted)?;
    let stamp = LAST
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |prior| {
            prior.checked_add(1).map(|next| next.max(base))
        })
        .map_err(|_| Fault::ClockExhausted)?;
    let random = getrandom::u64().map_err(|_| Fault::Storage)?;
    Ok(format!("{:016x}{random:016x}", (stamp + 1).max(base)))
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
