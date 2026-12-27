use super::*;
use http_body_util::{BodyExt, Full};
use hyper::{Request, body::Bytes};
use url::{Position, Url};
use zeroize::Zeroizing;

enum Auth {
    Aws(Box<S3>),
    Dav(Zeroizing<String>),
}
#[cfg(test)]
#[derive(Default)]
pub(super) struct Faults {
    pub wait: std::sync::atomic::AtomicUsize,
    pub lost: std::sync::atomic::AtomicBool,
    pub conflicts: std::sync::atomic::AtomicUsize,
    pub lost_delete: std::sync::atomic::AtomicBool,
}
pub struct Endpoint {
    #[cfg(test)]
    pub(super) faults: Faults,
    base: Url,
    prefix: String,
    auth: Auth,
    tls: rustls::ClientConfig,
    pub(super) settings: Zeroizing<Vec<u8>>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Grade {
    Strong,
    RecoveryOnly,
}
pub(super) struct Response {
    pub status: u16,
    pub tag: String,
    pub body: Vec<u8>,
}
fn safe(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 768
        && path.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && !p.contains(['\\', '%', '?', '#'])
                && !p.chars().any(char::is_control)
        })
}
fn strong(s: &str) -> bool {
    (3..=256).contains(&s.len())
        && s.starts_with('"')
        && s.ends_with('"')
        && s[1..s.len() - 1]
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"')
}
fn tls(base: &Url, pin: &str) -> Result<rustls::ClientConfig> {
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|_| BAD)?;
    let local = match base.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_unique_local() || ip.is_loopback(),
        _ => false,
    };
    let config = if pin.is_empty() {
        builder.with_root_certificates(rustls::RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ))
    } else {
        require(
            local && base.scheme() == "https" && hash_valid(pin),
            INVALID,
        )?;
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(client::Pinned {
                provider,
                fingerprint: pin.into(),
                exact_leaf: true,
            }))
    };
    Ok(config.with_no_client_auth())
}
impl Endpoint {
    pub fn new(location: &Value, credentials: &Value) -> Result<Self> {
        let raw = text(location, "endpoint");
        let mut base = Url::parse(raw).map_err(|_| INVALID)?;
        let path = raw.split_once("://").ok_or(INVALID)?.1;
        let authority = path.split('/').next().ok_or(INVALID)?;
        let sub = path
            .split_once('/')
            .map_or("", |v| v.1.trim_end_matches('/'));
        require(
            raw.len() <= 1024
                && !authority.contains('@')
                && !raw.contains(['\\', '?', '#'])
                && !raw.chars().any(char::is_control)
                && base.has_host()
                && (base.scheme() == "https"
                    || base.scheme() == "http"
                        && ["127.0.0.1", "[::1]"].iter().any(|address| {
                            authority == *address
                                || authority.strip_prefix(address).is_some_and(|s| {
                                    s.starts_with(':') && s[1..].parse::<u16>().is_ok()
                                })
                        }))
                && (sub.is_empty() || safe(sub)),
            INVALID,
        )?;
        let prefix = text(location, "prefix");
        require(safe(prefix), INVALID)?;
        let auth = match text(location, "kind") {
            "s3" => {
                let s3 = S3::new(location, credentials)?;
                base = s3.base.clone();
                Auth::Aws(Box::new(s3))
            }
            "webdav" => {
                let user = text(credentials, "username");
                let pass = text(credentials, "password");
                require(
                    !user.is_empty()
                        && !user.contains(':')
                        && !pass.is_empty()
                        && user.len() + pass.len() <= 2048
                        && !user.chars().chain(pass.chars()).any(char::is_control),
                    INVALID,
                )?;
                if !base.path().ends_with('/') {
                    base.set_path(&format!("{}/", base.path()));
                }
                Auth::Dav(Zeroizing::new(format!(
                    "Basic {}",
                    STANDARD.encode(Zeroizing::new(format!("{user}:{pass}")).as_bytes())
                )))
            }
            _ => return Err(INVALID),
        };
        let tls = tls(&base, text(location, "certificateSha256"))?;
        Ok(Self {
            #[cfg(test)]
            faults: Faults::default(),
            base,
            prefix: prefix.to_owned(),
            auth,
            tls,
            settings: Zeroizing::new(encode(&(location, credentials))?),
        })
    }
    fn path(&self, key: &str) -> Result<Url> {
        require(key.is_empty() || safe(key.trim_end_matches('/')), INVALID)?;
        let mut url = self.base.clone();
        url.set_path(&format!(
            "{}{}/{}",
            self.base.path(),
            transport::escape(&self.prefix, true),
            transport::escape(key, true)
        ));
        Ok(url)
    }
    fn send(
        &self,
        method: &str,
        url: Url,
        mut headers: BTreeMap<String, String>,
        body: &[u8],
        limit: usize,
    ) -> Result<Response> {
        require(body.len() <= MAX_PACKET, LIMIT)?;
        let mut request = Request::builder().method(method).uri(url.as_str());
        match &self.auth {
            Auth::Dav(auth) => {
                request = request.header("authorization", auth.as_str());
            }
            Auth::Aws(s3) => {
                headers.insert(
                    "host".into(),
                    url[Position::BeforeHost..Position::AfterPort].into(),
                );
                headers.insert(
                    "x-amz-date".into(),
                    utc()?[..19].replace(['-', ':'], "") + "Z",
                );
                headers.insert("x-amz-content-sha256".into(), digest(body));
                if !s3.token.is_empty() {
                    headers.insert("x-amz-security-token".into(), s3.token.clone());
                }
                request =
                    request.header("authorization", s3.authorization(method, &url, &headers)?);
            }
        }
        for (key, value) in headers {
            request = request.header(key, value);
        }
        let request = request
            .header("connection", "close")
            .header("content-length", body.len())
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(|_| INVALID)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let connector = hyper_rustls::HttpsConnectorBuilder::new()
                .with_tls_config(self.tls.clone())
                .https_or_http()
                .enable_http1()
                .build();
            let client =
                hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                    .retry_canceled_requests(false)
                    .build(connector);
            tokio::time::timeout(
                Duration::from_secs(if limit > 65536 || body.len() > 65536 {
                    30
                } else {
                    6
                }),
                async {
                    let response = client.request(request).await.map_err(|_| DOWN)?;
                    let status = response.status().as_u16();
                    let headers = response.headers();
                    require(
                        !(300..400).contains(&status)
                            && !headers.contains_key("content-encoding")
                            && headers.get_all("etag").iter().count() <= 1,
                        DENY,
                    )?;
                    let tag = headers
                        .get("etag")
                        .map(|v| v.to_str().unwrap_or_default().to_owned())
                        .unwrap_or_default();
                    let mut stream = response.into_body();
                    let mut body = Vec::new();
                    while let Some(frame) = stream.frame().await {
                        let bytes = frame.map_err(|_| DOWN)?.into_data().map_err(|_| INVALID)?;
                        require(bytes.len() <= limit - body.len(), LIMIT)?;
                        body.extend_from_slice(&bytes)
                    }
                    Ok(Response { status, tag, body })
                },
            )
            .await
            .map_err(|_| DOWN)?
        })
    }
    fn call(
        &self,
        method: &str,
        key: &str,
        tag: &str,
        body: &[u8],
        limit: usize,
    ) -> Result<Response> {
        let mut headers = BTreeMap::new();
        if tag == "*" {
            headers.insert("if-none-match".into(), "*".into());
        } else if !tag.is_empty() {
            require(strong(tag), WEAK)?;
            headers.insert("if-match".into(), tag.into());
        }
        require(method != "PUT" || !tag.is_empty(), DENY)?;
        self.send(method, self.path(key)?, headers, body, limit)
    }
    pub(super) fn get(&self, key: &str, limit: usize) -> Result<Option<Response>> {
        let response = self.call("GET", key, "", &[], limit)?;
        match response.status {
            200 => Ok(Some(response)),
            404 => Ok(None),
            401 | 403 => Err(Error("storage_access_denied")),
            _ => Err(DOWN),
        }
    }
    pub(super) fn put(&self, key: &str, tag: &str, body: &[u8]) -> Result<()> {
        #[cfg(test)]
        if key == HEAD {
            use std::sync::atomic::Ordering::SeqCst;
            if self
                .faults
                .wait
                .try_update(SeqCst, SeqCst, |v| v.checked_sub(1))
                .is_ok()
            {
                let start = Instant::now();
                while self.faults.wait.load(SeqCst) > 0 {
                    require(start.elapsed() < Duration::from_secs(12), DOWN)?;
                    std::thread::sleep(Duration::from_millis(2))
                }
            }
        }
        let status = self.call("PUT", key, tag, body, 65536)?.status;
        #[cfg(test)]
        if key == HEAD {
            use std::sync::atomic::Ordering::SeqCst;
            if status == 412 {
                self.faults.conflicts.fetch_add(1, SeqCst);
            }
            if self.faults.lost.swap(false, SeqCst) {
                require((200..300).contains(&status), BAD)?;
                return Err(DOWN);
            }
        }
        match status {
            200 | 201 | 204 => Ok(()),
            412 => Err(PRECONDITION),
            405 | 501 => Err(WEAK),
            401 | 403 => Err(Error("storage_access_denied")),
            _ => Err(DOWN),
        }
    }
}

