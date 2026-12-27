use super::*;
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, CryptoProvider},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use std::{
    io::{BufRead, BufReader},
    net::{TcpStream, ToSocketAddrs},
};
const CACHE: &str = "/api/sync/cache";
const DOWN: Error = Error("peer_unreachable");
pub fn endpoint_pin(leaf: &CertificateDer<'_>, hostname: &str) -> Result<String> {
    let name = ServerName::try_from(hostname).map_err(|_| INVALID)?;
    let parsed = webpki::EndEntityCert::try_from(leaf).map_err(|_| INVALID)?;
    parsed
        .verify_is_valid_for_subject_name(&name)
        .map_err(|_| INVALID)?;
    Ok(digest(parsed.subject_public_key_info().as_ref()))
}
#[derive(Debug)]
pub(super) struct Pinned {
    pub(super) fingerprint: String,
    pub(super) provider: Arc<CryptoProvider>,
    pub(super) exact_leaf: bool,
}
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let parsed = webpki::EndEntityCert::try_from(cert).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        let actual = if self.exact_leaf {
            parsed.verify_is_valid_for_subject_name(name).map_err(|_| {
                rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName)
            })?;
            digest(cert.as_ref())
        } else {
            digest(parsed.subject_public_key_info().as_ref())
        };
        if actual != self.fingerprint {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
pub fn service_origin(address: &str) -> Result<url::Url> {
    origin(address, false)
}
pub(crate) fn hub_origin(address: &str) -> Result<url::Url> {
    origin(address, true)
}
fn origin(address: &str, hub: bool) -> Result<url::Url> {
    let u = url::Url::parse(address).map_err(|_| INVALID)?;
    require(
        address.len() <= 512
            && (u.scheme() == "https"
                || u.scheme() == "http"
                    && (hub
                        || match u.host() {
                            Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback(),
                            Some(url::Host::Ipv6(ip)) => ip.is_unique_local() || ip.is_loopback(),
                            _ => false,
                        }))
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.path() == "/"
            && u.query().is_none()
            && u.fragment().is_none()
            && !address.contains(['\r', '\n', '\\']),
        INVALID,
    )?;
    Ok(u)
}
fn blob_path(target: &str) -> bool {
    target
        .strip_prefix("/api/sync/blobs/")
        .is_some_and(hash_valid)
}
#[cfg(test)]
pub(super) fn missing_query(epoch: &str, blob: &Blob) -> Result<Vec<u8>> {
    encode(&json!({"epoch":epoch,"blobs":[blob]}))
}
struct CacheSocket {
    socket: TcpStream,
    deadline: std::time::Instant,
}
impl Read for CacheSocket {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if std::time::Instant::now() >= self.deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.socket.read(bytes)
    }
}
impl Write for CacheSocket {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket.flush()
    }
}
pub(super) trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}
struct IdleConnection {
    stream: Box<dyn Duplex>,
    address: String,
    pin: String,
    channel: std::sync::Weak<Channel>,
    idle_since: std::time::Instant,
}
thread_local! {
    static IDLE:std::cell::RefCell<Option<IdleConnection>>=const{std::cell::RefCell::new(None)};
}
#[derive(Default)]
pub(crate) struct WindowQueue {
    epoch: String,
    pin: String,
    channel: Option<std::sync::Weak<Channel>>,
    upload: Option<Arc<Vec<u8>>>,
    download: Option<Blob>,
    prepared: Option<String>,
    failure: Option<Error>,
}

