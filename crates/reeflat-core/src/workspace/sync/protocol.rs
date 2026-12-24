use super::*;
pub const PREFIX: &str = "/api/sync";
pub const MAX_BATCH: usize = 1 << 20;
pub const MAX_PULL: usize = 4 << 20;
pub const MAX_HELD: usize = 16 << 20;
pub const MAX_OBJECT: usize = 64 << 20;
pub const ENVELOPE: usize = MAX_BATCH + 4 * 16 + 1;
pub const PUSH_MEDIA: &str = "application/vnd.reeflat.push-v1";
pub const VERSION: Error = Error("protocol_version");
pub fn capabilities() -> Value {
    json!({"envelope":1,"frames":16,"bytes":ENVELOPE})
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Sequence(pub i64);
impl Serialize for Sequence {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        if self.0 < 0 {
            return Err(serde::ser::Error::custom("invalid_sequence"));
        }
        s.serialize_str(&self.0.to_string())
    }
}
impl<'de> Deserialize<'de> for Sequence {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        value
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0 && n.to_string() == value)
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("invalid_sequence"))
    }
}
pub fn window(frames: &[&[u8]]) -> Result<Vec<u8>> {
    require((1..=64).contains(&frames.len()), LIMIT)?;
    let mut bytes = vec![frames.len() as u8];
    for frame in frames {
        require(
            !frame.is_empty()
                && frame.len() <= MAX_BATCH
                && bytes.len() + 4 + frame.len() <= ENVELOPE,
            LIMIT,
        )?;
        bytes.extend((frame.len() as u32).to_be_bytes());
        bytes.extend_from_slice(frame)
    }
    Ok(bytes)
}
pub fn frames(mut bytes: &[u8]) -> Result<Vec<&[u8]>> {
    let invalid = Error("invalid_envelope");
    require(
        !bytes.is_empty() && bytes.len() <= ENVELOPE && (1..=64).contains(&bytes[0]),
        invalid,
    )?;
    let count = bytes[0];
    bytes = &bytes[1..];
    let mut out = vec![];
    for _ in 0..count {
        require(bytes.len() >= 4, invalid)?;
        let len = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        require(
            (1..=MAX_BATCH).contains(&len) && len + 4 <= bytes.len(),
            invalid,
        )?;
        out.push(&bytes[4..len + 4]);
        bytes = &bytes[len + 4..]
    }
    require(bytes.is_empty(), invalid)?;
    Ok(out)
}
pub fn signing_bytes(request: &Value, server: &str, join: bool) -> Result<Vec<u8>> {
    require(
        request["protocol"] == 2 && request["requiredFeatures"] == json!([SPARSE_FORMAT]),
        VERSION,
    )?;
    let mut v = request.clone();
    v["deviceSignature"] = json!("");
    let (name, body) = if join {
        ("space-join", json!({"serverKey":server,"probe":v}))
    } else {
        ("handshake", json!({"nasPublicKey":server,"handshake":v}))
    };
    Ok(format!("reeflat-workspace-sync:2:{name}\n{}", canonical(&body)?).into_bytes())
}
#[derive(Default)]
pub struct GroupControl {
    limit: usize,
    quick: usize,
}
impl GroupControl {
    pub fn size(&self, file: bool, cold_tree: bool) -> usize {
        let n = if self.limit == 0 { 8 } else { self.limit };
        if file && cfg!(windows) {
            n.min(2)
        } else if file && cold_tree && cfg!(target_os = "linux") && self.limit == 0 {
            24
        } else {
            n
        }
    }
    pub fn observe(&mut self, elapsed: Duration, n: usize) -> usize {
        let ms = Duration::from_millis;
        if elapsed > ms(100) {
            self.quick = 0;
            if n > 1 {
                let next = if elapsed > ms(150) { n / 2 } else { n - 1 };
                if self.limit == 0 || next < self.limit {
                    self.limit = next
                }
            }
        } else if self.limit > 0 && n >= self.limit {
            if elapsed >= ms(60) {
                self.quick = 0
            } else {
                self.quick += 1;
                if self.quick == 4 {
                    self.quick = 0;
                    self.limit = if self.limit >= 7 { 0 } else { self.limit + 1 }
                }
            }
        }
        self.limit
    }
}
