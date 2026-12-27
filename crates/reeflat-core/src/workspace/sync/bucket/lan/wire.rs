use super::*;
use authority::Proof;
use serde::de::DeserializeOwned;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Greeting {
    nonce: [u8; 32],
    proof: Proof,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    signature: String,
    unlocked: String,
}
fn send(stream: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = encode(value)?;
    require(bytes.len() <= 8192, LIMIT)?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}
fn length(stream: &mut impl Read) -> Result<usize> {
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes) as usize)
}
fn read<T: DeserializeOwned>(stream: &mut impl Read) -> Result<T> {
    let size = length(stream)?;
    require(size <= 8192, LIMIT)?;
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn transcript(
    channel: &[u8; 32],
    scope: &str,
    client: &Greeting,
    server: &Greeting,
) -> Result<String> {
    Ok(digest(encode(&(
        "reeflat-packet-cache-v1",
        channel,
        scope,
        client,
        server,
    ))?))
}
impl Scope<'_> {
    pub(super) fn greeting(&self) -> Result<(SigningKey, Greeting, Instant)> {
        self.active()?;
        let key = self.root.signing_identity()?;
        let (proof, deadline) = self
            .account
            .proof(&self.root.generation(), self.mode, &key)?;
        let greeting = Greeting {
            nonce: random()?,
            proof,
        };
        Ok((key, greeting, deadline))
    }
    fn answer(&self, role: &str, key: &SigningKey, transcript: &str) -> Result<Answer> {
        let message = encode(&("bucket-cache", role, transcript))?;
        Ok(Answer {
            signature: B64.encode(key.sign(&message).to_bytes()),
            unlocked: B64.encode(self.keys.key.seal_frames(13, &message, b"unlocked")?),
        })
    }
    fn authenticate(
        &self,
        role: &str,
        claims: &Value,
        transcript: &str,
        answer: &Answer,
    ) -> Result<()> {
        let message = encode(&("bucket-cache", role, transcript))?;
        verify_signature(
            &B64.decode(text(claims, "publicKey")).map_err(|_| DENY)?,
            &message,
            &B64.decode(&answer.signature).map_err(|_| DENY)?,
        )?;
        let tag = B64.decode(&answer.unlocked).map_err(|_| DENY)?;
        require(
            self.keys.key.open_frames(13, &message, &tag)? == b"unlocked",
            DENY,
        )
    }
    fn peer(&self, greeting: &Greeting, deadline: Instant) -> Result<(Value, Instant)> {
        let fields = self
            .account
            .claims(&greeting.proof, self.mode, self.keys.space(), true)?;
        require(
            fields["installationId"] != self.account.installation
                && fields["deviceId"] != self.root.generation().device_id,
            DENY,
        )?;
        let until = fields["expiresAt"].as_u64().ok_or(DENY)?;
        let remaining = until.saturating_sub(authority::millis()?).min(30_000);
        require(remaining > 0, DENY)?;
        Ok((
            fields,
            deadline.min(Instant::now() + Duration::from_millis(remaining)),
        ))
    }
}

pub(super) struct Session {
    stream: Box<dyn client::Duplex>,
    deadline: Instant,
    left: usize,
}
impl Session {
    pub(super) fn connect(
        scope: &Scope<'_>,
        peer: Peer,
        greeting: (SigningKey, Greeting, Instant),
    ) -> Result<Self> {
        let (mut stream, channel) = peer.client.cache_stream()?;
        let (key, client, deadline) = greeting;
        let context = scope.context()?;
        send(&mut stream, &(&context, &client))?;
        let (server, answer): (Greeting, Answer) = read(&mut stream)?;
        let (claims, deadline) = scope.peer(&server, deadline)?;
        require(
            claims["installationId"] == peer.installation
                && server_fingerprint(&B64.decode(text(&claims, "publicKey")).map_err(|_| DENY)?)
                    == peer.client.server_key,
            DENY,
        )?;
        let sum = transcript(&channel, &context, &client, &server)?;
        scope.authenticate("provider", &claims, &sum, &answer)?;
        scope.active()?;
        require(Instant::now() < deadline, DENY)?;
        send(&mut stream, &scope.answer("reader", &key, &sum)?)?;
        Ok(Self {
            stream,
            deadline,
            left: SLOTS,
        })
    }
    pub(super) fn usable(&self) -> bool {
        self.left > 0 && self.deadline > Instant::now()
    }
    pub(super) fn get(&mut self, block: &Block) -> Result<Vec<u8>> {
        require(self.usable(), DENY)?;
        self.left -= 1;
        send(&mut self.stream, block)?;
        let size = length(&mut self.stream)?;
        require(size != 0, MISSING)?;
        require(size == block.packet_size()?, INTEGRITY)?;
        let mut packet = vec![0; size];
        let started = Instant::now();
        for piece in packet.chunks_mut(65536) {
            self.stream.read_exact(piece)?;
            require(
                Instant::now() < self.deadline && started.elapsed() < Duration::from_secs(4),
                DOWN,
            )?;
        }
        Ok(packet)
    }
}