fn xml(body: &[u8]) -> Result<roxmltree::Document<'_>> {
    let raw = std::str::from_utf8(body).map_err(|_| OLD)?;
    require(
        !raw.contains("<!DOCTYPE") && !raw.contains("<!ENTITY") && raw.len() <= 256 * 1024,
        LIMIT,
    )?;
    let doc = roxmltree::Document::parse_with_options(
        raw,
        roxmltree::ParsingOptions {
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .map_err(|_| OLD)?;
    require(
        doc.descendants()
            .all(|n| n.ancestors().take(25).count() < 25),
        LIMIT,
    )?;
    Ok(doc)
}
impl Endpoint {
    fn dav_list(&self, url: Url, depth: u8) -> Result<Option<Vec<String>>> {
        let request =
            br#"<D:propfind xmlns:D="DAV:"><D:prop><D:resourcetype/></D:prop></D:propfind>"#;
        let response = self.send(
            "PROPFIND",
            url.clone(),
            BTreeMap::from([
                ("depth".into(), depth.to_string()),
                ("content-type".into(), "application/xml".into()),
            ]),
            request,
            256 * 1024,
        )?;
        if response.status == 404 {
            return Ok(None);
        }
        require(response.status == 207, DOWN)?;
        let doc = xml(&response.body)?;
        let root = doc.root_element();
        require(root.has_tag_name(("DAV:", "multistatus")), OLD)?;
        let mut names = Vec::new();
        let mut seen = false;
        for node in root.children().filter(|v| v.is_element()) {
            require(node.has_tag_name(("DAV:", "response")), OLD)?;
            let mut hrefs = node.children().filter(|v| v.has_tag_name(("DAV:", "href")));
            let href = hrefs.next().and_then(|v| v.text()).ok_or(OLD)?;
            require(
                hrefs.next().is_none()
                    && !href.contains(['\\', '?', '#'])
                    && !href.to_lowercase().contains("%2f")
                    && !href.to_lowercase().contains("%2e")
                    && !href.split('/').any(|part| part == ".." || part == "."),
                OLD,
            )?;
            let target = url.join(href).map_err(|_| OLD)?;
            require(
                target.origin() == url.origin()
                    && target.username().is_empty()
                    && target.password().is_none(),
                OLD,
            )?;
            let mut valid = false;
            for prop in node
                .children()
                .filter(|v| v.has_tag_name(("DAV:", "propstat")))
            {
                let status = prop
                    .children()
                    .find(|v| v.has_tag_name(("DAV:", "status")))
                    .and_then(|v| v.text())
                    .ok_or(OLD)?;
                let mut fields = status.split_whitespace();
                require(
                    matches!(fields.next(), Some("HTTP/1.1" | "HTTP/1.0" | "HTTP/2"))
                        && fields.next() == Some("200")
                        && !valid,
                    OLD,
                )?;
                valid |= prop
                    .descendants()
                    .any(|v| v.has_tag_name(("DAV:", "resourcetype")));
            }
            require(valid, OLD)?;
            if target.path().trim_end_matches('/') == url.path().trim_end_matches('/') {
                require(
                    !seen
                        && node
                            .descendants()
                            .any(|v| v.has_tag_name(("DAV:", "collection"))),
                    OLD,
                )?;
                seen = true;
            } else {
                let name = target
                    .path()
                    .strip_prefix(url.path())
                    .ok_or(OLD)?
                    .trim_end_matches('/');
                require(depth == 1 && !name.contains('/') && safe(name), OLD)?;
                names.push(name.to_owned())
            }
        }
        require(seen, OLD)?;
        Ok(Some(names))
    }
    pub(super) fn empty(&self) -> Result<bool> {
        Ok(self.inventory(true)?.is_empty())
    }
    pub(super) fn inventory(&self, first: bool) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        if matches!(self.auth, Auth::Dav(_)) {
            for name in self.dav_list(self.path("")?, 1)?.unwrap_or_default() {
                require(names.insert(name), OLD)?;
            }
            return Ok(names);
        }
        let mut token = String::new();
        let mut seen = BTreeSet::new();
        let directory = format!("{}/", self.prefix);
        for _ in 0..2048 {
            let mut url = self.base.clone();
            let prefix = transport::escape(&format!("{}/", self.prefix), false);
            let page = if token.is_empty() {
                String::new()
            } else {
                format!("continuation-token={}&", transport::escape(&token, false))
            };
            url.set_query(Some(&format!(
                "{page}list-type=2&max-keys=64&prefix={prefix}"
            )));
            let reply = self.send("GET", url, BTreeMap::new(), &[], 256 * 1024)?;
            require(reply.status == 200, DOWN)?;
            let doc = xml(&reply.body)?;
            let root = doc.root_element();
            require(root.tag_name().name() == "ListBucketResult", OLD)?;
            for item in root
                .children()
                .filter(|node| matches!(node.tag_name().name(), "Contents" | "CommonPrefixes"))
            {
                if first {
                    return Ok(BTreeSet::from([String::new()]));
                }
                let path = item
                    .children()
                    .find(|child| child.tag_name().name() == "Key")
                    .and_then(|key| key.text())
                    .and_then(|key| key.strip_prefix(&directory))
                    .ok_or(OLD)?;
                require(
                    path.len() <= 768 && names.len() < 131072 && names.insert(path.to_owned()),
                    OLD,
                )?;
            }
            let field = |key: &str| {
                root.children()
                    .find(|n| n.tag_name().name() == key)
                    .and_then(|n| n.text())
                    .ok_or(OLD)
            };
            match field("IsTruncated")? {
                "false" => return Ok(names),
                "true" => {
                    let next = field("NextContinuationToken")?;
                    require(
                        !next.is_empty() && next.len() <= 4096 && seen.insert(next.to_owned()),
                        OLD,
                    )?;
                    token = next.into()
                }
                _ => return Err(OLD),
            }
        }
        Err(LIMIT)
    }
    pub(super) fn conditional_delete(&self, key: &str, tag: &str) -> Result<()> {
        require(strong(tag), WEAK)?;
        let answer = self.call("DELETE", key, tag, &[], 65536);
        #[cfg(test)]
        let answer = if self
            .faults
            .lost_delete
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            require(
                matches!(&answer, Ok(reply) if matches!(reply.status, 200 | 204)),
                BAD,
            )?;
            Err(DOWN)
        } else {
            answer
        };
        match answer {
            Ok(reply) if matches!(reply.status, 200 | 204) => (),
            Ok(reply) if reply.status == 412 => return Err(PRECONDITION),
            Err(DOWN) => (),
            Ok(_) => return Err(WEAK),
            Err(error) => return Err(error),
        }
        require(self.get(key, MAX_PACKET)?.is_none(), WEAK)
    }

    pub(super) fn probe_delete(&self) -> Result<bool> {
        if self.probe()? != Grade::Strong {
            return Ok(false);
        }
        let key = opaque()?;
        let sentinel = random::<16>()?;
        self.put(&key, "*", &sentinel)?;
        let first = self.get(&key, 65536)?.ok_or(WEAK)?;
        require(first.body == sentinel && strong(&first.tag), WEAK)?;
        let mut previous = first.tag;
        for repeat in [false, true] {
            let bytes = random::<64>()?;
            self.put(&key, if repeat { "*" } else { &previous }, &bytes)?;
            let current = self.get(&key, 65536)?.ok_or(WEAK)?;
            require(current.body == bytes && strong(&current.tag), WEAK)?;
            let refused = previous != current.tag
                && self.call("DELETE", &key, &previous, &[], 65536)?.status == 412;
            let Some(intact) = self.get(&key, 65536)? else {
                return Ok(false);
            };
            require(intact.tag == current.tag && intact.body == bytes, WEAK)?;
            self.conditional_delete(&key, &current.tag)?;
            if !refused {
                return Ok(false);
            }
            previous = current.tag;
        }
        Ok(true)
    }

    pub fn inspect(&self) -> Result<bool> {
        match self.get(HEAD, 65536)? {
            Some(response) => {
                require(strong(&response.tag), WEAK)?;
                Head::parse(&response.body)
                    .map_err(|_| OLD)?
                    .header
                    .scope()?;
                Ok(true)
            }
            None => {
                require(self.empty()?, OLD)?;
                Ok(false)
            }
        }
    }
    fn mkdir(&self, url: Url) -> Result<()> {
        if self.dav_list(url.clone(), 0)?.is_none() {
            let reply = self.send("MKCOL", url.clone(), BTreeMap::new(), &[], 65536)?;
            require(
                matches!(reply.status, 201 | 405) && self.dav_list(url, 0)?.is_some(),
                DOWN,
            )?;
        }
        Ok(())
    }
    pub fn probe(&self) -> Result<Grade> {
        let dir = opaque()? + "/";
        if matches!(self.auth, Auth::Dav(_)) {
            let mut url = self.base.clone();
            for segment in self.prefix.split('/') {
                url = url
                    .join(&(transport::escape(segment, false) + "/"))
                    .map_err(|_| INVALID)?;
                self.mkdir(url.clone())?
            }
            let reply = self.call("MKCOL", &dir, "*", &[], 65536)?;
            require(reply.status == 201, DOWN)?;
        }
        let key = format!("{dir}{}", opaque()?);
        let values = [random::<64>()?, random()?, random()?, random()?];
        let check = self.challenge(&key, &values);
        if let Some(remaining) = self.get(&key, 65536)? {
            require(values.iter().any(|v| remaining.body == v), DENY)?;
            let tag = if strong(&remaining.tag) {
                &remaining.tag
            } else {
                ""
            };
            require(
                matches!(
                    self.call("DELETE", &key, tag, &[], 65536)?.status,
                    200 | 204
                ) && self.get(&key, 65536)?.is_none(),
                DOWN,
            )?;
        }
        if matches!(self.auth, Auth::Dav(_)) {
            require(
                self.dav_list(self.path(&dir)?, 1)?
                    .is_some_and(|v| v.is_empty()),
                DENY,
            )?;
            require(
                matches!(self.call("DELETE", &dir, "", &[], 65536)?.status, 200 | 204),
                DOWN,
            )?;
        }
        match check {
            Ok(()) => Ok(Grade::Strong),
            Err(WEAK | PRECONDITION) => Ok(Grade::RecoveryOnly),
            Err(error) => Err(error),
        }
    }
    fn challenge(&self, key: &str, values: &[[u8; 64]; 4]) -> Result<()> {
        let read = || self.get(key, 65536)?.ok_or(WEAK);
        self.put(key, "*", &values[0])?;
        let first = read()?;
        require(first.body == values[0] && strong(&first.tag), WEAK)?;
        require(
            self.put(key, "*", &values[1]) == Err(PRECONDITION) && read()?.body == values[0],
            WEAK,
        )?;
        let barrier = std::sync::Barrier::new(2);
        let write = |index: usize| {
            barrier.wait();
            self.put(key, &first.tag, &values[index])
        };
        let (a, b) = std::thread::scope(|scope| {
            let left = scope.spawn(|| write(1));
            let right = write(2);
            (left.join().unwrap_or(Err(DOWN)), right)
        });
        #[cfg(test)]
        println!("CAS two independent connections: {a:?} {b:?}");
        let winner = match (a, b) {
            (Ok(()), Err(PRECONDITION)) => 1,
            (Err(PRECONDITION), Ok(())) => 2,
            _ => return Err(WEAK),
        };
        let second = read()?;
        require(
            strong(&second.tag) && second.tag != first.tag && second.body == values[winner],
            WEAK,
        )?;
        require(
            self.put(key, &first.tag, &values[0]) == Err(PRECONDITION),
            WEAK,
        )?;
        self.put(key, &second.tag, &values[3])?;
        let third = read()?;
        require(
            strong(&third.tag) && third.tag != second.tag && third.body == values[3],
            WEAK,
        )?;
        require(
            matches!(
                self.call("DELETE", key, &third.tag, &[], 65536)?.status,
                200 | 204
            ) && self.get(key, 65536)?.is_none(),
            WEAK,
        )?;
        self.put(key, "*", &values[0])?;
        require(read()?.body == values[0], WEAK)
    }
    pub(super) fn head(&self) -> Result<Option<Response>> {
        let response = self.get(HEAD, 65536)?;
        require(response.as_ref().is_none_or(|r| strong(&r.tag)), WEAK)?;
        Ok(response)
    }
}

