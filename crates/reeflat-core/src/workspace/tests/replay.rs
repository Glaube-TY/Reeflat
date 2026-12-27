use super::super::records::{Envelope, Hello, Member, Outcome, View};
use super::*;
use ed25519_dalek::SigningKey;
use reeflat_contract::foundation::{Grants, Scope};
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Scenario {
    name: String,
    steps: Vec<Step>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Step {
    entries: Vec<Envelope>,
    outcome: Outcome,
}
pub(super) fn uid(n: i32) -> String {
    format!("01812345-0000-7000-8000-{n:012x}")
}
fn compare(left: &[u8], right: &[u8]) {
    if left != right {
        let i = left.iter().zip(right).take_while(|(a, b)| a == b).count();
        let excerpt = |v: &[u8]| {
            String::from_utf8_lossy(&v[i.saturating_sub(55)..v.len().min(i + 135)]).to_string()
        };
        panic!(
            "byte {i} actual {} expected {}",
            excerpt(left),
            excerpt(right)
        )
    }
}
#[test]
fn signed_record_histories() -> Result<()> {
    let cases = include_bytes!("../../../tests/records/cases.json");
    let scenarios: Vec<Scenario> = serde_json::from_slice(cases).unwrap();
    compare(&encode(&scenarios)?, cases);
    let mut grants = Grants::new();
    for n in 8..=14 {
        for role in ["read", "write"] {
            grants.insert(Scope {
                subject: uid(4),
                dataset: uid(5),
                field: uid(n),
                channel: "local".into(),
                purpose: role.into(),
            });
        }
    }
    let key = SigningKey::from_bytes(&[7; 32]);
    for scenario in scenarios {
        let (parent, secrets, root) = create()?;
        let replica = root.bind_sparse(
            Hello {
                space: uid(1),
                epoch: uid(2),
                authorization: uid(3),
                features: vec![SPARSE_FORMAT.into()],
            },
            BTreeMap::from([(
                uid(4),
                Member {
                    key: key.verifying_key(),
                    dataset: uid(5),
                    source: uid(6),
                    schema: true,
                    lifecycle: true,
                    hub: false,
                    declared: grants.clone(),
                    granted: grants.clone(),
                },
            )]),
            |_| true,
        )?;
        let mut basis = String::new();
        for (i, s) in scenario.steps.into_iter().enumerate() {
            eprintln!("{} {i}", scenario.name);
            let entry = &s.entries[0];
            let t = &entry.transaction;
            if i <= 2 && scenario.name != "pending" {
                let signed = replica
                    .prepare(&uid(4), &t.request, &basis, t.operations.clone())?
                    .sign(&key)?;
                compare(&encode(&signed)?, &encode(entry)?)
            }
            if t.operations[0].manifest.is_some() {
                replica.upload(entry, 0, 0, &[b'A' + i as u8 - 2][..])?;
            }
            let result = replica.receive(&s.entries, None)?;
            assert_eq!(result, s.outcome);
            basis = result.proof;
        }
        drop(replica);
        drop(root);
        let root = Root::open(
            &parent.path().join("active"),
            Intent::Resume { expected: "" },
            secrets,
        )?;
        let mut view = View {
            subject: uid(4),
            dataset: uid(5),
            collection: uid(7),
            channel: "local".into(),
            declared: grants.clone(),
            granted: grants.clone(),
            fields: vec![uid(8), uid(9)],
        };
        for (suffix, scope) in [("", None), ("-view", Some(&view))] {
            let mut bytes = vec![];
            root.export_sparse(&mut bytes, scope)?;
            let expected = fs::read(format!(
                "{}/tests/records/{}{suffix}.ndjson",
                env!("CARGO_MANIFEST_DIR"),
                scenario.name
            ))?;
            compare(&bytes, &expected)
        }
        view.granted.clear();
        let mut output = vec![];
        assert!(root.export_sparse(&mut output, Some(&view)).is_err() && output.is_empty());
    }
    Ok(())
}
#[test]
fn large_object_stream_offset_and_signature() -> Result<()> {
    for size in [(64 << 20) - 1, (64 << 20) + 17] {
        sparse_stream(size)?;
    }
    Ok(())
}
#[test]
#[ignore]
fn large_sparse_object_over_four_gib() -> Result<()> {
    sparse_stream((4_i64 << 30) + 37)
}
fn sparse_stream(limit: i64) -> Result<()> {
    let started = std::time::Instant::now();
    let raw = include_bytes!("../../../tests/records/cases.json");
    let mut scenario = serde_json::from_slice::<Vec<Scenario>>(raw)?
        .into_iter()
        .find(|s| s.name == "attachment")
        .unwrap();
    let grants: Grants = (8..=14)
        .flat_map(|n| {
            ["read", "write"].map(|role| Scope {
                subject: uid(4),
                dataset: uid(5),
                field: uid(n),
                channel: "local".into(),
                purpose: role.into(),
            })
        })
        .collect();
    let key = SigningKey::from_bytes(&[7; 32]);
    let (parent, secrets, root) = capacity_space(limit as u64)?;
    let replica = root.bind_sparse(
        Hello {
            space: uid(1),
            epoch: uid(2),
            authorization: uid(3),
            features: vec![SPARSE_FORMAT.into()],
        },
        BTreeMap::from([(
            uid(4),
            Member {
                key: key.verifying_key(),
                dataset: uid(5),
                source: uid(6),
                schema: true,
                lifecycle: true,
                hub: false,
                declared: grants.clone(),
                granted: grants.clone(),
            },
        )]),
        |_| true,
    )?;
    for step in &scenario.steps[..2] {
        replica.receive(&step.entries, None)?;
    }
    let mut tx = scenario.steps[2].entries.remove(0).transaction;
    let block = records::OBJECT_BLOCK as i64;
    let source = |length: i64| std::io::repeat(65).take(length as u64);
    for size in [0, i64::MAX] {
        tx.operations[0].manifest.as_mut().unwrap().bytes = size;
        let invalid = tx.clone().sign(&key)?;
        assert!(replica.upload(&invalid, 0, 0, source(size)).is_err())
    }
    let m = tx.operations[0].manifest.as_mut().unwrap();
    m.bytes = limit;
    let expected = repeated_hash(limit as u64);
    m.sha256 = expected.clone();
    let mut forged = tx.clone().sign(&key)?;
    forged.transaction.operations[0].name = "altered".into();
    assert!(replica.upload(&forged, 0, 0, source(1)).is_err());
    let entry = tx.sign(&key)?;
    assert_eq!(replica.upload(&entry, 0, 0, source(block))?, block);
    assert!(replica.upload(&entry, 0, 0, source(block)).is_err());
    let resumed = limit - block;
    assert_eq!(
        replica.upload(&entry, 0, block, source(resumed - block))?,
        resumed
    );
    assert!(
        replica
            .upload(&entry, 0, resumed, source(block + 1))
            .is_err()
    );
    assert_eq!(replica.upload(&entry, 0, resumed, source(block))?, limit);
    let file = format!("files/.platform/attachments/{expected}");
    let original = parent.path().join("active").join(&file);
    assert_eq!(
        recovery::hash_file(&original)?,
        (limit as u64, expected.clone())
    );
    assert_eq!(
        root.inner.lock().unwrap().db[3].query_row(
            "SELECT count(*) FROM sparse_uploads WHERE received=bytes",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    let outcome = replica.receive(&[entry], None)?;
    assert_eq!(outcome.watermark, 3);
    assert_eq!(
        root.inner.lock().unwrap().db[3].query_row(
            "SELECT count(*) FROM sparse_uploads",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        0
    );
    println!(
        "sparse bytes={limit} sha256={expected} resumed={resumed} elapsed={:?}",
        started.elapsed()
    );
    drop(replica);
    let archive = parent.path().join("backup.zip");
    root.create_backup(&archive)?;
    drop(root);
    let restored = parent.path().join("restored");
    restore_backup(&archive, &restored, secrets.as_ref())?;
    assert_eq!(
        recovery::hash_file(&restored.join(file))?,
        (limit as u64, expected.clone())
    );
    println!(
        "restored bytes={limit} sha256={expected} elapsed={:?}",
        started.elapsed()
    );
    Ok(())
}
#[test]
fn edition_unique_permissions_and_keyset() -> Result<()> {
    use records::{SparseMatch, SparseQuery};
    use reeflat_contract::foundation as f;
    let cases: Vec<Scenario> =
        serde_json::from_slice(include_bytes!("../../../tests/records/cases.json"))?;
    let ops = &cases[0].steps[0].entries[0].transaction.operations;
    let descriptors: Vec<_> = ops.iter().filter_map(|o| o.descriptor.clone()).collect();
    let (_parent, _key, root) = create()?;
    let source = f::SourceBinding {
        source_id: uid(6),
        installation_id: uid(222),
    };
    let edition = root.define_sparse(&source, "", true, &descriptors)?;
    assert_eq!(root.sparse_catalog(&edition)?.1.len(), descriptors.len());
    let mut grants = Grants::new();
    for n in 8..=14 {
        for (purpose, channel) in [
            ("read", "local"),
            ("write", "local"),
            ("read", "search-index"),
        ] {
            grants.insert(Scope {
                subject: uid(4),
                dataset: uid(5),
                field: uid(n),
                purpose: purpose.into(),
                channel: channel.into(),
            });
        }
    }
    let mut v = View {
        subject: uid(4),
        dataset: uid(5),
        collection: uid(7),
        channel: "local".into(),
        declared: grants.clone(),
        granted: grants,
        fields: vec![uid(8)],
    };
    let value = |name: &str| f::Value {
        kind: f::Kind::Text,
        scalar: name.into(),
        ..Default::default()
    };
    let make = |n: i32, name: &str| f::Patch {
        request: uid(300 + n),
        author: uid(4),
        dataset: uid(5),
        collection: uid(7),
        record: uid(n),
        catalog: edition.clone(),
        channel: "local".into(),
        strict: false,
        revision: 0,
        read_heads: Some(BTreeMap::from([
            (uid(8), String::new()),
            (uid(10), String::new()),
        ])),
        writes: Some(BTreeMap::from([
            (uid(8), value("same")),
            (uid(10), value(name)),
        ])),
        parents: Some(vec![edition.clone()]),
    };
    assert_eq!(root.apply_sparse(&v, &make(20, "u"), true)?, 1);
    assert_eq!(root.apply_sparse(&v, &make(20, "u"), true)?, 1);
    assert!(root.apply_sparse(&v, &make(21, "u"), true).is_err());
    root.apply_sparse(&v, &make(21, "v"), true)?;
    let mut query = SparseQuery {
        limit: 1,
        fields: vec![uid(8)],
        count: true,
        equal: Some(SparseMatch {
            field: uid(8),
            equal: value("same"),
        }),
        ..Default::default()
    };
    assert!(root.query_sparse(&v, &[query.clone()]).is_err());
    root.rebuild_sparse_projection(&v, &uid(8))?;
    let first = root.query_sparse(&v, &[query.clone()])?.remove(0);
    assert_eq!(first.total, Some(2));
    let row = first.rows.unwrap().remove(0);
    query.after = first.next;
    let next = root.query_sparse(&v, &[query.clone()])?.remove(0);
    assert_ne!(next.rows.unwrap()[0].entity, row.entity);
    let head = &row.cells[&uid(8)].head;
    root.record_sparse_conflict(
        &row.entity,
        &uid(8),
        head,
        f::Cell {
            head: uid(801),
            value: value("alternative"),
        },
    )?;
    assert!(root.query_sparse(&v, &[query.clone()]).is_err());
    assert!(root.rebuild_sparse_projection(&v, &uid(8)).is_err());
    query.after = None;
    query.equal = None;
    v.granted.retain(|g| g.field != uid(14));
    assert!(root.query_sparse(&v, &[query]).is_err());
    let mut retired = descriptors.iter().find(|d| d.id == uid(8)).unwrap().clone();
    retired.successor = uid(9);
    retired.description.retired = true;
    retired.definition.as_mut().unwrap().retired = true;
    assert!(
        root.define_sparse(&source, &edition, false, &[retired.clone()])
            .is_err()
    );
    let changed = root.define_sparse(&source, &edition, true, &[retired])?;
    assert_ne!(changed, edition);
    assert!(
        root.sparse_catalog(&edition)?.1[&uid(8)]
            .successor
            .is_empty()
    );
    assert_eq!(root.sparse_catalog("")?.1[&uid(8)].successor, uid(9));
    Ok(())
}
#[test]
fn sync_sparse_seal() -> Result<()> {
    use super::super::records::SparseSeal;
    let scenarios: Vec<Scenario> =
        serde_json::from_slice(include_bytes!("../../../tests/records/cases.json"))?;
    let steps = &scenarios.iter().find(|c| c.name == "field").unwrap().steps;
    let key = SigningKey::from_bytes(&[7; 32]);
    let mut grants = Grants::new();
    for n in 8..=14 {
        for role in ["read", "write"] {
            grants.insert(Scope {
                subject: uid(4),
                dataset: uid(5),
                field: uid(n),
                channel: "local".into(),
                purpose: role.into(),
            });
        }
    }
    let members = BTreeMap::from([(
        uid(4),
        Member {
            key: key.verifying_key(),
            source: uid(6),
            dataset: uid(5),
            schema: true,
            lifecycle: true,
            hub: true,
            declared: grants.clone(),
            granted: grants,
        },
    )]);
    let hello = Hello {
        space: uid(1),
        epoch: uid(2),
        authorization: uid(3),
        features: vec![SPARSE_FORMAT.into()],
    };
    let (_home, _proof, root) = create()?;
    let origin = root.bind_sparse(hello.clone(), members.clone(), |_| true)?;
    origin.receive(&steps[0].entries, None)?;
    let cut = origin.pack(&uid(4), &key, None)?;
    origin.receive(&steps[1].entries, None)?;
    let tail = origin.pack(&uid(4), &key, Some(&cut))?;

    let (_dest, _credentials, target) = create()?;
    let client = target.bind_sparse(hello.clone(), members.clone(), |_| true)?;
    let (_stage, _guard, stage) = create()?;
    let mut broken = tail.clone();
    broken.checkpoint.proof.clear();
    assert_eq!(
        client.import_sparse(&stage, &cut, &broken),
        Err(Error("invalid_signature"))
    );
    let confirmed = client.import_sparse(&stage, &cut, &tail)?;
    assert_eq!(confirmed.watermark, 2);
    assert_eq!(confirmed.proof, tail.checkpoint.proof);
    let old = SparseSeal {
        members: members.clone(),
        cut: cut.clone(),
    };
    let next = Hello {
        authorization: uid(45),
        ..hello
    };
    let mut changed = members.clone();
    changed.get_mut(&uid(4)).unwrap().key = SigningKey::from_bytes(&[48; 32]).verifying_key();

    let rotated = target.bind_sparse_history(
        next.clone(),
        changed.clone(),
        |_| true,
        std::slice::from_ref(&old),
    )?;
    assert_eq!(
        target.pending_sparse_review()?[0].signature,
        steps[1].entries[0].signature
    );
    assert!(rotated.receive(&steps[1].entries, None).is_err());
    assert!(client.receive(&steps[1].entries, None).is_err());
    let again = target.bind_sparse_history(next, changed, |_| true, &[old])?;
    assert_eq!(again.receive(&steps[0].entries, None)?.watermark, 1);
    println!(
        "SPARSE {}",
        json!({"cut":cut,"tail":tail,"sealed":1,"review":1})
    );
    Ok(())
}
