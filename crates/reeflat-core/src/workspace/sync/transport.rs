use super::*;
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf, hmac,
};
use url::Url;
const CONFIG: Error = Error("invalid_sync_configuration");
const UNLOCK: Error = Error("sync_key_unavailable");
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
    region: String,
    access: String,
    secret: String,
    pub(super) token: String,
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
        Ok(Self {
            base,
            region: region.into(),
            access: access.into(),
            secret: secret.into(),
            token: token.into(),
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
}
