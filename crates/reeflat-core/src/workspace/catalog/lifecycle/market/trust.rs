use super::*;
use ed25519_dalek::{Signature, VerifyingKey};

fn write_json(v: &Value, out: &mut Vec<u8>) -> Result<()> {
    match v {
        Value::Object(map) => {
            out.push(b'{');
            let mut names: Vec<_> = map.keys().collect();
            names.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            for (i, name) in names.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',')
                }
                serde_json::to_writer(&mut *out, name)?;
                out.push(b':');
                write_json(&map[name], out)?;
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',')
                }
                write_json(item, out)?;
            }
            out.push(b']');
        }
        _ => {
            require(
                !v.is_number()
                    || v.as_i64()
                        .is_some_and(|n| (-wire::SAFE..=wire::SAFE).contains(&n)),
                PROOF,
            )?;
            serde_json::to_writer(out, v)?;
        }
    }
    Ok(())
}
pub(super) fn bytes(v: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_json(v, &mut out)?;
    Ok(out)
}
pub(super) fn decode(raw: &[u8]) -> Result<Value> {
    let doc: Value = serde_json::from_slice(raw).map_err(|_| PROOF)?;
    require(bytes(&doc)? == raw, PROOF)?;
    Ok(doc)
}
fn public(key: &str) -> Result<VerifyingKey> {
    let raw = STANDARD.decode(key).map_err(|_| PROOF)?;
    require(STANDARD.encode(&raw) == key, PROOF)?;
    VerifyingKey::try_from(raw.as_slice()).map_err(|_| PROOF)
}
fn authentic(doc: &Value, key: &str, domain: &str) -> Result<()> {
    let mut payload = doc.clone();
    let encoded = payload
        .as_object_mut()
        .and_then(|o| o.remove("signature"))
        .ok_or(PROOF)?;
    let raw = STANDARD
        .decode(encoded.as_str().ok_or(PROOF)?)
        .map_err(|_| PROOF)?;
    require(STANDARD.encode(&raw) == encoded, PROOF)?;
    let mut msg = format!("reeflat-market-{domain}\n").into_bytes();
    write_json(&payload, &mut msg)?;
    public(key)?
        .verify_strict(&msg, &Signature::from_slice(&raw).map_err(|_| PROOF)?)
        .map_err(|_| PROOF)
}
fn date(v: &Value, key: &str) -> Result<i64> {
    let s = string(v, key);
    require(
        s.len() == 24 && s.ends_with('Z') && s.as_bytes()[19] == b'.' && s.as_bytes()[10] == b'T',
        PROOF,
    )?;
    let date = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        .map_err(|_| PROOF)?;
    Ok((date.unix_timestamp_nanos() / 1_000_000) as i64)
}
fn key_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.bytes().enumerate().all(|(i, c)| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || i > 0 && b"._-".contains(&c)
        })
}
fn positive(s: &str) -> bool {
    !s.starts_with(['+', '0']) && s.parse::<u64>().is_ok()
}
fn authenticate_delegate(
    keys: &Value,
    head: &Value,
    doc: &Value,
    domain: &str,
    at: i64,
) -> Result<()> {
    let id = &doc["keyId"];
    require(!array(keys, "revokedKeyIds").contains(id), REVOKED)?;
    let signer = array(keys, "keys")
        .iter()
        .find(|k| k["keyId"] == *id)
        .ok_or(PROOF)?;
    let end = date(signer, "notAfter")?;
    let issued = date(head, "publishedAt")?;
    require(
        date(signer, "notBefore")? <= issued
            && issued < end
            && at < end
            && (domain != "head" || date(head, "expiresAt")? <= end),
        PROOF,
    )?;
    authentic(doc, string(signer, "publicKey"), domain)
}
pub(super) fn header(root: &str, keys: &Value, head: &Value, at: i64) -> Result<Value> {
    require(
        shape(keys, "format generation keys revokedKeyIds signature", "")
            && keys["format"] == 1
            && number(keys, "generation") > 0
            && keys["revokedKeyIds"].is_array()
            && array(keys, "revokedKeyIds")
                .iter()
                .all(|k| k.as_str().is_some_and(key_id))
            && (1..=64).contains(&array(keys, "keys").len()),
        PROOF,
    )?;
    authentic(keys, root, "root")?;
    let mut names = BTreeSet::new();
    let mut material = BTreeSet::from([root]);
    for key in array(keys, "keys") {
        let id = string(key, "keyId");
        let raw = string(key, "publicKey");
        require(
            shape(key, "keyId purpose publicKey notBefore notAfter", "")
                && key_id(id)
                && names.insert(id)
                && material.insert(raw)
                && key["purpose"] == "market-index-release"
                && date(key, "notBefore")? < date(key, "notAfter")?,
            PROOF,
        )?;
        public(raw)?;
    }
    require(
        shape(
            head,
            "format sequence keysGeneration keysPath keysSha256 snapshotPath snapshotSha256 publishedAt expiresAt keyId signature",
            "",
        ) && head["format"] == 1
            && number(head, "sequence") > 0
            && head["keysGeneration"] == keys["generation"]
            && head["keysPath"] == "keys.json"
            && head["keysSha256"] == digest(bytes(keys)?)
            && valid_digest(string(head, "snapshotSha256"))
            && head["snapshotPath"] == format!("snapshots/{}.json", string(head, "snapshotSha256")),
        PROOF,
    )?;
    let start = date(head, "publishedAt")?;
    let end = date(head, "expiresAt")?;
    require(
        start <= at && at < end && end - start <= 604800000,
        Error("marketplace_expired"),
    )?;
    authenticate_delegate(keys, head, head, "head", at)?;
    Ok(
        json!({"sequence":head["sequence"],"generation":keys["generation"],"keysSha256":head["keysSha256"],"headSha256":digest(bytes(head)?)}),
    )
}
pub(super) fn advance(old: &Value, next: &Value) -> Result<()> {
    for (counter, hash) in [("sequence", "headSha256"), ("generation", "keysSha256")] {
        let prior = number(old, counter);
        let new = number(next, counter);
        require(
            prior > 0
                && valid_digest(string(old, hash))
                && (new > prior || new == prior && old[hash] == next[hash]),
            Error("marketplace_rollback"),
        )?;
    }
    Ok(())
}
fn release(keys: &Value, head: &Value, row: &Value, proof: &Value, at: i64) -> Result<()> {
    require(
        shape(
            proof,
            "format key version sha256 ownerId repoId keyId signature",
            "",
        ) && proof["format"] == 1
            && proof["key"] == row["key"]
            && proof["ownerId"] == row["ownerId"]
            && proof["repoId"] == row["repoId"]
            && valid_digest(string(proof, "sha256"))
            && (1..=64).contains(&string(proof, "version").len())
            && string(proof, "version") != "0.0.0"
            && backup::release(string(proof, "version")).is_ok_and(|v| v.pre.is_empty()),
        PROOF,
    )?;
    authenticate_delegate(keys, head, proof, "release", at)
}
pub(super) struct Index {
    pub floor: Value,
    pub head: Value,
    pub etag: Mutex<Option<String>>,
    pub rows: BTreeMap<String, Value>,
    keys: Value,
    revoked: BTreeSet<String>,
    expires: i64,
}
impl Index {
    pub fn fresh(&self) -> Result<()> {
        let at = elapsed().as_millis() as i64;
        require(
            date(&self.head, "publishedAt")? <= at && at < self.expires,
            Error("marketplace_expired"),
        )
    }
    pub fn admit(&self, key: &str, proof: &Value) -> Result<()> {
        require(
            !self.revoked.contains(key) && !self.revoked.contains(string(proof, "sha256")),
            REVOKED,
        )?;
        self.fresh()?;
        let row = self.rows.get(key).ok_or(PROOF)?;
        release(
            &self.keys,
            &self.head,
            row,
            proof,
            elapsed().as_millis() as i64,
        )
    }
    pub fn verify(root: &str, doc: &Value, cached: bool) -> Result<Self> {
        let keys = &doc["keys"];
        let head = &doc["head"];
        let snapshot = &doc["snapshot"];
        let at = if cached {
            date(head, "publishedAt")?
        } else {
            time::OffsetDateTime::now_utc()
                .unix_timestamp_nanos()
                .div_euclid(1000000) as i64
        };
        let floor = header(root, keys, head, at)?;
        require(
            shape(snapshot, "format sequence entries revocations", "")
                && snapshot["format"] == 1
                && snapshot["sequence"] == head["sequence"]
                && snapshot["entries"].is_array()
                && snapshot["revocations"].is_array()
                && digest(bytes(snapshot)?) == head["snapshotSha256"],
            PROOF,
        )?;
        let mut revoked = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for rev in array(snapshot, "revocations") {
            let key = string(rev, "key");
            require(
                shape(rev, "key reason revokedAt", "revokedDigests")
                    && rev["reason"].is_string()
                    && plugin_key(key)
                    && revoked.insert(key.to_owned())
                    && rev.get("revokedDigests").is_none_or(Value::is_array),
                PROOF,
            )?;
            date(rev, "revokedAt")?;
            for d in array(rev, "revokedDigests") {
                let hash = d.as_str().ok_or(PROOF)?;
                require(valid_digest(hash), PROOF)?;
                hashes.insert(hash.to_owned());
            }
        }
        let mut rows = BTreeMap::new();
        let mut repos = BTreeSet::new();
        for row in array(snapshot, "entries") {
            let key = string(row, "key");
            let health = string(row, "health");
            let repo = string(row, "repository");
            require(
                shape(
                    row,
                    "key kind ownerId repoId repository health",
                    "release proof metadata display",
                ) && plugin_key(key)
                    && !reserved(key)
                    && matches!(string(row, "kind"), "plugin" | "theme")
                    && positive(string(row, "ownerId"))
                    && positive(string(row, "repoId"))
                    && repos.insert(string(row, "repoId"))
                    && rows.insert(key.to_owned(), row.clone()).is_none()
                    && repo.split_once('/').is_some_and(|(owner, name)| {
                        (1..=39).contains(&owner.len())
                            && !owner.starts_with('-')
                            && !owner.ends_with('-')
                            && !owner.contains("--")
                            && owner
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                            && (1..=100).contains(&name.len())
                            && !matches!(name, "." | "..")
                            && name
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    })
                    && matches!(
                        health,
                        "healthy" | "stale" | "unavailable" | "quarantined" | "revoked"
                    )
                    && revoked.contains(key) == (health == "revoked"),
                PROOF,
            )?;
            if let Some(r) = row.get("release") {
                let proof = &row["proof"];
                require(
                    health != "revoked"
                        && shape(r, "version releaseId assetId sha256", "")
                        && positive(string(r, "releaseId"))
                        && positive(string(r, "assetId"))
                        && r["version"] == proof["version"]
                        && r["sha256"] == proof["sha256"]
                        && !hashes.contains(string(r, "sha256")),
                    PROOF,
                )?;
                release(keys, head, row, proof, at)?;
                let m = &row["metadata"];
                require(
                    shape(
                        m,
                        "name author description url minAppVersion requiredFeatures appIcon readme",
                        "preview",
                    ),
                    PROOF,
                )?;
                let files = row["display"].as_object().ok_or(PROOF)?;
                for file in m["readme"]
                    .as_object()
                    .ok_or(PROOF)?
                    .values()
                    .chain([&m["appIcon"]])
                    .chain(m.get("preview"))
                {
                    require(files.contains_key(file.as_str().ok_or(PROOF)?), PROOF)?;
                }
                for (name, file) in files {
                    let ext = name.rsplit_once('.').ok_or(PROOF)?.1;
                    let hash = string(file, "sha256");
                    require(
                        shape(file, "path size sha256", "width height")
                            && valid_digest(hash)
                            && matches!(ext, "png" | "webp" | "jpg" | "jpeg" | "md")
                            && file["path"] == format!("assets/{hash}.{ext}")
                            && (1..=786432).contains(&number(file, "size")),
                        PROOF,
                    )?;
                }
            } else {
                require(
                    health != "healthy"
                        && ["proof", "metadata", "display"]
                            .iter()
                            .all(|k| row.get(k).is_none()),
                    PROOF,
                )?;
            }
        }
        require(revoked.iter().all(|key| rows.contains_key(key)), PROOF)?;
        revoked.extend(hashes);
        Ok(Self {
            floor,
            rows,
            keys: keys.clone(),
            etag: Mutex::new(
                doc["etag"]
                    .as_str()
                    .filter(|s| valid_tag(s))
                    .map(str::to_owned),
            ),
            head: head.clone(),
            expires: date(head, "expiresAt")?,
            revoked,
        })
    }
}