impl WindowQueue {
    pub(crate) fn pending(&self) -> bool {
        self.upload.is_some() || self.download.is_some()
    }
    fn select(&mut self, epoch: &str, pin: &str, channel: &Arc<Channel>) -> Result<()> {
        if self.epoch != epoch
            || self.pin != pin
            || self
                .channel
                .as_ref()
                .is_none_or(|old| !old.ptr_eq(&Arc::downgrade(channel)))
        {
            *self = Self {
                epoch: epoch.into(),
                pin: pin.into(),
                channel: Some(Arc::downgrade(channel)),
                ..Self::default()
            };
        }
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        Ok(())
    }
    pub(super) fn local_ready(&mut self, epoch: &str, batch: &[u8]) -> Result<bool> {
        if self.epoch != epoch || self.channel.is_some() {
            *self = Self {
                epoch: epoch.into(),
                ..Self::default()
            };
        }
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        Ok(self.stage(batch))
    }
    pub(crate) fn verify_local(
        queue: &Mutex<Self>,
        root: &Root,
        epoch: &str,
        active: impl Fn() -> Result<()>,
    ) -> Result<bool> {
        let batch = {
            let mut jobs = queue.lock().unwrap();
            if jobs.epoch != epoch || jobs.channel.is_some() {
                *jobs = Self::default();
                return Ok(false);
            }
            jobs.upload.clone()
        };
        let Some(raw) = batch else { return Ok(false) };
        let verify = || -> Result<()> {
            let batch: Batch = serde_json::from_slice(&raw)?;
            require(batch.epoch == epoch, CONFLICT)?;
            for blob in batch
                .units
                .iter()
                .flat_map(|unit| &unit.changes)
                .flat_map(|change| &change.blobs)
            {
                active()?;
                root.sync_object(blob)?;
            }
            active()
        };
        let result = verify();
        let mut jobs = queue.lock().unwrap();
        if jobs
            .upload
            .as_ref()
            .is_some_and(|job| Arc::ptr_eq(job, &raw))
        {
            jobs.upload = None;
            match result {
                Ok(()) => jobs.prepared = Some(digest(raw.as_slice())),
                Err(error) => jobs.failure = Some(error),
            }
        }
        result.map(|_| jobs.pending())
    }
    fn stage(&mut self, batch: &[u8]) -> bool {
        if self
            .prepared
            .as_ref()
            .is_some_and(|ready| *ready == digest(batch))
        {
            self.prepared.take();
            return true;
        }
        if self.upload.as_deref().is_none_or(|queued| queued != batch) {
            self.upload = Some(Arc::new(batch.to_vec()));
        }
        false
    }
}

