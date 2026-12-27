use ed25519_dalek::{Signer, SigningKey};
use reeflat_contract::{
    account::{IssuerKey, KeyStatus},
    foundation::*,
    identity::*,
    ordered_id,
    trust::select_trust_key,
    wire,
};
use serde_json::json;
fn id(i: u32) -> String {
    format!("018bcfe5-6800-7000-8000-{i:012x}")
}

#[test]
fn typed_ids_and_reserved_sources() {
    let mut prior = ordered_id().unwrap();
    for _ in 0..8192 {
        let next = ordered_id().unwrap();
        assert!(next > prior && valid_id(&next));
        prior = next;
    }
    let mut front = FrontendIds::default();
    let mut last = None;
    for _ in 0..4097 {
        let allocated = front.next_at(1_700_000_000_000).unwrap();
        assert!(allocated.starts_with("018bcfe5-6800-7") && valid_id(&allocated));
        let sequence = u16::from_str_radix(&allocated[15..18], 16).unwrap();
        if let Some(old) = last {
            assert_eq!(sequence, (old + 1u16) & 4095)
        }
        last = Some(sequence);
    }
    macro_rules! roundtrip{($($kind:ty),*)=>{$(
 let reserved=<$kind>::allocate().unwrap();
 let bytes=wire::to_json(&reserved).unwrap();
 assert_eq!(reserved,serde_json::from_slice::<$kind>(&bytes).unwrap());
 assert_eq!(reserved.to_string().parse::<$kind>().unwrap(),reserved);
 assert!(id(10).to_uppercase().parse::<$kind>().is_err());
 assert!("0".repeat(32).parse::<$kind>().is_err());
 )*}}
    roundtrip!(
        RequestId,
        EntityId,
        InstallationId,
        FileId,
        VersionId,
        ObjectId,
        DeviceId,
        SpaceId
    );
    let mut registry = Registry::default();
    let binding = SourceBinding {
        source_id: id(1),
        installation_id: id(2),
    };
    let mut description = Description {
        identity: Identity {
            kind: IdentityKind::Dataset,
            id: id(3),
            parent: String::new(),
            created_by: id(4),
            source: id(1),
        },
        title: "a".into(),
        position: 0,
        retired: false,
    };
    binding
        .register(&mut registry, description.identity.clone())
        .unwrap();
    description.title = "b".into();
    let renamed: Description = wire::decode(&wire::to_json(&description).unwrap()).unwrap();
    assert_eq!(renamed.identity, description.identity);
    binding
        .register(&mut registry, renamed.identity.clone())
        .unwrap();
    let mut changed = renamed.identity;
    changed.created_by = id(5);
    assert_eq!(binding.register(&mut registry, changed.clone()), Err(REUSE));
    changed.source = id(6);
    assert_eq!(binding.register(&mut registry, changed), Err(DENIED));
    let mut manifest = Manifest {
        attachment_id: id(1),
        object_id: id(2),
        version_id: id(3),
        layout: "whole".into(),
        bytes: (4_i64 << 30) + 1,
        sha256: "f".repeat(64),
    };
    manifest.validate().unwrap();
    manifest.object_id = manifest.attachment_id.clone();
    assert_eq!(manifest.validate(), Err(INVALID));
    manifest.object_id = id(2);
    manifest.bytes = -1;
    assert_eq!(manifest.validate(), Err(INVALID));
    assert_eq!(
        check_features("sync", Some(br#"["a@1","a@1"]"#), &Default::default()),
        Err("duplicate_required_feature")
    );
}

#[test]
fn claims_and_widening() {
    let key = UniqueKey {
        dataset: id(1),
        collection: id(2),
        field: id(3),
        normalized: "a".into(),
    };
    let first = Claim {
        key,
        record: id(4),
        request: id(5),
    };
    let second = Claim {
        record: id(6),
        request: id(7),
        ..first.clone()
    };
    let (claims, status) = contenders(&[second.clone(), first.clone(), first.clone()]);
    assert_eq!(claims, [first.clone(), second.clone()]);
    assert_eq!(status, Err(CONFLICT));
    let same = Claim {
        request: first.request.clone(),
        ..second
    };
    assert_eq!(contenders(&[first, same]).1, Err(REUSE));
    let mut field = Definition {
        id: id(3),
        kind: Kind::Integer,
        measure: Measure {
            unit: "price".into(),
            currency: "CNY".into(),
            additive: true,
            scale: 0,
        },
        ..Default::default()
    };
    let mut decimal = field.clone();
    decimal.kind = Kind::Decimal;
    decimal.measure.scale = 8;
    let mut cell = Cell {
        head: id(1),
        value: Value {
            kind: Kind::Integer,
            measure: field.measure.clone(),
            scalar: "9007199254740991".into(),
            ..Value::default()
        },
    };
    let widened = field.widen(&decimal, cell.clone(), "").unwrap();
    assert_eq!(widened.value.scalar, "900719925474099100000000");
    assert_eq!(decimal.evolve(&field, true), Err(SUCCESSOR));
    for invalid in ["-0", "0.01", "1e5", "+9", "01", "9007199254740992"] {
        cell.value.scalar = invalid.into();
        assert_eq!(cell.validate(), Err(INVALID));
    }
    field.required = true;
    assert_eq!(field.resolve(&Cell::default(), true), Err(REQUIRED));
    let mut instant = Value {
        kind: Kind::Instant,
        time: BusinessTime {
            utc: "2024-02-29T16:01:02.100Z".into(),
            day: "2024-03-01".into(),
            zone: "Asia/Shanghai".into(),
            precision: 3,
        },
        ..Value::default()
    };
    instant.validate().unwrap();
    instant.time.day = "2024-02-29".into();
    assert_eq!(instant.validate(), Err(INVALID));
    let mut nested = Value {
        kind: Kind::Null,
        ..Default::default()
    };
    for depth in 1..=9 {
        nested = Value {
            kind: Kind::Struct,
            members: Some([(id(1), nested)].into()),
            ..Default::default()
        };
        assert_eq!(nested.validate().is_ok(), depth <= 8)
    }
}

#[test]
fn signed_patch_and_replay() {
    let mut patch:Patch=wire::decode(&wire::to_json(&json!({"Request":id(1),"Author":id(2),"Dataset":id(3),"Collection":id(4),"Record":id(5),"Catalog":id(6),"Channel":"local","Revision":1,"Strict":true,"Parents":[id(6)],"ReadHeads":{(id(7)):""},"Writes":{(id(7)):{"Kind":"text","Scalar":"a"}}})).unwrap()).unwrap();
    let field = Definition {
        id: id(7),
        kind: Kind::Text,
        ..Default::default()
    };
    let basis = Snapshot {
        dataset: id(3),
        collection: id(4),
        record: id(5),
        catalog: id(6),
        revision: 1,
        fields: [(id(7), field)].into(),
        ..Default::default()
    };
    let scope = Scope {
        subject: id(2),
        dataset: id(3),
        field: id(7),
        purpose: "write".into(),
        channel: "local".into(),
    };
    let grants = Grants::from([scope]);
    let signing = SigningKey::from_bytes(&[42; 32]);
    let authority = Authority {
        author: id(2),
        key: signing.verifying_key().to_bytes().to_vec(),
        declared: grants.clone(),
        granted: grants.clone(),
    };
    let sign = |patch: &Patch| signing.sign(&patch.signing_bytes().unwrap()).to_bytes();
    let signature = sign(&patch);
    let next = authority
        .replay(&patch, &signature, &basis, &basis)
        .unwrap();
    assert_eq!(next.revision, 2);
    assert_eq!(next.cells[&id(7)].head, id(1));
    assert_eq!(
        authority
            .replay(&patch, &signature, &basis, &next)
            .unwrap()
            .revision,
        2
    );
    assert_eq!(patch.validate(&basis, &grants, &Grants::new()), Err(DENIED));
    patch
        .writes
        .as_mut()
        .unwrap()
        .get_mut(&id(7))
        .unwrap()
        .scalar = "b".into();
    assert_eq!(
        authority.verify(&patch, &signature, &basis),
        Err("invalid_signature")
    );
    assert_eq!(
        authority
            .replay(&patch, &sign(&patch), &basis, &next)
            .unwrap_err(),
        REUSE
    );
    patch.request = id(8);
    assert_eq!(
        authority
            .replay(&patch, &sign(&patch), &basis, &next)
            .unwrap_err(),
        CONFLICT
    );
    patch.parents = None;
    assert_eq!(
        patch.validate(&basis, &grants, &grants),
        Err("invalid_dependencies")
    );
}

#[test]
fn inactive_key_checks_and_domains() {
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    let mut key = IssuerKey {
        key_id: "publish@1".into(),
        generation: 2,
        algorithm: "Ed25519".into(),
        purpose: "package-publisher".into(),
        public_key: URL_SAFE_NO_PAD.encode([13; 32]),
        status: KeyStatus::Active,
    };
    let accepts = |keys: &[IssuerKey], purpose: &str, min| {
        select_trust_key(keys, purpose, "publish@1", min).is_ok()
    };
    assert!(accepts(&[key.clone()], &key.purpose, 2));
    assert!(!accepts(&[key.clone()], &key.purpose, 3));
    assert!(!accepts(&[key.clone()], "market-index", 1));
    let mut duplicate = key.clone();
    duplicate.status = KeyStatus::Revoked;
    duplicate.key_id = "other".into();
    assert!(!accepts(&[key.clone(), duplicate], &key.purpose, 1));
    key.purpose = "windows-update".into();
    key.algorithm = "minisign".into();
    key.public_key = STANDARD.encode(format!(
        "untrusted comment: public key\r\n{}\r\n",
        STANDARD.encode([b"Ed".as_slice(), &[7; 40]].concat())
    ));
    assert!(accepts(&[key.clone()], &key.purpose, 1))
}
