use super::*;
mod storage;
pub use storage::{Endpoint, Grade};
const WEAK: Error = Error("bucket_recovery_only");
const DOWN: Error = Error("bucket_unreachable");
const PRECONDITION: Error = Error("bucket_precondition");
const OLD: Error = Error("bucket_unknown_read_only");
const STALE: Error = Error("bucket_frontier_rejected");
pub(in crate::workspace) const MIGRATING: Error = Error("sync_mode_pending");
const REVOKED: Error = Error("device_revoked");
const HEAD: &str = "head";
const OBJECT: usize = 4 << 20;
const MAX_PACKET: usize = OBJECT + 16384;
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| BAD)?;
    Ok(bytes)
}
fn opaque() -> Result<String> {
    Ok(hex(&random::<24>()?))
}

mod authority;
mod collection;
mod crossing;
mod format;
mod lan;
pub(in crate::workspace) use lan::{Cache, Network, Peer};
mod publication;
mod rotation;
mod transfer;
pub use authority::Account;
use authority::{Barrier, Seal};
use crossing::Handover;
use format::{FileMap, Header, Keyring, Object};
use rotation::UNLOCK_REQUIRED;
use std::time::Instant;
use transfer::Snapshot;
const FORK: Error = Error("bucket_writer_fork");
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    header: Header,
    control: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    front: Front,
    seal: Seal,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Tip {
    number: u64,
    hash: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recycle_generation: Option<u64>,
    mode: Barrier,
    revision: u64,
    previous: String,
    writers: BTreeMap<String, Tip>,
    page: Object,
    ready: bool,
    updated: String,
    request: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index: Option<Object>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot: Option<Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handover: Option<Handover>,
    previous: Option<Head>,
    batches: Vec<Batch>,
    files: Vec<FileMap>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Mark {
    #[serde(default)]
    fenced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handover: Option<Handover>,
    revision: u64,
    hash: String,
    writers: BTreeMap<String, Tip>,
    term: u64,
    members: u64,
    #[serde(default)]
    incarnation: String,
    ready: bool,
}
struct Verified {
    front: Front,
    writer: String,
    public: Vec<u8>,
    hash: String,
}
pub struct Preview {
    keys: Keyring,
    hash: String,
    pub space: String,
    pub updated: String,
    pub revision: u64,
}
pub struct Bucket<'a> {
    endpoint: &'a Endpoint,
    keys: Keyring,
    paused: Option<Error>,
}
impl Head {
    fn parse(bytes: &[u8]) -> Result<Self> {
        require(bytes.len() <= 65536, LIMIT)?;
        let head: Head = serde_json::from_slice(bytes).map_err(|_| OLD)?;
        require(encode(&head)? == bytes, INTEGRITY)?;
        Ok(head)
    }
    fn verify(
        &self,
        keys: &Keyring,
        account: &Account<'_>,
        live: &Barrier,
        fresh: bool,
        ancestor: bool,
    ) -> Result<Verified> {
        require(self.header == keys.header, STALE)?;
        keys.matches(&account.account, live)?;
        let signed: Signed = serde_json::from_slice(&keys.read_control(&self.control)?)?;
        let front = signed.front;
        front.validate_format()?;
        require(
            (front.mode == *live
                || ancestor
                    && front.mode.term <= live.term
                    && front.mode.member_gen <= live.member_gen)
                && front.revision > 0
                && front.writers.len() == 1
                && is_id(&front.request),
            STALE,
        )?;
        let sum = digest(encode(&(&self.header, &front))?);
        keys.matches(&account.account, &front.mode)?;
        let claims = account.verify(&signed.seal, &front.mode, keys.space(), &sum, fresh)?;
        require(front.writers.contains_key(text(&claims, "deviceId")), FORK)?;
        let public = B64.decode(text(&claims, "publicKey")).map_err(|_| DENY)?;
        Ok(Verified {
            front,
            writer: text(&claims, "deviceId").into(),
            public,
            hash: digest(encode(self)?),
        })
    }
}
impl Endpoint {
    pub fn preview(&self, account: &Account<'_>, password: &str) -> Result<Preview> {
        let raw = self.head()?.ok_or(MISSING)?;
        let head = Head::parse(&raw.body)?;
        let keys = head.header.open(password)?;
        let verified = head.verify(&keys, account, &account.mode()?, false, false)?;
        require(verified.front.ready, Error("bucket_initializing"))?;
        Ok(Preview {
            space: keys.space().to_owned(),
            updated: verified.front.updated,
            revision: verified.front.revision,
            hash: verified.hash,
            keys,
        })
    }
    pub fn host<'a>(
        &'a self,
        root: &Root,
        account: &Account<'_>,
        password: &str,
    ) -> Result<Bucket<'a>> {
        require(!self.inspect()?, CONFLICT)?;
        require(self.probe()? == Grade::Strong, WEAK)?;
        require(!self.inspect()?, CONFLICT)?;
        self.host_empty(root, account, password)
    }
    fn host_empty<'a>(
        &'a self,
        root: &Root,
        account: &Account<'_>,
        password: &str,
    ) -> Result<Bucket<'a>> {
        let mode = account.mode()?;
        let g = root.generation();
        root.bucket_available()?;
        let keys = Keyring::create(password, &account.account, &g.space_id, &mode)?;
        account.bind(root)?;
        let mut bucket = Bucket {
            endpoint: self,
            keys,
            paused: None,
        };
        let created = bucket.publish(
            root,
            account,
            &mode,
            (&Mark::default(), None),
            Page {
                index: None,
                snapshot: None,
                handover: None,
                previous: None,
                batches: vec![],
                files: vec![],
            },
            false,
        )?;
        require(created, Error("bucket_already_created"))?;
        root.connect_bucket(&bucket, account)?;
        while !root.bucket_mark(&bucket.keys)?.ready {
            bucket.step(root, account)?;
        }
        Ok(bucket)
    }
    pub fn join<'a>(
        &'a self,
        preview: Preview,
        account: &Account<'_>,
        device: &str,
        destination: &Path,
        protector: Arc<dyn SecretProtector>,
    ) -> Result<Bucket<'a>> {
        require(is_id(device) && !present(destination)?, CONFLICT)?;
        require(self.probe()? == Grade::Strong, WEAK)?;
        require(
            self.head()?
                .is_some_and(|r| digest(&r.body) == preview.hash),
            STALE,
        )?;
        let parent = destination.parent().ok_or(UNSAFE)?;
        let stage = Staging::new(parent)?;
        let candidate = stage.path.join("candidate");
        let root = Root::open(
            &candidate,
            Intent::Join {
                space: preview.keys.space(),
                device,
            },
            protector,
        )?;
        let expected = preview.hash.clone();
        let bucket = self.prepare_candidate(preview, account, &root)?;
        bucket.finish_candidate(account, &root, &expected)?;
        drop(root);
        require(!present(destination)?, CONFLICT)?;
        fs::rename(&candidate, destination)?;
        Pin::new(parent)?.sync()?;
        Ok(bucket)
    }
    pub(in crate::workspace) fn prepare_candidate<'a>(
        &'a self,
        preview: Preview,
        account: &Account<'_>,
        root: &Root,
    ) -> Result<Bucket<'a>> {
        let bucket = Bucket {
            endpoint: self,
            keys: preview.keys,
            paused: None,
        };
        root.prepare_sync_identity()?;
        root.connect_bucket(&bucket, account)?;
        Ok(bucket)
    }
}
impl Bucket<'_> {
    pub(in crate::workspace) fn finish_candidate(
        &self,
        account: &Account<'_>,
        root: &Root,
        expected: &str,
    ) -> Result<Barrier> {
        account.bind(root)?;
        let mode = account.mode()?;
        let (mark, _) = self.pull(root, account, &mode)?;
        require(
            mark.handover.is_none() && mark.hash == expected && mode == account.mode()?,
            STALE,
        )?;
        Ok(mode)
    }
    pub fn status(&self) -> Option<Error> {
        self.paused
    }
    pub fn storage_revocation_required(&self) -> bool {
        self.paused == Some(REVOKED)
    }
    pub fn step(&mut self, root: &Root, account: &Account<'_>) -> Result<bool> {
        if let Some(error) = self.paused {
            return Err(error);
        }
        let result = self.advance(root, account);
        if let Err(
            error @ (REVOKED | WEAK | FORK | STALE | UNLOCK_REQUIRED | DENY | INTEGRITY | OLD),
        ) = result
        {
            self.paused = Some(error);
            if error != FORK {
                root.pause_bucket(&self.keys, error, None)?;
            }
        }
        result
    }
    fn advance(&self, root: &Root, account: &Account<'_>) -> Result<bool> {
        root.check_bucket(&self.keys, account)?;
        for retry in 0..5 {
            let live = account.mode()?;
            self.keys.matches(&account.account, &live)?;
            let (mark, current) = self.pull(root, account, &live)?;
            require(mark.handover.is_none(), MIGRATING)?;
            let epoch = self.keys.epoch();
            let ready = mark.ready
                || !root.stage_workbench_baseline(&root.bucket_binding()?, &Value::Null)?;
            let packets = root.pending_batches(epoch)?;
            if packets.is_empty()
                && mark.ready
                && mark.members == live.member_gen
                && mark.term == live.term
            {
                return Ok(false);
            }
            let page = Page::pending(Head::parse(&current.body)?, &packets)?;
            if self.publish(
                root,
                account,
                &live,
                (&mark, Some(&current.tag)),
                page,
                ready,
            )? {
                self.pull(root, account, &account.mode()?)?;
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(10 << retry));
        }
        Err(CONFLICT)
    }
    fn publish(
        &self,
        root: &Root,
        account: &Account<'_>,
        mode: &Barrier,
        prior: (&Mark, Option<&str>),
        mut page: Page,
        ready: bool,
    ) -> Result<bool> {
        let (mark, tag) = prior;
        require(mark.handover.is_none(), STALE)?;
        let writer = root.generation().device_id;
        let revision = mark.revision.checked_add(1).ok_or(LIMIT)?;
        let batch = collection::batch_key(revision)?;
        let pool = account
            .network
            .as_ref()
            .filter(|_| root.lan_enabled().unwrap_or(false))
            .map(|n| (n.cache, n.cache.revision()));
        let mut staged = lan::Packets::default();
        page.prepare(self, root, &batch, pool.map(|_| &mut staged))?;
        let bytes = encode(&page)?;
        let tip = next_tip(root.writer_tip(&self.keys, mark, &writer)?.as_ref(), &bytes)?;
        let writers = BTreeMap::from([(writer, tip)]);
        let front = Front {
            list_format: Some(super::LIST_FORMAT.into()),
            recycle_generation: Some(revision),
            mode: mode.clone(),
            revision,
            previous: mark.hash.clone(),
            writers,
            page: self.keys.upload_as(self.endpoint, &bytes, None, batch)?,
            ready,
            updated: utc()?,
            request: id()?,
        };
        let sum = digest(encode(&(&self.keys.header, &front))?);
        let (seal, deadline) = account.sign(root, mode, &sum)?;
        let next = self.keys.seal_head(account, root, front, seal)?;
        let verified = next.verify(&self.keys, account, mode, true, false)?;
        let packet = encode(&next)?;
        require(packet.len() <= 65536, LIMIT)?;
        require(Instant::now() < deadline, Error("writer_proof_expired"))?;
        require((account.permits)(mode.term, mode.member_gen), STALE)?;
        let result = self.endpoint.put(HEAD, tag.unwrap_or("*"), &packet);
        if result == Err(PRECONDITION) {
            return Ok(false);
        }
        if result.is_err() && result != Err(DOWN) {
            result?
        }
        let current = self.endpoint.head()?.ok_or(DOWN)?;
        if current.body == packet {
            require(tag != Some(&current.tag), WEAK)?;
            if let Some((pool, revision)) = pool {
                pool.publish(staged, &mark.hash, &verified.hash, revision);
            }
            return Ok(true);
        }
        if tag.is_none() {
            return Ok(false);
        }
        let seen = Head::parse(&current.body)?.verify(&self.keys, account, mode, false, false)?;
        require(seen.front.request != verified.front.request, INTEGRITY)?;
        require(
            seen.front.revision > verified.front.revision || result.is_err(),
            WEAK,
        )?;
        Ok(true)
    }
}
fn next_tip(old: Option<&Tip>, bytes: &[u8]) -> Result<Tip> {
    let number = old.map_or(0, |v| v.number).checked_add(1).ok_or(LIMIT)?;
    Ok(Tip {
        number,
        hash: digest(encode(&(old, digest(bytes)))?),
    })
}
fn blobs(batches: &[Batch]) -> Result<BTreeMap<String, Blob>> {
    let mut out = BTreeMap::new();
    for blob in batches
        .iter()
        .flat_map(|b| &b.units)
        .flat_map(|u| &u.changes)
        .flat_map(|c| &c.blobs)
    {
        require(
            hash_valid(&blob.sha256)
                && blob.bytes.0 >= 0
                && out
                    .insert(blob.sha256.clone(), blob.clone())
                    .is_none_or(|b: Blob| b == *blob),
            INTEGRITY,
        )?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