#[cfg(test)]
impl Endpoint {
    pub(super) fn remove_block(&self, key: &str, tag: &str) -> Result<()> {
        require(
            matches!(self.call("DELETE", key, tag, &[], 65536)?.status, 200 | 204),
            DOWN,
        )
    }
    pub(super) fn create_test_bucket(&self) -> Result<()> {
        let r = self.send("PUT", self.base.clone(), BTreeMap::new(), &[], 65536)?;
        require(matches!(r.status, 200 | 201 | 409), DOWN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_transport_and_listing() -> Result<()> {
        let credentials =
            json!({"accessKeyId":"sample","secretAccessKey":"key","sessionToken":"token"});
        let aws = Endpoint::new(
            &json!({"kind":"s3","endpoint":"https://storage.example","bucket":"sample","region":"test","prefix":"private space","virtualHosted":true}),
            &credentials,
        )?;
        assert_eq!(
            aws.path("head")?.as_str(),
            "https://sample.storage.example/private%20space/head"
        );
        assert!(matches!(aws.auth,Auth::Aws(ref s3) if s3.token=="token"));
        assert!(xml(b"<!DOCTYPE doc><doc/>").is_err());
        assert!(xml(format!("{}{}", "<d>".repeat(25), "</d>".repeat(25)).as_bytes()).is_err());
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let base = format!("http://{}", listener.local_addr()?);
        let dav = Endpoint::new(
            &json!({"kind":"webdav","endpoint":base,"prefix":"private"}),
            &json!({"username":"sample","password":"example"}),
        )?;
        let respond = |status: &str, body: &str, probe: bool| -> Result<()> {
            std::thread::scope(|threads| {
                let task = threads.spawn(|| {
                    if probe {
                        dav.inspect()
                    } else {
                        dav.get(HEAD, 65536).map(|v| v.is_some())
                    }
                });
                let (mut connection, _) = listener.accept()?;
                connection.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut request = [0; 4096];
                let n = connection.read(&mut request)?;
                assert!(n > 0);
                write!(
                    connection,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )?;
                drop(connection);
                assert!(task.join().unwrap().is_err());
                Ok(())
            })
        };
        respond("302 Found\r\nLocation: https://other.example", "", false)?;
        respond("200 OK\r\nContent-Encoding: gzip", "", false)?;
        respond("200 OK", &"x".repeat(65537), false)?;
        respond("200 OK\r\nETag: W/\"1\"", "{}", true)?;
        Ok(())
    }
}
