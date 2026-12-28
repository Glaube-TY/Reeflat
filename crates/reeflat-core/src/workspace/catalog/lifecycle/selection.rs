use super::*;

const FUTURE: Error = Error("unsupported_extension_selection");
const ORIGIN: Error = Error("extension_origin_conflict");
const PROOF: Error = Error("unverified_marketplace_release");

pub(super) fn hash(selection: &Value) -> &str {
    string(
        selection,
        if selection["format"] == 1 {
            "digest"
        } else {
            "sha256"
        },
    )
}

fn validate(v: &Value, key: &str) -> Result<()> {
    match v["format"].as_u64() {
        Some(1) => require(
            shape(v, "format key digest installed enabled chunks", ""),
            FUTURE,
        )?,
        Some(2) => {
            require(
                shape(
                    v,
                    "format key sha256 installed enabled chunks origin",
                    "proof",
                ),
                FUTURE,
            )?;
            match string(v, "origin") {
                "local" => require(v.get("proof").is_none(), ORIGIN)?,
                "marketplace" => {
                    let proof = &v["proof"];
                    let positive = |field| {
                        let id = string(proof, field);
                        !id.starts_with(['0', '+']) && id.parse::<u64>().is_ok()
                    };
                    require(
                        shape(
                            proof,
                            "format key version sha256 ownerId repoId keyId signature",
                            "",
                        ) && proof["format"] == 1
                            && proof["key"] == key
                            && proof["sha256"] == v["sha256"]
                            && positive("ownerId")
                            && positive("repoId")
                            && (1..=64).contains(&string(proof, "version").len())
                            && (1..=128).contains(&string(proof, "keyId").len())
                            && STANDARD
                                .decode(string(proof, "signature"))
                                .is_ok_and(|bytes| bytes.len() == 64),
                        PROOF,
                    )?;
                }
                _ => return Err(FUTURE),
            }
        }
        _ => return Err(FUTURE),
    }
    let chunks = array(v, "chunks");
    require(
        v["key"] == key
            && valid_digest(hash(v))
            && v["installed"].is_boolean()
            && v["enabled"].is_boolean()
            && (v["installed"] == true || v["enabled"] == false)
            && (1..=4).contains(&chunks.len()),
        BAD,
    )?;
    for (i, c) in chunks.iter().enumerate() {
        require(shape(c, "fileId hash size", ""), FUTURE)?;
        require(
            is_id(string(c, "fileId"))
                && valid_digest(string(c, "hash"))
                && (1..=1 << 20).contains(&number(c, "size"))
                && (i + 1 == chunks.len() || c["size"] == 1 << 20),
            BAD,
        )?;
    }
    Ok(())
}

pub(super) fn local(previous: Option<&Value>) -> Result<()> {
    require(
        previous.is_none_or(|p| p.get("origin").is_none() || p["origin"] == "local"),
        ORIGIN,
    )
}

pub(super) fn identity(previous: Option<&Value>, proof: &Value) -> Result<()> {
    require(
        previous.is_none_or(|r| {
            r["origin"] == "marketplace"
                && r["proof"]["ownerId"] == proof["ownerId"]
                && r["proof"]["repoId"] == proof["repoId"]
        }),
        ORIGIN,
    )
}
pub(super) fn read(
    bytes: &[u8],
    key: &str,
    previous: Option<&Value>,
    verify: impl FnOnce(&Value) -> Result<()>,
) -> Result<Value> {
    let v = wire::decode_value(bytes).map_err(|_| BAD)?;
    validate(&v, key)?;
    require(
        v["format"] != 1 || previous.is_none_or(|p| p.get("origin").is_none()),
        Error("extension_selection_downgrade"),
    )?;
    if v["origin"] == "marketplace" {
        identity(previous, &v["proof"])?;
        verify(&v["proof"])?;
    } else {
        local(previous)?;
    }
    Ok(v)
}

pub(super) fn current(bytes: &[u8], key: &str, previous: &Value) -> Result<Value> {
    let v = read(bytes, key, Some(previous), |proof| {
        require(previous["proof"] == *proof, PROOF)
    })?;
    require(
        hash(&v) == previous["digest"]
            && v["installed"] == previous["installed"]
            && v["enabled"] == previous["enabled"],
        CONFLICT,
    )?;
    Ok(v)
}

#[test]
fn release_proof_round_trip_without_issuing_trust() -> Result<()> {
    let hash = digest("alpha");
    let selection = json!({"format":2,"key":"alpha","sha256":hash,"origin":"marketplace","installed":true,"enabled":true,
 "chunks":[{"fileId":id()?,"hash":hash,"size":5}],
 "proof":{"format":1,"key":"alpha","version":"1.0.1","sha256":hash,"ownerId":"234","repoId":"42","keyId":"release","signature":STANDARD.encode([0u8;64])}});
    let bytes = encode(&selection)?;
    let decoded = wire::decode_value(&bytes).map_err(|_| BAD)?;
    validate(&decoded, "alpha")?;
    assert_eq!(selection, decoded);
    assert_eq!(read(&bytes, "alpha", None, |_| Err(PROOF)), Err(PROOF));
    assert_eq!(
        read(&bytes, "alpha", Some(&json!({"digest":hash})), |_| Err(
            PROOF
        )),
        Err(ORIGIN)
    );
    assert_eq!(local(Some(&decoded)), Err(ORIGIN));
    let mut changed = decoded.clone();
    changed["proof"]["repoId"] = json!("43");
    assert_eq!(
        read(&encode(&changed)?, "alpha", Some(&decoded), |_| Err(PROOF)),
        Err(ORIGIN)
    );
    changed["proof"]["sha256"] = json!(digest("other"));
    assert_eq!(validate(&changed, "alpha"), Err(PROOF));
    Ok(())
}
