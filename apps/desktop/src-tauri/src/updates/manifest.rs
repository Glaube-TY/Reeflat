use semver::Version;
use serde_json::Value;
use std::collections::HashSet;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

pub(super) const RELEASES: &str = "https://github.com/Glaube-TY/Reeflat/releases";
pub(super) const MAX_INSTALLER_BYTES: usize = 256 * 1024 * 1024;

pub(super) fn release_channel(version: &Version) -> Option<&'static str> {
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

fn artifact(asset: &Value, url: &str) -> bool {
    asset["url"] == url
        && asset["size"]
            .as_u64()
            .is_some_and(|size| (1..=MAX_INSTALLER_BYTES as u64).contains(&size))
        && hex(&asset["sha256"], 64)
}

pub(super) fn matches(product: &Value, channel: &str) -> bool {
    product["format"].as_str() == Some("reeflat-release")
        && product["schema"].as_u64() == Some(1)
        && product["channel"].as_str() == Some(channel)
}

pub(super) fn feature_gate(raw: &Value) -> Option<()> {
    let product = raw.get("reeflat")?.as_object()?;
    let windows = raw.get("platforms")?.get("windows-x86_64")?.as_object()?;
    if raw.get("requiredFeatures").is_some() {
        return None;
    }
    let mut keyed = false;
    if let Some(v) = product.get("requiredFeatures") {
        let list = v.as_array()?;
        if list.len() > 32 {
            return None;
        }
        for f in list {
            if keyed || f.as_str()? != "windows-key-id@1" {
                return None;
            }
            keyed = true;
        }
    }
    if windows.keys().any(|k| {
        matches!(
            k.to_ascii_lowercase().as_str(),
            "publickey"
                | "algorithm"
                | "purpose"
                | "generation"
                | "signatures"
                | "signature"
                | "keyid"
        ) && k != "signature"
            && k != "keyId"
    }) {
        return None;
    }
    if windows.contains_key("keyId") != keyed {
        return None;
    }
    if keyed && !super::trust::valid_id(windows["keyId"].as_str()?) {
        return None;
    }
    Some(())
}

pub(super) fn parse(raw: &[u8], channel: &str) -> Option<Value> {
    if raw.len() > 65536 {
        return None;
    }
    unique_keys(raw)?;
    let metadata: Value = serde_json::from_slice(raw).ok()?;
    feature_gate(&metadata)?;
    let version = metadata["version"].as_str()?;
    let product = &metadata["reeflat"];
    let windows = &metadata["platforms"]["windows-x86_64"];
    let android = &product["android"];
    let prefix = format!("{RELEASES}/download/v{version}/Reeflat_{version}_");
    let setup = format!("{prefix}x64-setup.exe");
    let code = android["versionCode"].as_u64()?;
    if let Some(notes) = metadata.get("notes") {
        if notes.as_str()?.len() > 16000 {
            return None;
        }
    }
    if let Some(date) = metadata.get("pub_date") {
        OffsetDateTime::parse(date.as_str()?, &Rfc3339).ok()?;
    }
    if release_channel(&Version::parse(version).ok()?) != Some(channel)
        || !matches(product, channel)
        || !hex(&product["commit"], 40)
        || product
            .get("sourceDirty")
            .is_some_and(|flag| !flag.is_boolean())
        || product
            .get("androidVersionCode")
            .is_some_and(|value| value.as_u64() != Some(code))
        || windows["url"] != setup
        || windows["signature"].as_str()?.trim().is_empty()
        || !artifact(&product["windowsSetup"], &setup)
        || !artifact(
            &product["windowsPortable"],
            &format!("{prefix}x64-portable.zip"),
        )
        || !artifact(android, &format!("{prefix}arm64-v8a.apk"))
        || android["packageId"] != "app.reeflat.mobile"
        || android["abi"] != "arm64-v8a"
        || !(1..=2_100_000_000).contains(&code)
        || !(24..=2_147_483_647).contains(&android["minSdk"].as_u64()?)
    {
        return None;
    }
    Some(metadata)
}

pub(super) fn installer_metadata(metadata: &Value) -> Option<(usize, &str)> {
    let version = metadata["version"].as_str()?;
    let channel = release_channel(&Version::parse(version).ok()?)?;
    let product = &metadata["reeflat"];
    let windows = &product["windowsSetup"];
    let url = format!("{RELEASES}/download/v{version}/Reeflat_{version}_x64-setup.exe");
    if !matches(product, channel) || !artifact(windows, &url) {
        return None;
    }
    Some((
        windows["size"].as_u64()? as usize,
        windows["sha256"].as_str()?,
    ))
}
