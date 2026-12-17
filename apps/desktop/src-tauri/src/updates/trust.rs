use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;
use std::{collections::HashSet, sync::OnceLock};

pub(crate) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@+._:-".contains(&c))
}
// Policy is code-shipped, never taken from a release feed. No fallback after an explicit selection.
pub(crate) fn select<'a>(ring: &'a Value, requested: Option<&str>) -> Option<&'a str> {
    let floor = ring["minGeneration"].as_u64()?;
    let legacy = ring["legacyKeyId"].as_str()?;
    if !(1..=2147483647).contains(&floor) || !valid_id(legacy) {
        return None;
    }
    let id = requested.unwrap_or(legacy);
    if !valid_id(id) {
        return None;
    }
    let keys = ring["keys"].as_array()?;
    if keys.is_empty() || keys.len() > 32 {
        return None;
    }
    let (mut ids, mut materials, mut chosen) = (HashSet::new(), HashSet::new(), None);
    for k in keys {
        let name = k["keyId"].as_str()?;
        let material = k["publicKey"].as_str()?;
        let status = k["status"].as_str()?;
        let generation = k["generation"].as_u64()?;
        if k.as_object()?.len() != 6
            || !valid_id(name)
            || !ids.insert(name)
            || k["purpose"] != "windows-update"
            || k["algorithm"] != "minisign"
            || !(1..=2147483647).contains(&generation)
            || !matches!(status, "active" | "revoked")
            || material.len() > 2048
        {
            return None;
        }
        let decoded = String::from_utf8(STANDARD.decode(material).ok()?).ok()?;
        let packet = decoded.lines().nth(1)?;
        minisign_verify::PublicKey::decode(&decoded).ok()?;
        if !materials.insert(packet.to_owned()) {
            return None;
        }
        if name == id && status == "active" && generation >= floor {
            chosen = Some(material)
        }
    }
    chosen
}
pub(crate) fn compiled_key(manifest: &Value) -> Option<&'static str> {
    static RING: OnceLock<Value> = OnceLock::new();
    let r = RING.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../../tool/windows-update-keys.json"))
            .expect("compiled trust policy")
    });
    let w = &manifest["platforms"]["windows-x86_64"];
    let id = match w.get("keyId") {
        Some(v) => Some(v.as_str()?),
        None => None,
    };
    select(r, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rotation_separates_purpose_status_generation_and_signatures() {
        // Both rows are test data; rotation of the shipped key set must not change this test.
        let mut packet = vec![b'E', b'd'];
        packet.extend_from_slice(&[17; 8]);
        packet.extend_from_slice(&[21; 32]);
        let key = STANDARD.encode(format!(
            "untrusted comment: test fixture\n{}",
            STANDARD.encode(packet)
        ));
        let mut r = json!({"minGeneration":1,"legacyKeyId":"test-first","keys":[{"purpose":"windows-update","keyId":"test-first","algorithm":"minisign","publicKey":key,"status":"active","generation":1}]});
        let public="dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE0OUVGNDc0NkZBNkU2RDcKUldUWDVxWnZkUFNlcERHV2cyYno4bjZBclFuQk13Z1FLMWdlVm9zb3JjYkx6Y3VuRCtLSitjWWU=";
        let mut second = r["keys"][0].clone();
        second["publicKey"] = json!(public);
        second["keyId"] = json!("fixture-only");
        second["generation"] = json!(2);
        r["keys"].as_array_mut().unwrap().push(second);
        assert_eq!(select(&r, None), r["keys"][0]["publicKey"].as_str());
        assert_eq!(select(&r, Some("fixture-only")), Some(public));
        assert!(select(&r, Some("missing")).is_none());
        for (field, v) in [
            ("purpose", json!("market-index")),
            ("status", json!("revoked")),
            ("algorithm", json!("Ed25519")),
            ("keyId", json!("test-first")),
        ] {
            let mut bad = r.clone();
            bad["keys"][1][field] = v;
            assert!(select(&bad, Some("fixture-only")).is_none(), "{field}");
        }
        let mut newer = r.clone();
        newer["minGeneration"] = json!(2);
        assert!(select(&newer, None).is_none());
        assert_eq!(select(&newer, Some("fixture-only")), Some(public));
        let armored="dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUWDVxWnZkUFNlcFBGMnpzanZQL0wvVFF0QkxSbldSdmFxKzRvbUsxVUV1Z3RRcC9VU3JHaUkxdjc2MnNEeTNpZDNhb3I3YlJDOUVUeWVvdDZsTUhIcldvWjVoalVNMVFjPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkxNjQ5MDUxCWZpbGU6cGF5bG9hZAl2ZXJzaW9uOjIuMC4wCkREcTJDTE9FbDVjUW1DMmVKUkhsblpQVlZpT1pzdTFDanBQS1FvZWk0QS9YQmZrRHFHTzBCK1FNcmNySGdFUTVxVjNtbmU3NXRkRldoSnBxVVhoOUFBPT0=";
        let sig = minisign_verify::Signature::decode(
            &String::from_utf8(STANDARD.decode(armored).unwrap()).unwrap(),
        )
        .unwrap();
        for (id, ok) in [("test-first", false), ("fixture-only", true)] {
            let selected = select(&r, Some(id)).unwrap();
            let key = minisign_verify::PublicKey::decode(
                &String::from_utf8(STANDARD.decode(selected).unwrap()).unwrap(),
            )
            .unwrap();
            assert_eq!(key.verify(b"test", &sig, false).is_ok(), ok);
        }
    }
}