pub struct HubClient {
    pub(crate) channel: Option<Arc<Channel>>,
    pub server_key: String,
    pub address: String,
    pub remote_address: String,
}
impl HubClient {
    pub(crate) fn reachability(&self, packet: &[u8]) -> Result<Vec<u8>> {
        let (status, reply) =
            self.send(&self.address, "/api/sync/reachability", "", Some(packet))?;
        require(status == 200 && reply.len() <= 4096, DOWN)?;
        Ok(reply)
    }
    pub(crate) fn transfer(&self) -> impl FnMut(&[u8], bool) -> Result<Vec<u8>> + '_ {
        let mut socket = None;
        move |packet, renewed| {
            let target = "/api/sync/transfer";
            let origin = hub_origin(&self.address)?;
            let mut keep = true;
            let mut stream = match socket.take() {
                Some(stream) if !renewed => stream,
                _ => self.connect(&origin, target)?,
            };
            let (status, reply) =
                Self::exchange_stream(&mut *stream, &origin, target, "", Some(packet), &mut keep)?;
            require(status != 426, VERSION)?;
            require(status == 200 && reply.len() < 16384, CONFLICT)?;
            if keep {
                socket = Some(stream);
            }
            Ok(reply)
        }
    }
    pub(crate) fn header(&mut self, challenge: &[u8]) -> Result<Vec<u8>> {
        let send = |address| self.send(address, "/api/sync/header", "", Some(challenge));
        let (status, packet) = match send(&self.address) {
            Err(DOWN) if !self.remote_address.is_empty() => {
                let response = send(&self.remote_address)?;
                std::mem::swap(&mut self.address, &mut self.remote_address);
                response
            }
            result => result?,
        };
        require(status != 426, VERSION)?;
        require(
            status == 200 && packet.len() < 16384,
            Error("hub_lease_expired"),
        )?;
        Ok(packet)
    }
    pub fn request(&self, target: &str, bearer: &str, body: Option<&[u8]>) -> Result<Value> {
        parse(&self.exchange(target, bearer, body)?)
    }
    fn exchange(&self, target: &str, bearer: &str, body: Option<&[u8]>) -> Result<Vec<u8>> {
        let (status, bytes) = self.response(target, bearer, body)?;
        Self::decode_response(status, bytes)
    }
    fn decode_response(status: u16, bytes: Vec<u8>) -> Result<Vec<u8>> {
        match status {
            200 | 201 | 204 | 410 => Ok(bytes),
            426 => Err(VERSION),
            409 if parse(&bytes).is_ok_and(|v| v["error"] == "cold_changed") => {
                Err(Error("cold_changed"))
            }
            409 => Err(CONFLICT),
            403 if parse(&bytes).is_ok_and(|v| v["error"] == "device_retired") => {
                Err(Error("device_retired"))
            }
            401 | 403 => Err(DENY),
            423 => Err(Error("sync_switch_pending")),
            400 => Err(INVALID),
            404 => Err(Error("not_found")),
            413 => Err(LIMIT),
            _ => Err(Error("unexpected_response")),
        }
    }
    pub(in crate::workspace) fn handshake(
        &self,
        root: &Root,
        probe: &Value,
        bound: bool,
        current: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        let (status, bytes) = self.response("/api/sync/handshake", "", Some(&encode(probe)?))?;
        current()?;
        let response = parse(&bytes)?;
        let epoch = text(probe, "epoch");
        if status == 403 && response["error"] == "device_retired" {
            if bound && !response["details"].is_null() {
                root.accept_seal_checked(
                    epoch,
                    &self.server_key,
                    &response["details"],
                    &probe["position"],
                    true,
                    &current,
                )?;
            }
            return Err(Error("device_retired"));
        }
        match status {
            200 => {}
            409 => return Err(CONFLICT),
            423 => return Err(Error("sync_switch_pending")),
            426 => return Err(VERSION),
            _ => return Err(DENY),
        }
        require(
            response["protocol"] == 2
                && response["requiredFeatures"]
                    == json!([SPARSE_FORMAT, STREAM_FORMAT, LIST_FORMAT])
                && response["spaceId"] == probe["spaceId"]
                && (epoch.is_empty() || response["epoch"] == epoch)
                && !text(&response, "lease").is_empty(),
            DENY,
        )?;
        if bound {
            root.accept_seal_checked(
                epoch,
                &self.server_key,
                &response["maintenance"],
                &probe["position"],
                false,
                &current,
            )?;
        }
        Ok(response)
    }
    fn response(&self, target: &str, bearer: &str, body: Option<&[u8]>) -> Result<(u16, Vec<u8>)> {
        require(
            hash_valid(&self.server_key)
                && target.starts_with("/api/sync/")
                && target
                    .bytes()
                    .chain(bearer.bytes())
                    .all(|b| b.is_ascii_graphic()),
            INVALID,
        )?;
        if let Some(channel) = &self.channel {
            let request = channel.request(target, bearer, body)?;
            let send = |address| self.send(address, "/api/sync/sealed", "", Some(&request));
            let (status, packet) = match send(&self.address) {
                Err(DOWN) if !self.remote_address.is_empty() => send(&self.remote_address),
                result => result,
            }?;
            let (code, reply) = channel
                .reply(&request, status, &packet)
                .inspect_err(|_| IDLE.set(None))?;
            if code >= 400 {
                IDLE.set(None);
            }
            return Ok((code, reply));
        }
        if !cfg!(test) {
            return Err(Error("sync_password_required"));
        }
        match self.send(&self.address, target, bearer, body) {
            Err(DOWN) if !self.remote_address.is_empty() => {
                self.send(&self.remote_address, target, bearer, body)
            }
            result => result,
        }
    }
    fn send(
        &self,
        address: &str,
        target: &str,
        bearer: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>)> {
        let u = hub_origin(address)?;
        let cached = IDLE.take().filter(|prior| {
            prior.address == address
                && prior.pin == self.server_key
                && prior.idle_since.elapsed() < Duration::from_secs(3)
                && self.channel.as_ref().is_some_and(|channel| {
                    prior.channel.ptr_eq(&Arc::downgrade(channel))
                        && channel.deadline > std::time::Instant::now()
                })
        });
        let mut stream = match cached {
            Some(prior) => prior.stream,
            None => self.connect(&u, target)?,
        };
        let mut keep = self.channel.is_some() && target == "/api/sync/sealed";
        let response = Self::exchange_stream(&mut *stream, &u, target, bearer, body, &mut keep)?;
        if let Some(channel) = &self.channel
            && keep
            && response.0 == 200
            && channel.deadline > std::time::Instant::now()
        {
            IDLE.set(Some(IdleConnection {
                stream,
                address: address.into(),
                pin: self.server_key.clone(),
                channel: Arc::downgrade(channel),
                idle_since: std::time::Instant::now(),
            }));
        }
        Ok(response)
    }
    fn connect(&self, u: &url::Url, target: &str) -> Result<Box<dyn Duplex>> {
        let host = u.host_str().ok_or(INVALID)?.trim_matches(['[', ']']);
        let port = u.port_or_known_default().ok_or(INVALID)?;
        let timeout = if target == CACHE {
            Duration::from_millis(850)
        } else {
            Duration::from_secs(4)
        };
        let socket = (host, port)
            .to_socket_addrs()
            .map_err(|_| DOWN)?
            .take(4)
            .find_map(|a| TcpStream::connect_timeout(&a, timeout).ok())
            .ok_or(DOWN)?;
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(timeout))?;
        socket.set_read_timeout(Some(Duration::from_secs(if target == CACHE {
            3
        } else if target == "/api/sync/transfer" {
            90
        } else {
            8
        })))?;
        if target == CACHE {
            let stream = CacheSocket {
                socket,
                deadline: std::time::Instant::now() + Duration::from_secs(30),
            };
            if u.scheme() == "http" {
                return Ok(Box::new(stream));
            }
            return Ok(Box::new(rustls::StreamOwned::new(
                self.pinned(host)?,
                stream,
            )));
        }
        if u.scheme() == "http" {
            return Ok(Box::new(socket));
        }
        Ok(Box::new(rustls::StreamOwned::new(
            self.pinned(host)?,
            socket,
        )))
    }
    fn pinned(&self, host: &str) -> Result<rustls::ClientConnection> {
        #[expect(deprecated)]
        let provider = Arc::new(crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|_| DOWN)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                fingerprint: self.server_key.clone(),
                exact_leaf: false,
                provider,
            }))
            .with_no_client_auth();
        rustls::ClientConnection::new(
            Arc::new(config),
            ServerName::try_from(host.to_owned()).map_err(|_| INVALID)?,
        )
        .map_err(|_| DOWN)
    }
    pub(super) fn cache_stream(&self) -> Result<(Box<dyn Duplex>, [u8; 32])> {
        let origin = hub_origin(&self.address)?;
        require(
            matches!(origin.host(),Some(url::Host::Ipv4(ip)) if ip.is_private() || cfg!(test) && ip.is_loopback()),
            INVALID,
        )?;
        let mut socket = self.connect(&origin, CACHE)?;
        let authority = &origin[url::Position::BeforeHost..url::Position::AfterPort];
        write!(
            socket,
            "POST {CACHE} HTTP/1.1\r\nHost: {authority}\r\nConnection: Upgrade\r\nUpgrade: reeflat-cache-v1\r\nContent-Length: 0\r\n\r\n"
        )?;
        socket.flush()?;
        let mut reader = BufReader::new((&mut socket).take(4096));
        let mut lines = reader.by_ref().lines();
        require(
            lines
                .next()
                .transpose()?
                .is_some_and(|line| line.starts_with("HTTP/1.1 101 ")),
            DOWN,
        )?;
        let mut upgrade = false;
        loop {
            let line = lines.next().ok_or(DOWN)??;
            if line.is_empty() {
                break;
            }
            upgrade |= line.eq_ignore_ascii_case("upgrade: reeflat-cache-v1");
        }
        require(upgrade && reader.buffer().is_empty(), DOWN)?;
        let mut connection = self.pinned(origin.host_str().ok_or(INVALID)?)?;
        while connection.is_handshaking() {
            connection.complete_io(&mut socket)?;
        }
        require(
            connection.protocol_version() == Some(rustls::ProtocolVersion::TLSv1_3),
            DOWN,
        )?;
        let channel = connection
            .export_keying_material([0; 32], b"EXPORTER-Channel-Binding", Some(&[]))
            .map_err(|_| DOWN)?;
        Ok((
            Box::new(rustls::StreamOwned::new(connection, socket)),
            channel,
        ))
    }
    fn exchange_stream(
        stream: &mut dyn Duplex,
        u: &url::Url,
        target: &str,
        bearer: &str,
        body: Option<&[u8]>,
        keep: &mut bool,
    ) -> Result<(u16, Vec<u8>)> {
        let object = blob_path(target);
        let sealed = matches!(target, "/api/sync/sealed" | "/api/sync/transfer");
        let maximum = if sealed {
            WIRE_LIMIT
        } else if object {
            MAX_OBJECT
        } else {
            MAX_PULL
        };
        let method = if object && body.is_some() {
            "PUT"
        } else if body.is_some() {
            "POST"
        } else {
            "GET"
        };
        let body = body.unwrap_or_default();
        require(
            body.len()
                <= if sealed {
                    maximum
                } else if object || target.ends_with("/object-window") {
                    WIRE_LIMIT
                } else {
                    ENVELOPE
                },
            LIMIT,
        )?;
        let origin = &u[url::Position::BeforeHost..url::Position::AfterPort];
        let auth = if bearer.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {bearer}\r\n")
        };
        let media = if object || sealed {
            "application/octet-stream"
        } else if target.ends_with("push-window") {
            PUSH_MEDIA
        } else {
            "application/json"
        };
        let connection = if *keep { "keep-alive" } else { "close" };
        write!(stream,"{method} {target} HTTP/1.1\r\nHost: {origin}\r\n{auth}Content-Length: {}\r\nContent-Type: {media}\r\nConnection: {connection}\r\n\r\n",body.len()).map_err(|_|DOWN)?;
        stream.write_all(body).map_err(|_| DOWN)?;
        stream.flush().map_err(|_| DOWN)?;
        let mut reader = BufReader::new(Read::take(stream, (maximum + 32768) as u64));
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|_| DOWN)?;
        *keep &= line.starts_with("HTTP/1.1 ");
        let status = line
            .split_ascii_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or(DOWN)?;
        let mut length = None;
        let mut chunked = false;
        let mut total = 0;
        loop {
            line.clear();
            let n = reader.read_line(&mut line).map_err(|_| DOWN)?;
            require(n > 0, DOWN)?;
            total += n;
            require(total <= 16384, LIMIT)?;
            if line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("connection")
                    && !v.trim().eq_ignore_ascii_case("keep-alive")
                {
                    *keep = false;
                }
                if k.eq_ignore_ascii_case("content-length") {
                    require(length.is_none(), INVALID)?;
                    length = Some(v.trim().parse::<usize>().map_err(|_| INVALID)?)
                }
                if k.eq_ignore_ascii_case("transfer-encoding") {
                    chunked = v.trim().eq_ignore_ascii_case("chunked")
                }
            }
        }
        require(!chunked || length.is_none(), INVALID)?;
        if method == "PUT" && matches!(status, 201 | 204) {
            return Ok((status, vec![]));
        }
        let mut bytes = vec![];
        if chunked {
            *keep = false;
            loop {
                line.clear();
                require(reader.read_line(&mut line).map_err(|_| DOWN)? > 0, DOWN)?;
                let n = usize::from_str_radix(line.trim(), 16).map_err(|_| INVALID)?;
                if n == 0 {
                    break;
                }
                require(n <= maximum - bytes.len(), LIMIT)?;
                let start = bytes.len();
                bytes.resize(start + n, 0);
                reader.read_exact(&mut bytes[start..]).map_err(|_| DOWN)?;
                let mut end = [0; 2];
                reader.read_exact(&mut end).map_err(|_| DOWN)?;
                require(&end == b"\r\n", INVALID)?
            }
        } else {
            let n = length.ok_or(INVALID)?;
            require(n <= maximum, LIMIT)?;
            bytes.resize(n, 0);
            reader.read_exact(&mut bytes).map_err(|_| DOWN)?
        }
        *keep &= reader.buffer().is_empty();
        Ok((status, bytes))
    }
}
impl HubClient {
    fn install_baseline(
        &self,
        root: &Root,
        epoch: &str,
        welcome: &Value,
        active: &impl Fn() -> Result<()>,
    ) -> Result<()> {
        let bearer = text(welcome, "lease");
        let mut retried = false;
        let response = loop {
            active()?;
            match self.request("/api/sync/cold-v2", bearer, None) {
                Ok(state) if state["preparing"] == true => {
                    std::thread::sleep(Duration::from_millis(350))
                }
                Err(DOWN) if !retried => retried = true,
                result => break result?,
            }
        };
        let cut: ColdCut = serde_json::from_value(response["cut"].clone())?;
        let blob: Blob = serde_json::from_value(response["blob"].clone())?;
        let key = decode(text(welcome, "hubSigningKey"))?;
        let member = text(&welcome["maintenance"], "memberGeneration");
        let hub = text(welcome, "hubDevice");
        let generation = root.generation();
        cut.check(
            &generation.space_id,
            &generation.device_id,
            epoch,
            hub,
            member,
            &key,
        )?;
        let id = cut.id()?;
        let download_id = digest(encode(&(
            &id,
            self.channel
                .as_ref()
                .map(|channel| channel.binding())
                .transpose()?,
        ))?);
        let mut position = root.receive_part(&download_id, &blob, None)?;
        while position < blob.bytes.0 as u64 {
            active()?;
            let bytes = self.exchange(
                &format!("/api/sync/cold-v2?cut={id}&offset={position}"),
                bearer,
                None,
            )?;
            active()?;
            let next = root.receive_part(&download_id, &blob, Some((position, &bytes)))?;
            require(next > position, MISSING)?;
            position = next;
        }
        active()?;
        let base = root.inner.lock().unwrap().path.clone();
        let capacity = snapshots::available(&base)?.1.saturating_sub(64 << 20);
        let approve = || {
            active()?;
            self.request("/api/sync/capabilities", bearer, None)?;
            active()?;
            Ok(std::time::Instant::now())
        };
        root.install_stream(
            &cut,
            Anchor {
                epoch,
                hub,
                generation: member,
                key: &key,
            },
            root.sync_object(&blob)?,
            capacity,
            Some(&|blob| self.retrieve(root, epoch, bearer, blob, active)),
            Some(WriteApproval {
                remote: &approve,
                current: active,
                order: None,
            }),
        )?;
        Ok(())
    }
    fn retrieve(
        &self,
        root: &Root,
        epoch: &str,
        bearer: &str,
        blob: &Blob,
        active: &impl Fn() -> Result<()>,
    ) -> Result<()> {
        self.fetch_windows(root, epoch, bearer, blob, active, usize::MAX)
    }
    fn fetch_windows(
        &self,
        root: &Root,
        epoch: &str,
        bearer: &str,
        blob: &Blob,
        active: &impl Fn() -> Result<()>,
        mut budget: usize,
    ) -> Result<()> {
        let mut offset = root.receive_part(epoch, blob, None)?;
        while offset < blob.bytes.0 as u64 && budget > 0 {
            budget -= 1;
            active()?;
            let request = ObjectWindow {
                epoch: epoch.into(),
                blob: blob.clone(),
                download: true,
                offset: Some(Sequence(offset as i64)),
            };
            let bytes = self.exchange(
                "/api/sync/object-window",
                bearer,
                Some(&request.encode(&[])?),
            )?;
            active()?;
            let next = root.receive_part(epoch, blob, Some((offset, &bytes)))?;
            require(next > offset, INTEGRITY)?;
            offset = next;
        }
        Ok(())
    }

