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
    let u = url::Url::parse(address).map_err(|_| INVALID)?;
    require(
        address.len() <= 512
            && u.scheme() == "https"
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
pub struct HubClient {
    pub server_key: String,
    pub address: String,
    pub remote_address: String,
}
impl HubClient {
    pub fn request(&self, target: &str, bearer: &str, body: Option<&[u8]>) -> Result<Value> {
        require(
            hash_valid(&self.server_key)
                && target.starts_with("/api/sync/")
                && target
                    .bytes()
                    .chain(bearer.bytes())
                    .all(|b| b.is_ascii_graphic()),
            INVALID,
        )?;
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
    ) -> Result<Value> {
        let u = service_origin(address)?;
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
        socket.set_read_timeout(Some(Duration::from_secs(8)))?;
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
        let mut stream = rustls::StreamOwned::new(connection, socket);
        let method = if body.is_some() { "POST" } else { "GET" };
        let body = body.unwrap_or_default();
        require(body.len() <= ENVELOPE, LIMIT)?;
        let origin = &u[url::Position::BeforeHost..url::Position::AfterPort];
        let auth = if bearer.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {bearer}\r\n")
        };
        let media = if target.ends_with("push-window") {
            PUSH_MEDIA
        } else {
            "application/json"
        };
        write!(stream,"{method} {target} HTTP/1.1\r\nHost: {origin}\r\n{auth}Content-Length: {}\r\nContent-Type: {media}\r\nConnection: close\r\n\r\n",body.len()).map_err(|_|DOWN)?;
        stream.write_all(body).map_err(|_| DOWN)?;
        stream.flush().map_err(|_| DOWN)?;
        let mut reader = BufReader::new(stream.take((MAX_PULL + 32768) as u64));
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
        let mut bytes = vec![];
        if chunked {
            loop {
                line.clear();
                reader.read_line(&mut line)?;
                let n = usize::from_str_radix(line.trim(), 16).map_err(|_| INVALID)?;
                if n == 0 {
                    break;
                }
                require(n <= MAX_PULL - bytes.len(), LIMIT)?;
                let start = bytes.len();
                bytes.resize(start + n, 0);
                reader.read_exact(&mut bytes[start..])?;
                let mut end = [0; 2];
                reader.read_exact(&mut end)?;
                require(&end == b"\r\n", INVALID)?
            }
        } else {
            let n = length.ok_or(INVALID)?;
            require(n <= MAX_PULL, LIMIT)?;
            bytes.resize(n, 0);
            reader.read_exact(&mut bytes)?
        }
        match status {
            200 | 410 => parse(&bytes),
            426 => Err(VERSION),
            409 => Err(CONFLICT),
            401 | 403 => Err(DENY),
            _ => Err(DOWN),
        }
    }
}
