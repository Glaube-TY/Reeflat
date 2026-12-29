use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
mod wire;
#[cfg(test)]
pub(super) use wire::check_authority;
#[test]
fn cache_packet_bounds_and_eviction() -> Result<()> {
    let pool = Cache::default();
    let head = digest("one");
    let revision = pool.revision();
    let mut key = Block {
        key: opaque()?,
        hash: digest("cipher"),
        offset: 0,
        size: 1,
    };
    key.packet_size()?;
    for (offset, size) in [(0, 0), (0, OBJECT as u64 + 1), (1, 32), (u64::MAX, 1)] {
        assert!(
            Block {
                offset,
                size,
                ..key.clone()
            }
            .packet_size()
            .is_err()
        );
    }
    assert!(
        Block {
            key: "../".into(),
            ..key.clone()
        }
        .packet_size()
        .is_err()
    );
    let first = key.clone();
    for _ in 0..=SLOTS {
        pool.remember(&head, revision, key.clone(), vec![9]);
        key.key = opaque()?;
    }
    assert!(pool.packet(&head, &first).is_none());
    assert_eq!(pool.packets.lock().unwrap().entries.len(), SLOTS);
    pool.remember(&head, revision, key.clone(), vec![8]);
    assert!(pool.packet(&digest("other"), &key).is_none());
    pool.clear();
    pool.remember(&head, revision, key, vec![9]);
    assert!(!pool.populated());
    Ok(())
}
pub(super) const SLOTS: usize = 8;
const RETRY: Duration = Duration::from_secs(12);

pub(in crate::workspace) struct Peer {
    pub installation: String,
    pub client: HubClient,
}
type Locate<'a> = dyn Fn(&str) -> Result<Option<Peer>> + Sync + 'a;
pub(in crate::workspace) struct Network<'a> {
    pub cache: &'a Cache,
    pub locate: Box<Locate<'a>>,
}
#[derive(Default)]
pub(in crate::workspace) struct Cache {
    packets: Mutex<Packets>,
    revision: AtomicU64,
    retry: Mutex<Option<Instant>>,
    offered: Mutex<Option<Instant>>,
    origin: AtomicU64,
    peer: AtomicU64,
    local: AtomicU64,
    served: AtomicU64,
    fallback: AtomicU64,
    handshake: AtomicU64,
    queued: AtomicU64,
}
fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Block {
    key: String,
    hash: String,
    offset: u64,
    size: u64,
}
impl Block {
    fn packet_size(&self) -> Result<usize> {
        require(
            collection::valid_key(&self.key)
                && hash_valid(&self.hash)
                && self.offset.is_multiple_of(OBJECT as u64)
                && self
                    .offset
                    .checked_add(self.size)
                    .is_some_and(|n| n <= i64::MAX as u64)
                && (1..=OBJECT as u64).contains(&self.size),
            INVALID,
        )?;
        let count = segments::packet_length(self.size as usize)?;
        require(count <= MAX_PACKET, LIMIT)?;
        Ok(count)
    }
    fn new(object: &Object, offset: u64, size: u64) -> Self {
        Self {
            key: object.key.clone(),
            hash: object.hash.clone(),
            offset,
            size,
        }
    }
}
#[derive(Default)]
pub(super) struct Packets {
    entries: VecDeque<(Block, Arc<Vec<u8>>)>,
    head: String,
}
impl Packets {
    fn add(&mut self, block: Block, packet: Vec<u8>) {
        self.entries.retain(|(old, _)| old != &block);
        if self.entries.len() >= SLOTS {
            self.entries.pop_front();
        }
        self.entries.push_back((block, Arc::new(packet)));
    }
    pub(super) fn stage(&mut self, object: &Object, offset: u64, size: usize, packet: Vec<u8>) {
        self.add(Block::new(object, offset, size as u64), packet);
    }
}
impl Cache {
    pub(in crate::workspace) fn status(&self, enabled: bool) -> Value {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        json!({"enabled":enabled,"originBytes":read(&self.origin).to_string(),"peerBytes":read(&self.peer).to_string(),"servedBytes":read(&self.served).to_string(),"localBytes":read(&self.local).to_string(),"fallbacks":read(&self.fallback),"handshakeMs":read(&self.handshake),"queueMs":read(&self.queued)})
    }
    pub(in crate::workspace) fn clear(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        *self.packets.lock().unwrap() = Packets::default();
        self.retry.lock().unwrap().take();
        self.offered.lock().unwrap().take();
    }
    pub(in crate::workspace) fn populated(&self) -> bool {
        !self.packets.lock().unwrap().entries.is_empty()
    }
    pub(in crate::workspace) fn advertise(&self) -> bool {
        if !self.populated() {
            return false;
        }
        let mut at = self.offered.lock().unwrap();
        if at.is_some_and(|start| start.elapsed() < Duration::from_secs(60)) {
            return false;
        }
        *at = Some(Instant::now());
        true
    }
    fn packet(&self, head: &str, block: &Block) -> Option<Arc<Vec<u8>>> {
        let packets = self.packets.lock().unwrap();
        if packets.head != head {
            return None;
        }
        packets
            .entries
            .iter()
            .find(|(k, _)| k == block)
            .map(|(_, v)| v.clone())
    }
    fn remember(&self, head: &str, rev: u64, block: Block, packet: Vec<u8>) {
        let mut packets = self.packets.lock().unwrap();
        if rev != self.revision.load(Ordering::Acquire) {
            return;
        }
        if packets.head != head {
            packets.head = head.to_owned();
            packets.entries.clear();
        }
        packets.add(block, packet);
    }
    pub(super) fn publish(&self, staged: Packets, parent: &str, head: &str, rev: u64) {
        let mut packets = self.packets.lock().unwrap();
        if rev == self.revision.load(Ordering::Acquire) {
            if packets.head != parent {
                packets.entries.clear();
            }
            packets.head = head.into();
            for (block, packet) in staged.entries {
                if packets.entries.len() == SLOTS {
                    packets.entries.pop_front();
                }
                packets.entries.push_back((block, packet));
            }
        }
    }
    pub(super) fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
}

