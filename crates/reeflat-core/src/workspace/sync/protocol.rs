use super::*;
pub const STREAM_FORMAT: &str = "authenticated-windows-v1";
pub const LIST_FORMAT: &str = "workspace-order-v1";
pub const FILE_PAGES: &str = "paged-file-dependencies-v1";
pub const MEMBER_PAGES: &str = "paged-members-v1";
pub(in crate::workspace) fn required_features() -> Value {
    json!([
        SPARSE_FORMAT,
        STREAM_FORMAT,
        LIST_FORMAT,
        FILE_PAGES,
        MEMBER_PAGES,
        COLD_MEDIA
    ])
}
pub const BLOCK_BYTES: usize = 256 << 10;
pub const WINDOW_BYTES: usize = 4 * BLOCK_BYTES;
pub const WIRE_LIMIT: usize = MAX_PULL + 65536;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ObjectWindow {
    pub epoch: String,
    pub blob: Blob,
    pub offset: Option<Sequence>,
    pub download: bool,
}
impl ObjectWindow {
    pub(crate) fn decode(bytes: &mut &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(&cold::read_frame(bytes, 1024)?)?)
    }
    pub fn encode(&self, contents: &[u8]) -> Result<Vec<u8>> {
        let header = encode(self)?;
        require(
            header.len() <= 1024 && contents.len() <= WINDOW_BYTES,
            LIMIT,
        )?;
        let mut bytes = Vec::with_capacity(header.len() + 4 + contents.len());
        cold::frame(&mut bytes, &header)?;
        bytes.extend_from_slice(contents);
        Ok(bytes)
    }
}
pub const PREFIX: &str = "/api/sync";
pub(crate) fn hub_target<'a>(method: &str, target: &'a str) -> Result<(&'a str, &'a str)> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let endpoint = path
        .strip_prefix(PREFIX)
        .and_then(|p| p.strip_prefix('/'))
        .ok_or(Error("not_found"))?;
    require(
        !endpoint.is_empty()
            && endpoint
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/'))
            && !query.contains('#')
            && (path == target
                || method == "GET"
                    && matches!(endpoint, "pull" | "events" | "cold-v2" | "cold-v1/pack")),
        INVALID,
    )?;
    Ok((endpoint, query))
}
pub const MAX_BATCH: usize = 1 << 20;
pub const MAX_PULL: usize = 4 << 20;

pub const MAX_OBJECT: usize = 64 << 20;
pub const ENVELOPE: usize = MAX_BATCH + 4 * 16 + 1;
const INLINE_LIMIT: usize = 4096;
pub(super) fn inline_file(units: &[Unit]) -> Option<&Blob> {
    let [unit] = units else { return None };
    let mut files = unit.changes.iter().filter(|c| !c.blobs.is_empty());
    let change = files.next()?;
    let [blob] = change.blobs.as_slice() else {
        return None;
    };
    (change.domain == "platform"
        && change.kind == "file-object"
        && (1..=INLINE_LIMIT as i64).contains(&blob.bytes.0)
        && files.next().is_none())
    .then_some(blob)
}
pub(super) fn attach_inline(message: &[u8], content: &[u8]) -> Result<Vec<u8>> {
    require(
        !message.is_empty()
            && (1..=INLINE_LIMIT).contains(&content.len())
            && message.len() + 4 + content.len() <= ENVELOPE,
        LIMIT,
    )?;
    let mut packed = Vec::with_capacity(4 + content.len() + message.len());
    packed.extend([0, 1]);
    packed.extend((content.len() as u16).to_be_bytes());
    packed.extend(content);
    packed.extend(message);
    Ok(packed)
}
pub(super) fn split_inline(packet: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    if packet.first() != Some(&0) {
        return Ok((packet, None));
    }
    require(
        packet.len() >= 4 && packet.len() <= ENVELOPE && packet[1] == 1,
        INVALID,
    )?;
    let size = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    require(
        (1..=INLINE_LIMIT).contains(&size) && packet.len() > size + 4,
        INVALID,
    )?;
    Ok((&packet[size + 4..], Some(&packet[4..size + 4])))
}
pub(super) fn inline_bytes(root: &Root, units: &[Unit], size: usize) -> Result<Option<Vec<u8>>> {
    let Some(blob) = inline_file(units).filter(|b| size + 4 + b.bytes.0 as usize <= ENVELOPE)
    else {
        return Ok(None);
    };
    let mut file = root.sync_object(blob)?;
    let bytes = read_part(&mut file, blob.bytes.0 as u64, 0)?;
    require(digest(&bytes) == blob.sha256, INTEGRITY)?;
    Ok(Some(bytes))
}
pub(super) fn install_inline(root: &Root, units: &[Unit], bytes: &[u8]) -> Result<()> {
    let blob = inline_file(units).ok_or(INVALID)?;
    require(
        bytes.len() as i64 == blob.bytes.0 && digest(bytes) == blob.sha256,
        INTEGRITY,
    )?;
    if root.sync_object(blob).is_err() {
        root.store_sync_object(blob, bytes)?;
    }
    Ok(())
}
#[test]
fn bounded_inline_frame() -> Result<()> {
    let frame = window(&[b"batch"])?;
    assert_eq!(split_inline(&frame)?, (frame.as_slice(), None));
    let content = vec![3; INLINE_LIMIT];
    let wire = attach_inline(&frame, &content)?;
    assert_eq!(
        split_inline(&wire)?,
        (frame.as_slice(), Some(content.as_slice()))
    );
    for n in 1..=4 + content.len() {
        assert!(split_inline(&wire[..n]).is_err());
    }
    assert!(attach_inline(&frame, &vec![0; INLINE_LIMIT + 1]).is_err());
    assert!(attach_inline(&vec![1; ENVELOPE], &content).is_err());
    assert!(split_inline(&[0, 2, 0, 1, 8, 9]).is_err());
    Ok(())
}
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
pub(crate) fn check_protocol(request: &Value) -> Result<()> {
    require(
        request["protocol"] == 2 && request["requiredFeatures"] == required_features(),
        VERSION,
    )
}
pub fn signing_bytes(request: &Value, server: &str, join: bool) -> Result<Vec<u8>> {
    check_protocol(request)?;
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
