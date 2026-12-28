use semver::Version;
use serde_json::Value;
use std::collections::HashSet;

pub const RELEASES: &str = "https://github.com/Glaube-TY/Reeflat/releases";
pub const MAX_INSTALLER_BYTES: usize = 256 * 1024 * 1024;

pub fn release_channel(version: &Version) -> Option<&'static str> {
    if !version.build.is_empty()
        || [version.major, version.minor, version.patch]
            .iter()
            .any(|part| *part > 999_999_999)
    {
        return None;
    }
    if version.pre.is_empty() {
        return Some("stable");
    }
    let number = version.pre.as_str().strip_prefix("rc.")?;
    let ordinal: u32 = number.parse().ok()?;
    (ordinal > 0 && ordinal < 1_000_000_000 && ordinal.to_string() == number).then_some("preview")
}

fn unique_keys(raw: &[u8]) -> Option<()> {
    let mut stack = Vec::new();
    let mut index = 0;
    while index < raw.len() {
        let byte = raw[index];
        index += 1;
        match byte {
            b'{' | b'[' => {
                if stack.len() >= 64 {
                    return None;
                }
                stack.push(HashSet::new());
            }
            b'}' | b']' => {
                stack.pop()?;
            }
            b'"' => {
                let start = index - 1;
                loop {
                    match *raw.get(index)? {
                        b'\\' => index += 2,
                        b'"' => break,
                        _ => index += 1,
                    }
                }
                let end = index + 1;
                index = end;
                while raw.get(index).is_some_and(u8::is_ascii_whitespace) {
                    index += 1;
                }
                if raw.get(index) == Some(&b':') {
                    let key: String = serde_json::from_slice(&raw[start..end]).ok()?;
                    if !stack.last_mut()?.insert(key) {
                        return None;
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn hex(value: &Value, length: usize) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == length
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}
pub const MIRROR: &str = "https://dl.reeflat.cn";
pub const FALLBACK: &str =
    "https://github.com/Glaube-TY/Reeflat/releases/latest/download/latest.json";

pub fn feeds(channel: &str) -> Option<Vec<String>> {
    if !matches!(channel, "preview" | "stable") {
        return None;
    }
    let mut feeds = vec![format!("{MIRROR}/updates/{channel}/latest.json")];
    if channel == "stable" {
        feeds.push(FALLBACK.into())
    }
    Some(feeds)
}

pub fn redirect(url: &str) -> bool {
    url.starts_with("https://release-assets.githubusercontent.com/")
        && url::Url::parse(url).is_ok_and(|u| {
            u.host_str() == Some("release-assets.githubusercontent.com")
                && u.fragment().is_none()
                && u.username().is_empty()
                && u.password().is_none()
                && u.port().is_none()
        })
}

fn exact(v: &Value, fields: &str) -> Option<()> {
    let m = v.as_object()?;
    (m.len() == fields.split_whitespace().count()
        && fields.split_whitespace().all(|k| m.contains_key(k)))
    .then_some(())
}

fn positive(v: &Value) -> Option<u64> {
    v.as_u64()
        .filter(|n| (1..=reeflat_contract::wire::SAFE as u64).contains(n))
}

fn verify(doc: &Value, key: &str, domain: &str) -> Option<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signature, VerifyingKey};
    let public = VerifyingKey::try_from(STANDARD.decode(key).ok()?.as_slice()).ok()?;
    let mut body = doc.clone();
    let encoded = body.as_object_mut()?.remove("signature")?;
    let signature = Signature::from_slice(&STANDARD.decode(encoded.as_str()?).ok()?).ok()?;
    let mut message = format!("reeflat-release-{domain}\n").into_bytes();
    serde_json::to_writer(&mut message, &body).ok()?;
    public.verify_strict(&message, &signature).ok()
}

pub(super) fn authenticate(bytes: &[u8], root: &str, channel: &str, now: u64) -> Option<Value> {
    if bytes.len() > 65536 {
        return None;
    }
    unique_keys(bytes)?;
    let doc: Value = serde_json::from_slice(bytes).ok()?;
    if serde_json::to_vec(&doc).ok()? != bytes {
        return None;
    }
    exact(
        &doc,
        "series version sequence channel commit sourceDirty publishedAt expiresAt notes keyId delegation requiredFeatures assets signature",
    )?;
    if doc["series"] != "reeflat"
        || doc["channel"] != channel
        || !doc["requiredFeatures"].as_array()?.is_empty()
    {
        return None;
    }
    let delegation = &doc["delegation"];
    exact(
        delegation,
        "generation keyId publicKey revoked validFrom validUntil signature",
    )?;
    verify(delegation, root, "root")?;
    positive(&delegation["generation"])?;
    let id = delegation["keyId"].as_str()?;
    let public = delegation["publicKey"].as_str()?;
    if !(1..=96).contains(&id.len())
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || public == root
        || doc["keyId"] != id
        || delegation["revoked"] != false
    {
        return None;
    }
    verify(&doc, public, "manifest")?;
    let start = positive(&doc["publishedAt"])?;
    let end = positive(&doc["expiresAt"])?;
    if start < positive(&delegation["validFrom"])?
        || start > now
        || now >= end
        || end > positive(&delegation["validUntil"])?
    {
        return None;
    }
    positive(&doc["sequence"])?;
    let version = doc["version"].as_str()?;
    if release_channel(&Version::parse(version).ok()?)? != channel
        || !hex(&doc["commit"], 40)
        || doc["sourceDirty"] != false
        || doc["notes"].as_str()?.len() > 16384
    {
        return None;
    }
    let assets = &doc["assets"];
    let items = assets.as_object()?;
    if items.is_empty() {
        return None;
    }
    for (kind, item) in items {
        let suffix = match kind.as_str() {
            "windowsSetup" => "x64-setup.exe",
            "windowsPortable" => "x64-portable.zip",
            "android" => "arm64-v8a.apk",
            "docker" => {
                exact(item, "sha256")?;
                if !hex(&item["sha256"], 64) {
                    return None;
                }
                continue;
            }
            _ => return None,
        };
        if kind == "android" {
            exact(
                item,
                "filename sha256 size packageId versionCode abi minSdk",
            )?;
            if item["packageId"] != "app.reeflat.mobile"
                || item["abi"] != "arm64-v8a"
                || item["minSdk"] != 26
                || positive(&item["versionCode"])? > 2100000000
            {
                return None;
            }
        } else {
            exact(item, "filename sha256 size")?
        }
        if item["filename"] != format!("Reeflat_{version}_{suffix}")
            || !hex(&item["sha256"], 64)
            || positive(&item["size"])? > MAX_INSTALLER_BYTES as u64
        {
            return None;
        }
    }
    Some(doc)
}
