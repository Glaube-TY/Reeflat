use reeflat_contract::{Fault, Hlc, SparseOp, canonical_json};
use reeflat_core::Space;
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::tempdir;

fn operation(
    node: &str,
    time: u64,
    key: &str,
    element: Option<&str>,
    value: Option<Value>,
) -> SparseOp {
    SparseOp {
        op_id: format!("{node}-{time}"),
        entity_type: "book".into(),
        entity_id: "same".into(),
        attr_key: key.into(),
        element_id: element.map(String::from),
        deleted: value.is_none(),
        value: value.unwrap_or(Value::Null),
        hlc: Hlc {
            wall_ms: time,
            logical: 0,
            node_id: node.into(),
        },
        seen: Default::default(),
    }
}

fn fixture() -> Vec<SparseOp> {
    vec![
        operation("a", 1, "title", None, Some(json!("甲"))),
        operation("b", 1, "title", None, Some(json!("乙"))),
        operation("a", 2, "tag", Some("red"), Some(json!("红"))),
        operation("b", 2, "tag", Some("blue"), Some(json!("蓝"))),
        operation("a", 3, "tag", Some("red"), None),
        operation("b", 3, "note", None, Some(Value::Null)),
    ]
}

fn state(space: &Space) -> Vec<u8> {
    canonical_json(&json!([space.rows().unwrap(), space.conflicts().unwrap()])).unwrap()
}

#[test]
fn permutation_grouping_retries_and_explicit_resolution() {
    let mut reference = None;
    let mut resolved = None;
    let ops = fixture();
    for index in 0..6 {
        let root = tempdir().unwrap();
        let mut space = Space::open(root.path()).unwrap();
        let mut deliveries = ops.clone();
        deliveries.rotate_left(index);
        if index % 2 == 1 {
            deliveries.reverse();
        }
        for part in deliveries.chunks(index + 1) {
            space.merge_ops(part).unwrap();
        }
        space.merge_ops(&deliveries).unwrap();
        assert_eq!(
            &state(&space),
            reference.get_or_insert_with(|| state(&space))
        );
        let rows = space.rows().unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().any(|row| row.value.is_null() && !row.deleted));
        assert!(
            rows.iter()
                .any(|row| row.element_id.as_deref() == Some("red") && row.deleted)
        );
        assert!(
            rows.iter()
                .any(|row| row.element_id.as_deref() == Some("blue") && !row.deleted)
        );
        let conflicts = space.conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].winner_id, "b-1");
        assert_eq!(conflicts[0].branch, ops[0]);
        if let Some(ref decision) = resolved {
            space.merge_ops(std::slice::from_ref(decision)).unwrap();
        } else {
            resolved = Some(space.resolve_conflict("a-1", Some(json!("选择"))).unwrap());
        }
        space.merge_ops(&ops).unwrap();
        assert!(space.conflicts().unwrap().is_empty());
        assert!(space.rows().unwrap().iter().any(|row| row.value == "选择"));
    }
}

#[test]
fn tombstones_block_late_edits_and_allow_newer_recreation() {
    let root = tempdir().unwrap();
    let mut space = Space::open(root.path()).unwrap();
    let ops = fixture();
    let mut deleted = operation("a", 4, "title", None, None);
    deleted.seen.insert("b".into(), (1, 0));
    space.merge_ops(&[deleted]).unwrap();
    space.merge_ops(&ops).unwrap();
    assert!(
        space
            .rows()
            .unwrap()
            .iter()
            .find(|row| row.attr_key == "title")
            .unwrap()
            .deleted
    );
    assert!(space.conflicts().unwrap().is_empty());
    space
        .merge_ops(&[operation("a", 5, "title", None, Some(json!("新")))])
        .unwrap();
    assert!(space.rows().unwrap().iter().any(|row| row.value == "新"));
    space
        .merge_ops(&[operation("a", 6, "", None, None)])
        .unwrap();
    space
        .merge_ops(&[operation("c", 4, "late", None, Some(json!(1)))])
        .unwrap();
    assert_eq!(space.rows().unwrap().len(), 1);
    space
        .merge_ops(&[operation("c", 7, "title", None, Some(json!("再建")))])
        .unwrap();
    let rows = space.rows().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].deleted);
    assert_eq!(rows[1].value, "再建");
}