struct Scope<'a> {
    root: &'a Root,
    keys: &'a Keyring,
    account: &'a Account<'a>,
    mode: &'a Barrier,
    head: String,
    revision: u64,
    binding: Value,
}
impl<'a> Scope<'a> {
    fn new(
        root: &'a Root,
        keys: &'a Keyring,
        account: &'a Account<'a>,
        mode: &'a Barrier,
        head: String,
    ) -> Result<Self> {
        let binding = root.bucket_binding()?;
        let revision = account.network.as_ref().map_or(0, |n| n.cache.revision());
        Ok(Self {
            root,
            keys,
            account,
            mode,
            head,
            revision,
            binding,
        })
    }
    fn current(&self) -> Result<()> {
        require(
            (self.account.permits)(self.mode.term, self.mode.member_gen)
                && self.root.bucket_binding()? == self.binding
                && self.binding["accountId"] == self.account.account
                && self.binding["paused"] != true
                && self.binding["revoked"] != true
                && !self.root.offline(),
            STALE,
        )
    }
    fn active(&self) -> Result<()> {
        self.current()?;
        require(
            self.account
                .network
                .as_ref()
                .is_some_and(|n| n.cache.revision() == self.revision)
                && self.root.lan_enabled()?
                && self.binding["incarnation"] == self.mode.generation
                && self.binding["header"] == json!(self.keys.header),
            STALE,
        )
    }
    fn context(&self) -> Result<String> {
        Ok(digest(encode(&(
            "reeflat-cache-1",
            &self.account.account,
            self.keys.space(),
            self.keys.epoch(),
            &self.keys.header.slot,
            self.keys.header.generation,
            self.mode,
            &self.head,
        ))?))
    }
}
pub(super) struct Download<'a> {
    scope: Scope<'a>,
    network: Option<&'a Network<'a>>,
    session: Option<wire::Session>,
    bypass: bool,
    unreachable: bool,
    origin: u64,
    requests: u64,
    waiting: Duration,
    peers: u64,
}
impl<'a> Download<'a> {
    pub(super) fn new(
        root: &'a Root,
        keys: &'a Keyring,
        account: &'a Account<'a>,
        live: &'a Barrier,
        head: String,
        eligible: bool,
    ) -> Result<Self> {
        let scope = Scope::new(root, keys, account, live, head)?;
        let network = account
            .network
            .as_ref()
            .filter(|_| eligible && scope.active().is_ok());
        Ok(Self {
            scope,
            network,
            session: None,
            bypass: false,
            unreachable: false,
            origin: 0,
            requests: 0,
            waiting: Duration::ZERO,
            peers: 0,
        })
    }
    fn fetch(&mut self, block: &Block) -> Result<Vec<u8>> {
        let net = self.network.ok_or(DOWN)?;
        self.scope.active()?;
        if !self.session.as_ref().is_some_and(wire::Session::usable) {
            let started = Instant::now();
            let peer = (net.locate)(self.scope.keys.epoch())?.ok_or(DOWN)?;
            net.cache
                .queued
                .fetch_add(elapsed(started), Ordering::Relaxed);
            let started = Instant::now();
            let connection = wire::Session::connect(&self.scope, peer, self.scope.greeting()?);
            net.cache
                .handshake
                .fetch_add(elapsed(started), Ordering::Relaxed);
            self.session = Some(connection?);
        }
        let bytes = self.session.as_mut().ok_or(DOWN)?.get(block)?;
        self.scope.active()?;
        Ok(bytes)
    }
    pub(super) fn read(
        &mut self,
        keys: &Keyring,
        endpoint: &Endpoint,
        object: &Object,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>> {
        let block = Block::new(object, offset, size);
        let expected = block.packet_size()?;
        let open = |packet: &[u8]| {
            require(packet.len() == expected, INTEGRITY)?;
            let plain = keys.open_object(object, packet, Some(offset))?;
            require(plain.len() as u64 == size, INTEGRITY)?;
            Ok(plain)
        };
        if self.network.is_some() {
            self.scope.current()?;
        }
        let active = self.network.filter(|_| self.scope.active().is_ok());
        let cache = active.map(|n| n.cache);
        if let Some(pool) = cache {
            if !self.bypass
                && let Some(bytes) = pool.packet(&self.scope.head, &block)
                && let Ok(plain) = open(&bytes)
            {
                pool.local.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                return Ok(plain);
            }
            if !self.unreachable
                && (self.bypass
                    || pool
                        .retry
                        .lock()
                        .unwrap()
                        .is_none_or(|t| t.elapsed() >= RETRY))
            {
                match self
                    .fetch(&block)
                    .and_then(|packet| open(&packet).map(|plain| (packet, plain)))
                {
                    Ok((packet, plain)) => {
                        self.peers += packet.len() as u64;
                        pool.peer.fetch_add(packet.len() as u64, Ordering::Relaxed);
                        pool.remember(&self.scope.head, self.scope.revision, block, packet);
                        return Ok(plain);
                    }
                    Err(MISSING) => {
                        pool.fallback.fetch_add(1, Ordering::Relaxed);
                        self.scope.current()?;
                    }
                    Err(_) => {
                        self.session = None;
                        self.unreachable = true;
                        pool.fallback.fetch_add(1, Ordering::Relaxed);
                        *pool.retry.lock().unwrap() = Some(Instant::now());
                        self.scope.current()?;
                        if self.scope.account.mode()? != *self.scope.mode {
                            return Err(STALE);
                        }
                        self.scope.account.proof(
                            &self.scope.root.generation(),
                            self.scope.mode,
                            &self.scope.root.signing_identity()?,
                        )?;
                        require(
                            digest(endpoint.head()?.ok_or(STALE)?.body) == self.scope.head,
                            PRECONDITION,
                        )?;
                    }
                }
            }
        }
        let start = Instant::now();
        let packet = endpoint.get(&object.key, expected)?.ok_or(MISSING)?.body;
        self.requests += 1;
        self.waiting += start.elapsed();
        self.origin += packet.len() as u64;
        if let Some(net) = self.scope.account.network.as_ref() {
            net.cache
                .origin
                .fetch_add(packet.len() as u64, Ordering::Relaxed);
        }
        let plain = open(&packet)?;
        if let Some(pool) = cache {
            pool.remember(&self.scope.head, self.scope.revision, block, packet);
        }
        Ok(plain)
    }
}
impl Root {
    pub(in crate::workspace) fn verify_attachment(&self, account: &Account<'_>) -> Result<Value> {
        let (endpoint, preview) = self.saved_bucket(account)?;
        let live = account.mode()?;
        let mut permit = authority::Reader::admit(self, self, account, &live)?;
        let mark = self.bucket_mark(&preview.keys)?;
        require(mark.handover.is_none() && mark.ready, STALE)?;
        let mut head = Head::parse(&endpoint.head()?.ok_or(STALE)?.body)?;
        let mut expected = mark.hash.clone();
        let mut revision = mark.revision;
        let mut keys = preview.keys.duplicate()?;
        for index in 0..32 {
            keys.rewind(&endpoint, &head.header)?;
            let verified = head.verify(&keys, account, &live, false, index > 0)?;
            let front = verified.front;
            require(
                verified.hash == expected
                    && front.revision == revision
                    && (index > 0 || head.header == preview.keys.header),
                STALE,
            )?;
            let owner = front.recycle_generation.map(|_| front.page.key.as_str());
            let page: Page =
                serde_json::from_slice(&keys.download(&endpoint, &front.page, None)?)?;
            if let Some(map) = page.files.iter().find(|m| m.parts.len() > 1) {
                let blob = map.blob();
                let total = u64::try_from(blob.bytes.0).map_err(|_| INVALID)?;
                require(
                    blobs(&page.batches)?.get(&blob.sha256) == Some(blob)
                        && map.parts.len() as u64 == total.div_ceil(OBJECT as u64),
                    INTEGRITY,
                )?;
                for part in &map.parts {
                    collection::member(part, owner)?;
                }
                let mut file = self.sync_object(blob)?;
                let mut hash = Sha256::new();
                let mut buf = vec![0; WINDOW_BYTES];
                let mut download =
                    Download::new(self, &preview.keys, account, &live, mark.hash.clone(), true)?;
                download.bypass = true;
                let start = Instant::now();
                let mut offset = 0;
                for part in &map.parts {
                    if permit.valid().is_err() {
                        permit.renew(self)?;
                    }
                    let bytes = download.read(
                        &keys,
                        &endpoint,
                        part,
                        offset,
                        (total - offset).min(OBJECT as u64),
                    )?;
                    for window in bytes.chunks(WINDOW_BYTES) {
                        file.read_exact(&mut buf[..window.len()])?;
                        require(window == &buf[..window.len()], INTEGRITY)?;
                    }
                    hash.update(&bytes);
                    offset += bytes.len() as u64;
                }
                let elapsed_ms = elapsed(start);
                require(
                    file.read(&mut [0])? == 0
                        && offset == total
                        && hex(&hash.finalize()) == blob.sha256,
                    INTEGRITY,
                )?;
                permit.renew(self)?;
                require(
                    digest(endpoint.head()?.ok_or(STALE)?.body) == mark.hash,
                    PRECONDITION,
                )?;
                return Ok(
                    json!({"bytes":total.to_string(),"originBytes":download.origin.to_string(),"peerBytes":download.peers.to_string(),"elapsedMs":elapsed_ms,"requests":download.requests,"storageMs":download.waiting.as_millis()}),
                );
            }
            let Some(previous) = page.previous else { break };
            head = previous;
            expected = front.previous;
            revision = revision.checked_sub(1).ok_or(STALE)?;
        }
        Err(Error("missing_attachment"))
    }
}