    fn preupload(
        &self,
        root: &Root,
        epoch: &str,
        bearer: &str,
        pending: &[Vec<u8>],
        active: &impl Fn() -> Result<()>,
        budget: usize,
    ) -> Result<bool> {
        let mut unique = BTreeMap::new();
        for raw in pending {
            let batch: Batch = serde_json::from_slice(raw)?;
            for blob in batch
                .units
                .into_iter()
                .flat_map(|unit| unit.changes)
                .flat_map(|change| change.blobs)
            {
                require(
                    unique
                        .insert(blob.sha256.clone(), blob.clone())
                        .is_none_or(|prior| prior == blob),
                    INTEGRITY,
                )?;
            }
        }
        let objects = unique.into_values().collect::<Vec<_>>();
        let mut sent = 0;
        for page in objects.chunks(64) {
            active()?;
            let query = encode(&json!({"epoch":epoch,"blobs":page}))?;
            let missing = self.request("/api/sync/blobs/missing", bearer, Some(&query))?;
            let blobs: Vec<Blob> = serde_json::from_value(missing["missing"].clone())?;
            require(
                blobs.len() <= page.len() && blobs.iter().all(|b| page.contains(b)),
                DENY,
            )?;
            let mut pack = Vec::new();
            let flush = |blocks: &mut Vec<Vec<u8>>| -> Result<()> {
                if blocks.is_empty() {
                    return Ok(());
                }
                active()?;
                let wire = window(&blocks.iter().map(Vec::as_slice).collect::<Vec<_>>())?;
                self.exchange("/api/sync/blob-window", bearer, Some(&wire))?;
                blocks.clear();
                Ok(())
            };
            let mut packed = 0;
            for blob in blobs {
                active()?;
                let mut source = root.sync_object(&blob)?;
                let total = blob.bytes.0 as u64;
                if total <= 65536 {
                    if packed + total + 68 > WINDOW_BYTES as u64 {
                        flush(&mut pack)?;
                        packed = 0;
                    }
                    let mut item = Vec::with_capacity(total as usize + 64);
                    item.extend_from_slice(blob.sha256.as_bytes());
                    item.extend(read_part(&mut source, total, 0)?);
                    packed += total + 68;
                    pack.push(item);
                    continue;
                }
                let mut request = ObjectWindow {
                    epoch: epoch.into(),
                    blob,
                    download: false,
                    offset: None,
                };
                let mut send = |offset, bytes: &[u8]| -> Result<u64> {
                    active()?;
                    request.offset = offset;
                    let reply = self.exchange(
                        "/api/sync/object-window",
                        bearer,
                        Some(&request.encode(bytes)?),
                    )?;
                    let next = serde_json::from_slice::<Sequence>(&reply)?.0 as u64;
                    part_size(total, next)?;
                    Ok(next)
                };
                let mut offset = send(None, &[])?;
                while offset < total {
                    if sent >= budget {
                        return Ok(false);
                    }
                    let bytes = read_part(&mut source, total, offset)?;
                    let next = send(Some(Sequence(offset as i64)), &bytes)?;
                    require(
                        next == offset.checked_add(bytes.len() as u64).ok_or(LIMIT)?,
                        INTEGRITY,
                    )?;
                    offset = next;
                    sent += 1;
                }
            }
            flush(&mut pack)?;
        }
        Ok(true)
    }

