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
struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let parsed = webpki::EndEntityCert::try_from(cert).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        if digest(parsed.subject_public_key_info().as_ref()) != self.fingerprint {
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
pub(super) fn missing_query(epoch: &str, blob: &Blob) -> Result<Vec<u8>> {
    encode(&json!({"epoch":epoch,"blobs":[blob]}))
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
    pub(crate) fn transfer(&self, packet: &[u8]) -> Result<Vec<u8>> {
        let (status, reply) = self.send(&self.address, "/api/sync/transfer", "", Some(packet))?;
        require(status == 200 && reply.len() < 16384, CONFLICT)?;
        Ok(reply)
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
    ) -> Result<Value> {
        let (status, bytes) = self.response("/api/sync/handshake", "", Some(&encode(probe)?))?;
        let response = parse(&bytes)?;
        let epoch = text(probe, "epoch");
        if status == 403 && response["error"] == "device_retired" {
            if bound && !response["details"].is_null() {
                root.accept_seal(
                    epoch,
                    &self.server_key,
                    &response["details"],
                    &probe["position"],
                    true,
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
                && response["requiredFeatures"] == json!([SPARSE_FORMAT])
                && response["spaceId"] == probe["spaceId"]
                && (epoch.is_empty() || response["epoch"] == epoch)
                && !text(&response, "lease").is_empty(),
            DENY,
        )?;
        if bound {
            root.accept_seal(
                epoch,
                &self.server_key,
                &response["maintenance"],
                &probe["position"],
                false,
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
            require(status == 200, Error("hub_lease_expired"))?;
            let (code, reply) = channel.reply(&request, &packet)?;
            if code == 403 && parse(&reply).is_ok_and(|v| v["error"] == "device_revoked") {
                return Err(Error("device_revoked"));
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
        let host = u.host_str().ok_or(INVALID)?.trim_matches(['[', ']']);
        let port = u.port_or_known_default().ok_or(INVALID)?;
        let timeout = Duration::from_secs(4);
        let socket = (host, port)
            .to_socket_addrs()
            .map_err(|_| DOWN)?
            .take(4)
            .find_map(|a| TcpStream::connect_timeout(&a, timeout).ok())
            .ok_or(DOWN)?;
        socket.set_write_timeout(Some(timeout))?;
        socket.set_read_timeout(Some(Duration::from_secs(
            if target == "/api/sync/transfer" {
                90
            } else {
                8
            },
        )))?;
        if u.scheme() == "http" {
            return Self::exchange_stream(socket, &u, target, bearer, body);
        }
        #[expect(deprecated)]
        let provider = Arc::new(crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|_| DOWN)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                fingerprint: self.server_key.clone(),
                provider,
            }))
            .with_no_client_auth();
        let connection = rustls::ClientConnection::new(
            Arc::new(config),
            ServerName::try_from(host.to_owned()).map_err(|_| INVALID)?,
        )
        .map_err(|_| DOWN)?;
        Self::exchange_stream(
            rustls::StreamOwned::new(connection, socket),
            &u,
            target,
            bearer,
            body,
        )
    }
    fn exchange_stream(
        mut stream: impl std::io::Read + Write,
        u: &url::Url,
        target: &str,
        bearer: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>)> {
        let object = blob_path(target);
        let sealed = matches!(target, "/api/sync/sealed" | "/api/sync/transfer");
        let maximum = if sealed {
            MAX_OBJECT + 65536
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
                } else if object {
                    MAX_OBJECT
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
        write!(stream,"{method} {target} HTTP/1.1\r\nHost: {origin}\r\n{auth}Content-Length: {}\r\nContent-Type: {media}\r\nConnection: close\r\n\r\n",body.len()).map_err(|_|DOWN)?;
        stream.write_all(body).map_err(|_| DOWN)?;
        stream.flush().map_err(|_| DOWN)?;
        let mut reader = BufReader::new(stream.take((maximum + 32768) as u64));
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|_| DOWN)?;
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
            let n = reader.read_line(&mut line)?;
            total += n;
            require(n > 0 && total <= 16384, LIMIT)?;
            if line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    length = Some(v.trim().parse::<usize>().map_err(|_| INVALID)?)
                }
                if k.eq_ignore_ascii_case("transfer-encoding") {
                    chunked = v.trim().eq_ignore_ascii_case("chunked")
                }
            }
        }
        if method == "PUT" && matches!(status, 201 | 204) {
            return Ok((status, vec![]));
        }
        let mut bytes = vec![];
        if chunked {
            loop {
                line.clear();
                reader.read_line(&mut line)?;
                let n = usize::from_str_radix(line.trim(), 16).map_err(|_| INVALID)?;
                if n == 0 {
                    break;
                }
                require(n <= maximum - bytes.len(), LIMIT)?;
                let start = bytes.len();
                bytes.resize(start + n, 0);
                reader.read_exact(&mut bytes[start..])?;
                let mut end = [0; 2];
                reader.read_exact(&mut end)?;
                require(&end == b"\r\n", INVALID)?
            }
        } else {
            let n = length.ok_or(INVALID)?;
            require(n <= maximum, LIMIT)?;
            bytes.resize(n, 0);
            reader.read_exact(&mut bytes)?
        }
        Ok((status, bytes))
    }
}
impl HubClient {
    pub(in crate::workspace) fn replicate(
        &self,
        root: &Root,
        welcome: &Value,
        epoch: &str,
        pull_only: bool,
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
            require(
                current() && !renewal_due(welcome, reeflat_contract::now_ms() as i64)?,
                DENY,
            )
        };
        active()?;
        let pushing = welcome["maintenance"]["stage"] == "active";
        require(pushing || welcome["maintenance"]["stage"] == "sealed", DENY)?;
        let download = |blob: &Blob| -> Result<()> {
            active()?;
            let bytes = self.exchange(&format!("/api/sync/blobs/{}", blob.sha256), bearer, None)?;
            active()?;
            root.store_sync_object(blob, bytes.as_slice())
        };
        if pull_only {
            let missing = root.inner.lock().unwrap().missing_history(epoch)?;
            for blob in &missing {
                download(blob)?;
            }
        }
        if pushing && !pull_only {
            root.reconcile_pending(epoch, |query| {
                active()?;
                self.request("/api/sync/receipt", bearer, Some(&encode(query)?))
            })?;
            root.push_pending(epoch, |window| {
                for raw in frames(window)? {
                    let batch: Batch = serde_json::from_slice(raw)?;
                    for blob in batch
                        .units
                        .iter()
                        .flat_map(|u| &u.changes)
                        .flat_map(|c| &c.blobs)
                    {
                        active()?;
                        let check = self.request(
                            "/api/sync/blobs/missing",
                            bearer,
                            Some(&missing_query(epoch, blob)?),
                        )?;
                        if !check["missing"].as_array().ok_or(INVALID)?.is_empty() {
                            let mut bytes = Vec::new();
                            root.sync_object(blob)?
                                .take(MAX_OBJECT as u64 + 1)
                                .read_to_end(&mut bytes)?;
                            active()?;
                            self.exchange(
                                &format!("/api/sync/blobs/{}", blob.sha256),
                                bearer,
                                Some(&bytes),
                            )?;
                        }
                    }
                }
                active()?;
                let reply = self.request("/api/sync/push-window", bearer, Some(window))?;
                active()?;
                Ok(reply)
            })?;
        }
        let mut authors = BTreeMap::new();
        loop {
            active()?;
            let after = root.watermark(epoch)?.2;
            let page = self.request(
                &format!("/api/sync/pull?afterSeq={after}&limit=32"),
                bearer,
                None,
            )?;
            require(page["epoch"] == epoch, MISSING)?;
            for entry in page["entries"].as_array().ok_or(MISSING)? {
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
                    for blob in unit.changes.iter().flat_map(|c| &c.blobs) {
                        if root.sync_object(blob).is_err() {
                            download(blob)?;
                        }
                    }
                }
            }
            active()?;
            let committed = root.apply_page(epoch, &page, &authors)?;
            if page["hasMore"] != true {
                return require(pushing, Error("sync_switch_pending"));
            }
            require(
                !committed.is_empty() && root.watermark(epoch)?.2 > after,
                MISSING,
            )?;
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
