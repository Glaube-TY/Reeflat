use super::*;
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf, hmac, pbkdf2,
};
use std::num::NonZeroU32;
use url::Url;
const CONFIG: Error = Error("invalid_relay_configuration");
const UNLOCK: Error = Error("relay_key_unlock_failed");
const REMOTE: Error = Error("relay_object_store_unavailable");
const HASH_HEADER: &str = "x-amz-meta-reeflat-sha256";
fn mac(key: &[u8], bytes: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), bytes)
        .as_ref()
        .to_vec()
}
fn cipher(key: &[u8]) -> Result<LessSafeKey> {
    Ok(LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| UNLOCK)?,
    ))
}
fn encrypt(c: &LessSafeKey, aad: &[u8], src: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let mut nonce = [0; 12];
    getrandom::fill(&mut nonce).map_err(|_| UNLOCK)?;
    out.extend(nonce);
    let start = out.len();
    out.extend(src);
    let tag = c
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut out[start..],
        )
        .map_err(|_| INTEGRITY)?;
    out.extend(tag.as_ref());
    Ok(())
}
fn decrypt(c: &LessSafeKey, aad: &[u8], src: &[u8]) -> Result<Vec<u8>> {
    require(src.len() >= 28, INTEGRITY)?;
    let mut out = src[12..].to_vec();
    c.open_in_place(
        Nonce::try_assume_unique_for_key(&src[..12]).map_err(|_| INTEGRITY)?,
        Aad::from(aad),
        &mut out,
    )
    .map_err(|_| INTEGRITY)?;
    out.truncate(src.len() - 28);
    Ok(out)
}
pub struct SyncKey(zeroize::Zeroizing<[u8; 48]>);
impl SyncKey {
    pub fn derive(password: &str, salt: Option<&[u8]>) -> Result<Self> {
        require(
            (8..=1024).contains(&password.len()),
            Error("invalid_sync_password"),
        )?;
        let mut key = zeroize::Zeroizing::new([0; 48]);
        let (prefix, master) = key.split_at_mut(16);
        if let Some(bytes) = salt {
            require(bytes.len() == 16, INVALID)?;
            prefix.copy_from_slice(bytes);
        } else {
            getrandom::fill(prefix).map_err(|_| UNLOCK)?;
        }
        static UNLOCK_SLOT: Mutex<()> = Mutex::new(());
        let _slot = UNLOCK_SLOT.lock().map_err(|_| UNLOCK)?;
        let params = argon2::Params::new(65536, 3, 4, Some(32)).map_err(|_| CONFIG)?;
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(password.as_bytes(), prefix, master)
            .map_err(|_| UNLOCK)?;
        Ok(Self(key))
    }
    pub fn salt(packet: &[u8]) -> Result<&[u8]> {
        require(packet.len() >= 45 && packet[0] == 1, VERSION)?;
        Ok(&packet[1..17])
    }
    pub(crate) fn export(&self) -> String {
        B64.encode(&self.0[..])
    }
    pub(crate) fn import(value: &str) -> Result<Self> {
        let bytes = zeroize::Zeroizing::new(B64.decode(value).map_err(|_| UNLOCK)?);
        Ok(Self(zeroize::Zeroizing::new(
            bytes[..].try_into().map_err(|_| UNLOCK)?,
        )))
    }
    pub(super) fn purpose(&self, scope: &[u8]) -> Result<LessSafeKey> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &self.0[..16]).extract(&self.0[16..]);
        let mut key = zeroize::Zeroizing::new([0; 32]);
        prk.expand(&[b"reeflat-sync-v1", scope], hkdf::HKDF_SHA256)
            .map_err(|_| UNLOCK)?
            .fill(&mut *key)
            .map_err(|_| UNLOCK)?;
        cipher(&*key)
    }
    pub fn seal(&self, scope: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
        let mut packet = vec![1];
        packet.extend(&self.0[..16]);
        encrypt(&self.purpose(scope)?, scope, plain, &mut packet)?;
        Ok(packet)
    }
    pub fn open(&self, scope: &[u8], packet: &[u8]) -> Result<Vec<u8>> {
        let wrong = Error("sync_password_mismatch");
        require(Self::salt(packet)? == &self.0[..16], wrong)?;
        decrypt(&self.purpose(scope)?, scope, &packet[17..]).map_err(|_| wrong)
    }
}
#[cfg(test)]
#[test]
fn sync_secret_authenticates_routes_and_binary_frames() -> Result<()> {
    let key = SyncKey::derive("violet-river", None)?;
    let message = b"private-address-and-content";
    let packet = key.seal(b"directory", message)?;
    assert!(!packet.windows(message.len()).any(|part| part == message));
    assert_ne!(packet, key.seal(b"directory", message)?);
    let salt = Some(SyncKey::salt(&packet)?);
    let changed = SyncKey::derive("autumn-river", salt)?;
    assert_eq!(
        changed.open(b"directory", &packet),
        Err(Error("sync_password_mismatch"))
    );
    assert!(key.open(b"content", &packet).is_err());
    let next = SyncKey::import(&changed.export())?;
    assert_eq!(
        next.open(b"content", &changed.seal(b"content", message)?)?,
        message
    );
    let mut altered = packet.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert!(key.open(b"directory", &altered).is_err());
    assert_eq!(
        SyncKey::derive("violet-river", salt)?.open(b"directory", &packet)?,
        message
    );
    Ok(())
}
fn password_key(password: &str, salt: &[u8]) -> Result<LessSafeKey> {
    require((8..=1024).contains(&password.len()), UNLOCK)?;
    let mut key = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600000).unwrap(),
        salt,
        password.as_bytes(),
        &mut key,
    );
    let result = cipher(&key);
    key.fill(0);
    result
}
pub struct RelayKeys {
    scope: Vec<u8>,
    prk: hkdf::Prk,
}
impl RelayKeys {
    pub fn new(master: &[u8], space: &str, epoch: &str) -> Result<Self> {
        require(
            master.len() == 32 && !space.is_empty() && !epoch.is_empty() && space != epoch,
            UNLOCK,
        )?;
        let scope = encode(&["reeflat-s3-e2ee-v1", space, epoch])?;
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &scope).extract(master);
        Ok(Self { scope, prk })
    }
    pub fn recovery(master: &[u8; 32]) -> String {
        format!("RF1-{}", B64.encode(master))
    }
    pub fn recover(s: &str) -> Result<[u8; 32]> {
        B64.decode(s.trim().strip_prefix("RF1-").ok_or(UNLOCK)?)
            .map_err(|_| UNLOCK)?
            .try_into()
            .map_err(|_| UNLOCK)
    }
    pub fn wrap(&self, master: &[u8; 32], password: &str) -> Result<Vec<u8>> {
        let mut out = vec![0; 16];
        getrandom::fill(&mut out).map_err(|_| UNLOCK)?;
        encrypt(
            &password_key(password, &out)?,
            &self.scope,
            master,
            &mut out,
        )?;
        Ok(out)
    }
    pub fn unwrap(wrapped: &[u8], password: &str, space: &str, epoch: &str) -> Result<[u8; 32]> {
        require(wrapped.len() == 76, UNLOCK)?;
        decrypt(
            &password_key(password, &wrapped[..16])?,
            &encode(&["reeflat-s3-e2ee-v1", space, epoch])?,
            &wrapped[16..],
        )
        .map_err(|_| UNLOCK)?
        .try_into()
        .map_err(|_| UNLOCK)
    }
    fn derive(&self, label: &str) -> Result<[u8; 32]> {
        let mut out = [0; 32];
        self.prk
            .expand(&[label.as_bytes()], hkdf::HKDF_SHA256)
            .map_err(|_| UNLOCK)?
            .fill(&mut out)
            .map_err(|_| UNLOCK)?;
        Ok(out)
    }
    pub fn opaque(&self, label: &str, hash: &[u8]) -> Result<String> {
        let mut body = vec![];
        if !label.is_empty() {
            body.extend(label.as_bytes());
            body.push(0)
        }
        body.extend(hash);
        Ok(hex(&mac(&self.derive("object-names")?, &body)))
    }
    fn transform(&self, kind: &str, name: &str, src: &[u8], seal: bool) -> Result<Vec<u8>> {
        require(
            matches!(kind, "blob" | "head" | "batch" | "checkpoint" | "member") && safe(name),
            CONFIG,
        )?;
        let mut header = vec![1];
        let size = if seal {
            src.len()
        } else {
            require(src.len() >= 69 && src[0] == 1, INTEGRITY)?;
            u64::from_be_bytes(src[1..9].try_into().unwrap())
                .try_into()
                .map_err(|_| LIMIT)?
        };
        require(size <= MAX_OBJECT, LIMIT)?;
        header.extend((size as u64).to_be_bytes());
        let mut aad = [self.scope.as_slice(), &encode(&[kind, name])?, &header].concat();
        let c = cipher(&self.derive(kind)?)?;
        let mut out = if seal {
            header
        } else {
            Vec::with_capacity(size)
        };
        let mut offset = 9;
        let mut expected = vec![];
        for index in 0..=size.div_ceil(256 << 10) {
            aad.extend((index as u64).to_be_bytes());
            let start = index.saturating_sub(1) * (256 << 10);
            let n = if index == 0 {
                32
            } else {
                (size - start).min(256 << 10)
            };
            if seal {
                if index == 0 {
                    encrypt(&c, &aad, &Sha256::digest(src), &mut out)?
                } else {
                    encrypt(&c, &aad, &src[start..start + n], &mut out)?
                }
            } else {
                let end = offset + n + 28;
                require(end <= src.len(), INTEGRITY)?;
                let block = decrypt(&c, &aad, &src[offset..end])?;
                offset = end;
                if index == 0 {
                    expected = block
                } else {
                    out.extend(block)
                }
            }
            aad.truncate(aad.len() - 8)
        }
        require(
            seal || offset == src.len() && expected == Sha256::digest(&out).as_slice(),
            INTEGRITY,
        )?;
        Ok(out)
    }
    pub fn seal(&self, kind: &str, name: &str, body: &[u8]) -> Result<Vec<u8>> {
        self.transform(kind, name, body, true)
    }
    pub fn open(&self, kind: &str, name: &str, body: &[u8]) -> Result<Vec<u8>> {
        self.transform(kind, name, body, false)
    }
}
fn safe(path: &str) -> bool {
    path.len() <= 1023
        && !path.contains(['\\', '\0', '\n', '\r', '\t'])
        && path
            .split('/')
            .all(|part| !part.trim().is_empty() && !matches!(part, "." | ".."))
}
pub(super) fn escape(value: &str, slash: bool) -> String {
    let mut result = String::new();
    for c in value.bytes() {
        if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) || slash && c == b'/' {
            result.push(c as char)
        } else {
            result.push_str(&format!("%{c:02X}"))
        }
    }
    result
}
pub struct S3 {
    pub(super) base: Url,
    prefix: String,
    region: String,
    access: String,
    secret: String,
    pub(super) token: String,
    client: ureq::Agent,
}
impl S3 {
    pub fn new(location: &Value, credentials: &Value) -> Result<Self> {
        let endpoint = text(location, "endpoint");
        let mut base = Url::parse(endpoint).map_err(|_| CONFIG)?;
        let bucket = text(location, "bucket");
        let region = text(location, "region");
        let prefix = text(location, "prefix");
        let access = text(credentials, "accessKeyId");
        let secret = text(credentials, "secretAccessKey");
        let token = text(credentials, "sessionToken");
        let virtual_host = location["virtualHosted"] == true;
        let ip = base
            .host_str()
            .ok_or(CONFIG)?
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .ok();
        let alpha = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        require(
            endpoint.len() <= 512
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
                && (base.scheme() == "https"
                    || base.scheme() == "http"
                        && !virtual_host
                        && ip.is_some_and(|v| v.is_loopback()))
                && (3..=63).contains(&bucket.len())
                && !bucket.contains("..")
                && alpha(bucket.as_bytes()[0])
                && alpha(bucket.as_bytes()[bucket.len() - 1])
                && bucket.bytes().all(|v| alpha(v) || b".-".contains(&v))
                && (1..=64).contains(&region.len())
                && region.bytes().all(|v| alpha(v) || v == b'-')
                && safe(prefix)
                && prefix.len() <= 768
                && (1..=128).contains(&access.len())
                && access
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"_-.".contains(&v))
                && (1..=256).contains(&secret.len())
                && token.len() <= 8192
                && secret
                    .bytes()
                    .chain(token.bytes())
                    .all(|v| v.is_ascii_graphic()),
            CONFIG,
        )?;
        let mut path = base.path().trim_end_matches('/').to_string();
        if virtual_host {
            require(ip.is_none(), CONFIG)?;
            base.set_host(Some(&format!("{bucket}.{}", base.host_str().unwrap())))
                .map_err(|_| CONFIG)?
        } else {
            path.push('/');
            path.push_str(bucket)
        }
        base.set_path(&format!("{path}/"));
        #[expect(deprecated)]
        let client = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .root_certs(ureq::tls::RootCerts::WebPki)
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(120)))
            .timeout_connect(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            base,
            prefix: prefix.into(),
            region: region.into(),
            access: access.into(),
            secret: secret.into(),
            token: token.into(),
            client,
        })
    }
    pub fn authorization(
        &self,
        method: &str,
        url: &Url,
        headers: &BTreeMap<String, String>,
    ) -> Result<String> {
        let stamp = headers.get("x-amz-date").ok_or(CONFIG)?;
        let date = stamp.get(..8).ok_or(CONFIG)?;
        let signed = headers.keys().cloned().collect::<Vec<_>>().join(";");
        let lines = headers
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}:{}\n",
                    v.split_whitespace().collect::<Vec<_>>().join(" ")
                )
            })
            .collect::<String>();
        let hash = headers.get("x-amz-content-sha256").ok_or(CONFIG)?;
        let canonical = format!(
            "{method}\n{}\n{}\n{lines}\n{signed}\n{hash}",
            url.path(),
            url.query().unwrap_or_default()
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let msg = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", digest(canonical));
        let mut key = format!("AWS4{}", self.secret).into_bytes();
        for field in [date, &self.region, "s3", "aws4_request"] {
            key = mac(&key, field.as_bytes())
        }
        Ok(format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={}",
            self.access,
            hex(&mac(&key, msg.as_bytes()))
        ))
    }
    fn request(&self, method: &str, name: &str, body: &[u8], immutable: bool) -> Result<Vec<u8>> {
        require(body.len() <= MAX_OBJECT + 8192, LIMIT)?;
        let mut url = self.base.clone();
        if let Some(query) = name.strip_prefix('?') {
            url.set_query(Some(query))
        } else {
            require(safe(name), CONFIG)?;
            url.set_path(&format!(
                "{}{}",
                self.base.path(),
                escape(&format!("{}/{name}", self.prefix), true)
            ))
        }
        let stamp = utc()?[..19].replace(['-', ':'], "") + "Z";
        let hash = digest(body);
        let mut headers = BTreeMap::from([
            (
                "host".to_owned(),
                url[url::Position::BeforeHost..url::Position::AfterPort].to_owned(),
            ),
            ("x-amz-date".to_owned(), stamp),
            ("x-amz-content-sha256".to_owned(), hash.clone()),
        ]);
        if !self.token.is_empty() {
            headers.insert("x-amz-security-token".into(), self.token.clone());
        }
        if method == "PUT" {
            headers.insert(HASH_HEADER.into(), hash);
            if immutable {
                headers.insert("if-none-match".into(), "*".into());
            }
        }
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .header("Authorization", self.authorization(method, &url, &headers)?);
        for (k, v) in headers {
            request = request.header(k, v)
        }
        let reply = self
            .client
            .run(request.body(body).map_err(|_| CONFIG)?)
            .map_err(|_| REMOTE)?;
        match reply.status().as_u16() {
            200..=299 => (),
            404 => return Err(Error("relay_object_missing")),
            412 => return Err(CONFLICT),
            _ => return Err(REMOTE),
        }
        let cap = if name.starts_with('?') {
            MAX_PULL
        } else {
            MAX_OBJECT + 8192
        };
        reply
            .into_body()
            .into_with_config()
            .limit(cap as u64)
            .read_to_vec()
            .map_err(|_| REMOTE)
    }
    pub fn list(&self, folder: &str) -> Result<Vec<String>> {
        require(folder.is_empty() || safe(folder), CONFIG)?;
        let prefix = if folder.is_empty() {
            format!("{}/", self.prefix)
        } else {
            format!("{}/{folder}/", self.prefix)
        };
        let mut result = vec![];
        let mut seen = BTreeSet::new();
        let mut token = String::new();
        loop {
            let query = format!(
                "?{token}encoding-type=url&list-type=2&max-keys=1000&prefix={}",
                escape(&prefix, false)
            );
            let bytes = self.request("GET", &query, &[], false)?;
            let doc = roxmltree::Document::parse(std::str::from_utf8(&bytes).map_err(|_| REMOTE)?)
                .map_err(|_| REMOTE)?;
            let page = doc.root_element();
            require(page.has_tag_name("ListBucketResult"), REMOTE)?;
            let field = |name: &str| {
                page.children()
                    .find(|v| v.has_tag_name(name))
                    .and_then(|v| v.text())
                    .unwrap_or_default()
            };
            require(field("EncodingType") == "url", REMOTE)?;
            for entry in page.descendants().filter(|n| n.has_tag_name("Key")) {
                let name = entry.text().ok_or(REMOTE)?;
                let decoded = url::form_urlencoded::parse(format!("key={name}").as_bytes())
                    .next()
                    .ok_or(REMOTE)?
                    .1
                    .into_owned();
                require(decoded.starts_with(&prefix) && safe(&decoded), REMOTE)?;
                result.push(decoded[self.prefix.len() + 1..].to_owned())
            }
            if field("IsTruncated") == "false" {
                return Ok(result);
            }
            let next = field("NextContinuationToken");
            require(
                field("IsTruncated") == "true" && !next.is_empty() && seen.insert(next.to_owned()),
                REMOTE,
            )?;
            token = format!("continuation-token={}&", escape(next, false))
        }
    }
    pub fn put(&self, keys: &RelayKeys, kind: &str, name: &str, body: &[u8]) -> Result<()> {
        let encrypted = keys.seal(kind, name, body)?;
        match self.request("PUT", name, &encrypted, kind != "head") {
            Err(CONFLICT) => require(self.fetch(keys, kind, name, None)? == body, INTEGRITY),
            reply => reply.map(|_| ()),
        }
    }
    pub fn fetch(
        &self,
        keys: &RelayKeys,
        kind: &str,
        name: &str,
        lan: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        if let Some(bytes) = lan
            && let Ok(plain) = keys.open(kind, name, bytes)
        {
            return Ok(plain);
        }
        keys.open(kind, name, &self.request("GET", name, &[], false)?)
    }
}