    pub(in crate::workspace) fn transfer_windows(
        &self,
        root: &Root,
        epoch: &str,
        welcome: &Value,
        queue: &Mutex<WindowQueue>,
        active: &impl Fn() -> Result<()>,
    ) -> Result<bool> {
        let (upload, download) = {
            let jobs = queue.lock().unwrap();
            if jobs.epoch != epoch
                || jobs.pin != self.server_key
                || jobs.failure.is_some()
                || jobs
                    .channel
                    .as_ref()
                    .zip(self.channel.as_ref())
                    .is_none_or(|(old, current)| !old.ptr_eq(&Arc::downgrade(current)))
            {
                return Ok(false);
            }
            (jobs.upload.clone(), jobs.download.clone())
        };
        let bearer = text(welcome, "lease");
        let result = (|| -> Result<()> {
            if let Some(batch) = &upload
                && self.preupload(
                    root,
                    epoch,
                    bearer,
                    std::slice::from_ref(batch.as_ref()),
                    active,
                    4,
                )?
            {
                let mut jobs = queue.lock().unwrap();
                if jobs
                    .upload
                    .as_ref()
                    .is_some_and(|item| Arc::ptr_eq(item, batch))
                {
                    jobs.upload = None;
                    jobs.prepared = Some(digest(batch.as_slice()));
                }
            }
            if let Some(blob) = &download {
                self.fetch_windows(root, epoch, bearer, blob, active, 4)?;
                if root.sync_object(blob).is_ok() {
                    let mut jobs = queue.lock().unwrap();
                    if jobs.download.as_ref() == Some(blob) {
                        jobs.download = None;
                    }
                }
            }
            Ok(())
        })();
        let still_active = result.is_ok() || active().is_ok();
        let mut jobs = queue.lock().unwrap();
        if let Err(error) = result {
            if jobs.epoch == epoch && jobs.pin == self.server_key && still_active {
                jobs.failure = Some(error);
            }
            return Err(error);
        }
        Ok(jobs.pending())
    }
    pub(in crate::workspace) fn replicate(
        &self,
        root: &Root,
        welcome: &Value,
        epoch: &str,
        pull_only: bool,
        queue: Option<&Mutex<WindowQueue>>,
        current: impl Fn() -> bool,
    ) -> Result<()> {
        let bearer = text(welcome, "lease");
        require(
            !bearer.is_empty()
                && welcome["epoch"] == epoch
                && welcome["spaceId"] == root.generation().space_id,
            DENY,
        )?;
        let active = || {
            require(current(), DENY)?;
            require(
                !renewal_due(welcome, reeflat_contract::now_ms() as i64)?
                    && self.channel.as_ref().is_none_or(|c| {
                        c.deadline > std::time::Instant::now() + Duration::from_millis(750)
                    }),
                Error("sync_lease_refresh"),
            )
        };
        active()?;
        if let Some(queue) = queue {
            queue.lock().unwrap().select(
                epoch,
                &self.server_key,
                self.channel.as_ref().ok_or(DENY)?,
            )?;
        }
        let pushing = welcome["maintenance"]["stage"] == "active";
        require(pushing || welcome["maintenance"]["stage"] == "sealed", DENY)?;
        let latest: Sequence = serde_json::from_value(welcome["latestSeq"].clone())?;
        if !pull_only
            && self.channel.is_some()
            && pushing
            && (welcome["baselineRequired"] == true || latest.0 > 0)
            && root.watermark(epoch)?.2 == 0
        {
            let empty = {
                let stores = root.inner.lock().unwrap();
                stores.check()?;
                !stores.db[1].prepare("SELECT 1 FROM sync_outbox UNION ALL SELECT 1 FROM sync_entity_clock UNION ALL SELECT 1 FROM hub_sync_log UNION ALL SELECT 1 FROM managed_files UNION ALL SELECT 1 FROM sparse_records UNION ALL SELECT 1 FROM workspace_panels LIMIT 1")?.exists([])?
            };
            if empty {
                self.install_baseline(root, epoch, welcome, &active)?;
            }
        }
        let download = |blob: &Blob| self.retrieve(root, epoch, bearer, blob, &active);
        let mut behind = false;
        if pushing && !pull_only {
            root.reconcile_pending(epoch, |query| {
                active()?;
                self.request("/api/sync/receipt", bearer, Some(&encode(query)?))
            })?;
            let send = |window: &[u8]| {
                active()?;
                let target = "/api/sync/push-window";
                let release;
                let packet = if let Some(channel) = &self.channel {
                    let challenge = channel.release_message(target, bearer, window)?;
                    let signature = root.signing_identity()?.sign(&challenge).to_bytes();
                    release = [signature.as_slice(), window].concat();
                    release.as_slice()
                } else {
                    window
                };
                let reply = self.request(target, bearer, Some(packet))?;
                active()?;
                Ok(reply)
            };
            let ((small, large), history_pending) = root.dispatch_queues(epoch)?;
            let companion = if welcome["inlineFile"] == 1
                && let [raw] = small.as_slice()
                && raw.len() <= 65536
            {
                let batch: Batch = serde_json::from_slice(raw)?;
                inline_bytes(root, &batch.units, raw.len() + 5)?
            } else {
                None
            };
            if let Some(content) = companion {
                root.push_prepared(epoch, small, |window| {
                    send(&attach_inline(window, &content)?)
                })?;
            } else if !small.is_empty()
                && self.preupload(root, epoch, bearer, &small, &active, usize::MAX)?
            {
                root.push_prepared(epoch, small, send)?;
            }
            if let Some(batch) = large {
                let ready = match queue {
                    Some(jobs) => jobs.lock().unwrap().stage(&batch),
                    None => self.preupload(
                        root,
                        epoch,
                        bearer,
                        std::slice::from_ref(&batch),
                        &active,
                        4,
                    )?,
                };
                if ready {
                    root.push_prepared(epoch, vec![batch], send)?;
                }
            }
            behind = history_pending;
        }

        let mut authors = BTreeMap::new();
        loop {
            active()?;
            if let Some(blob) = root.next_gap(epoch)? {
                if let Some(jobs) = queue {
                    jobs.lock().unwrap().download = Some(blob);
                } else {
                    self.fetch_windows(
                        root,
                        epoch,
                        bearer,
                        &blob,
                        &active,
                        if pull_only { usize::MAX } else { 1 },
                    )?;
                }
            }
            let after = root.fetch_after(epoch)?;
            let inline = if welcome["inlineFile"] == 1 {
                "&inline=1"
            } else {
                ""
            };
            let packet = self.exchange(
                &format!("/api/sync/pull?afterSeq={after}&limit=32{inline}"),
                bearer,
                None,
            )?;
            let (message, content) = split_inline(&packet)?;
            let page = parse(message)?;
            let entries = page["entries"].as_array().ok_or(MISSING)?;
            require(page["epoch"] == epoch, MISSING)?;
            if content.is_some() {
                require(
                    !inline.is_empty()
                        && entries.len() == 1
                        && entries[0]["units"].as_array().is_some_and(|v| v.len() == 1),
                    INVALID,
                )?;
            }
            for entry in entries {
                let writer = text(entry, "writerId");
                for item in entry["units"].as_array().ok_or(INVALID)? {
                    let unit: Unit = serde_json::from_value(item["original"].clone())?;
                    let key = decode(&unit.transaction.public_key)?;
                    require(
                        unit.transaction.writer_id == writer
                            && authors.get(writer).is_none_or(|v| v == &key),
                        DENY,
                    )?;
                    unit.verify(text(welcome, "spaceId"), epoch, &key)?;
                    authors.insert(writer.to_owned(), key);
                    if let Some(bytes) = content {
                        active()?;
                        install_inline(root, std::slice::from_ref(&unit), bytes)?;
                    }
                    for blob in unit.changes.iter().flat_map(|c| &c.blobs) {
                        if (pull_only || blob.bytes.0 <= WINDOW_BYTES as i64)
                            && root.sync_object(blob).is_err()
                        {
                            download(blob)?;
                        }
                    }
                }
            }
            active()?;
            if !page["entries"].as_array().ok_or(INVALID)?.is_empty()
                || root.watermark(epoch)?.2 < after
            {
                root.receive_window_checked(epoch, &page, &authors, &active)?;
            }
            require(!behind, Error("local_history_pending"))?;
            if page["hasMore"] != true {
                if pull_only {
                    if root.next_gap(epoch)?.is_some() {
                        continue;
                    }
                    let missing = root.inner.lock().unwrap().missing_history(epoch)?;
                    for blob in &missing {
                        download(blob)?;
                    }
                }
                return require(pushing, Error("sync_switch_pending"));
            }
            require(root.fetch_after(epoch)? > after, MISSING)?;
        }
    }
}
#[test]
fn blob_query_and_http_errors() {
    assert!(service_origin("http://10.1.2.3:8787").is_ok());
    assert!(service_origin("http://127.0.0.1").is_ok());
    assert!(service_origin("http://example.org").is_err());
    assert!(service_origin("http://8.8.8.8").is_err());
    assert!(service_origin("http://user@10.1.2.3").is_err());
    assert!(!blob_path("/api/sync/blobs/missing"));
    assert!(!blob_path("/api/sync/blobs/bad"));
    assert!(blob_path(&format!("/api/sync/blobs/{}", digest(b"object"))));
    for (status, error) in [
        (400, INVALID),
        (404, Error("not_found")),
        (409, CONFLICT),
        (413, LIMIT),
        (503, Error("unexpected_response")),
    ] {
        assert_eq!(HubClient::decode_response(status, vec![]), Err(error));
    }
}