#[test]
fn rollback_on_conflicting_identity_and_invalid_causal_basis() {
    let root = tempdir().unwrap();
    let mut space = Space::open(root.path()).unwrap();
    let mut ops = fixture();
    ops[1].op_id = ops[0].op_id.clone();
    assert_eq!(space.merge_ops(&ops), Err(Fault::Conflict));
    assert!(space.rows().unwrap().is_empty());
    let mut invalid = ops[0].clone();
    invalid.seen.insert("a".into(), (9, 0));
    assert_eq!(space.merge_ops(&[invalid]), Err(Fault::Invalid));
    assert!(space.rows().unwrap().is_empty());
}

#[test]
fn offline_edit_is_concurrent_but_an_observed_update_is_not() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let mut left = Space::open(first.path()).unwrap();
    let mut right = Space::open(second.path()).unwrap();
    let initial = left
        .edit("book", "1", "title", None, Some(json!("initial")))
        .unwrap();
    left.merge_ops(std::slice::from_ref(&initial)).unwrap();
    right.merge_ops(&[initial]).unwrap();
    let a = left
        .edit("book", "1", "title", None, Some(json!("left")))
        .unwrap();
    let b = right
        .edit("book", "1", "title", None, Some(json!("right")))
        .unwrap();
    assert_ne!(a.hlc.node_id, b.hlc.node_id);
    left.merge_ops(&[a.clone(), b.clone()]).unwrap();
    right.merge_ops(&[b, a]).unwrap();
    assert_eq!(state(&left), state(&right));
    assert_eq!(left.conflicts().unwrap().len(), 1);
    let winner = left.rows().unwrap().pop().unwrap();
    let decision = right
        .resolve_conflict(
            &right.conflicts().unwrap()[0].branch.op_id,
            Some(winner.value),
        )
        .unwrap();
    left.merge_ops(&[decision]).unwrap();
    assert!(left.conflicts().unwrap().is_empty());
    assert_eq!(state(&left), state(&right));
}

fn compare_files(first: &Path, second: &Path) {
    for entry in fs::read_dir(first).unwrap() {
        let file = entry.unwrap();
        assert_eq!(
            fs::read(file.path()).unwrap(),
            fs::read(second.join(file.file_name())).unwrap()
        );
    }
}

#[test]
fn offline_replay_checks_projection_and_history() {
    let root = tempdir().unwrap();
    let mut space = Space::open(root.path()).unwrap();
    let source = root.path().join("source");
    let copy = root.path().join("copy");
    space.merge_ops(&fixture()).unwrap();
    space.export(&source).unwrap();
    assert!(space.export(&source).is_err());
    drop(space);
    Space::verify_export(&source).unwrap();
    let mut target = Space::open(&root.path().join("replayed")).unwrap();
    target.import_export(&source).unwrap();
    target.import_export(&source).unwrap();
    target.export(&copy).unwrap();
    compare_files(&source, &copy);
    let before = state(&target);
    for name in [
        "operations.jsonl",
        "attributes.jsonl",
        "conflicts.jsonl",
        "edges.jsonl",
        "tombstones.jsonl",
        "export-manifest.json",
    ] {
        let part = source.join(name);
        let original = fs::read(&part).unwrap();
        fs::write(&part, b"{}\n").unwrap();
        assert_eq!(target.import_export(&source), Err(Fault::Integrity));
        assert_eq!(state(&target), before);
        fs::write(part, original).unwrap();
    }
}