#[cfg(test)]
pub(in crate::workspace::sync::bucket) fn check_authority(
    source: &Root,
    keys: &Keyring,
    alice: &Account<'_>,
    reader: &Root,
    bob: &Account<'_>,
    live: &Barrier,
    head: String,
) -> Result<()> {
    let sender = Scope::new(source, keys, alice, live, head.clone())?;
    let receiver = Scope::new(reader, keys, bob, live, head)?;
    let (key, server, deadline) = sender.greeting()?;
    let (_, client, _) = receiver.greeting()?;
    let (claims, _) = receiver.peer(&server, deadline)?;
    let challenge = transcript(&[8; 32], &sender.context()?, &client, &server)?;
    let answer = sender.answer("provider", &key, &challenge)?;
    receiver.authenticate("provider", &claims, &challenge, &answer)?;
    assert!(
        receiver
            .authenticate("reader", &claims, &challenge, &answer)
            .is_err()
    );
    let replay = transcript(&[9; 32], &sender.context()?, &client, &server)?;
    assert!(
        receiver
            .authenticate("provider", &claims, &replay, &answer)
            .is_err()
    );
    assert!(receiver.peer(&client, deadline).is_err());
    let mut altered = json!(server);
    altered["proof"]["signature"] = json!(B64.encode([0; 64]));
    assert!(
        receiver
            .peer(&serde_json::from_value(altered)?, deadline)
            .is_err()
    );
    let mut newer = live.clone();
    newer.member_gen += 1;
    assert!(
        bob.claims(&server.proof, &newer, keys.space(), true)
            .is_err()
    );
    assert!(bob.claims(&server.proof, live, &id()?, true).is_err());
    let mut locked = answer;
    locked.unlocked = B64.encode([0; 48]);
    assert!(
        receiver
            .authenticate("provider", &claims, &challenge, &locked)
            .is_err()
    );
    Ok(())
}
#[cfg(any(windows, target_os = "linux"))]
impl Root {
    pub(in crate::workspace) fn serve_cache(
        &self,
        account: &Account<'_>,
        stream: &mut (impl Read + Write),
        channel: [u8; 32],
    ) -> Result<()> {
        let pool = account.network.as_ref().ok_or(DENY)?.cache;
        let (context, client): (String, Greeting) = read(stream)?;
        require(hash_valid(&context) && pool.populated(), DENY)?;
        let (endpoint, preview) = self.saved_bucket(account)?;
        let keys = preview.keys;
        let live = account.mode()?;
        let scope = Scope::new(self, &keys, account, &live, preview.hash)?;
        scope.active()?;
        require(
            scope.context()? == context && pool.packets.lock().unwrap().head == scope.head,
            STALE,
        )?;
        let (claims, peer_deadline) =
            scope.peer(&client, Instant::now() + Duration::from_secs(30))?;
        let (key, server, deadline) = scope.greeting()?;
        let deadline = deadline.min(peer_deadline);
        let sum = transcript(&channel, &context, &client, &server)?;
        send(stream, &(&server, scope.answer("provider", &key, &sum)?))?;
        scope.authenticate("reader", &claims, &sum, &read(stream)?)?;
        let current = endpoint.head()?.ok_or(STALE)?;
        let verified = Head::parse(&current.body)?.verify(&keys, account, &live, false, false)?;
        require(
            verified.front.ready && verified.hash == scope.head && account.mode()? == live,
            STALE,
        )?;
        let mut requested = BTreeSet::new();
        for _ in 0..SLOTS {
            let block: Block = read(stream)?;
            let size = block.packet_size()?;
            require(requested.insert(block.key.clone()), DENY)?;
            scope.active()?;
            let mark = self.bucket_mark(&keys)?;
            require(
                mark.hash == scope.head && mark.handover.is_none() && mark.ready,
                STALE,
            )?;
            let Some(packet) = pool.packet(&scope.head, &block) else {
                stream.write_all(&0u32.to_be_bytes())?;
                stream.flush()?;
                continue;
            };
            require(
                packet.len() == size && digest(&*packet) == block.hash,
                INTEGRITY,
            )?;
            require(Instant::now() < deadline, DENY)?;
            stream.write_all(&(size as u32).to_be_bytes())?;
            for part in packet.chunks(65536) {
                require(
                    (account.permits)(live.term, live.member_gen)
                        && pool.revision() == scope.revision
                        && Instant::now() < deadline,
                    DENY,
                )?;
                stream.write_all(part)?;
            }
            stream.flush()?;
            pool.served.fetch_add(size as u64, Ordering::Relaxed);
        }
        Ok(())
    }
}
