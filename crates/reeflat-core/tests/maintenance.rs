use ed25519_dalek::{Signer, SigningKey};
use reeflat_contract::{Fault, Reading, account::AccountSummary};
use reeflat_core::{
    Space,
    maintenance::Event,
    plugin::{Approval, Package},
};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::tempdir;

fn install(folder: &Path, kind: &str, payload: Value) {
    let key = SigningKey::from_bytes(&[7; 32]);
    let payload = payload.to_string();
    let signature = key.sign(payload.as_bytes()).to_bytes().to_vec();
    fs::write(folder.join("publisher.pub"), key.verifying_key().as_bytes()).unwrap();
    fs::write(
        folder.join(format!("{kind}.json")),
        json!({"payload":payload,"signature":signature}).to_string(),
    )
    .unwrap();
}

#[test]
fn short_clean_restarts_then_two_crashes_only_disable_external_packages() {
    let folder = tempdir().unwrap();
    let root = folder.path();
    install(root, "plugin", json!({"native":"trusted","web":"trusted"}));
    install(root, "theme", json!({"accent":"#224466"}));
    for _ in 0..3 {
        let space = Space::open(root).unwrap();
        assert!(!space.begin_boot(None).unwrap());
        space.clean_exit().unwrap();
    }
    for _ in 0..2 {
        let space = Space::open(root).unwrap();
        assert!(!space.begin_boot(None).unwrap());
    }
    let mut space = Space::open(root).unwrap();
    assert!(space.begin_boot(None).unwrap());
    assert!(matches!(
        space.plugin(root, Approval::Provisioned),
        Err(Fault::Busy)
    ));
    assert!(matches!(
        space.theme(root, Approval::Provisioned),
        Err(Fault::Busy)
    ));
    space
        .run_job(&Reading {
            id: "book".into(),
            title: "book".into(),
            day: "2026-12-19".into(),
            minutes: 7,
        })
        .unwrap();
    assert_eq!(space.outgoing().unwrap().len(), 3);
    assert_eq!(space.plugin_summary().unwrap(), 7);
    let peer_root = tempdir().unwrap();
    let mut peer = Space::open(peer_root.path()).unwrap();
    peer.merge_ops(&space.outgoing().unwrap()).unwrap();
    assert_eq!(peer.plugin_summary().unwrap(), 7);
    peer.run_job(&Reading {
        id: "peer".into(),
        title: "peer".into(),
        day: "2026-12-19".into(),
        minutes: 2,
    })
    .unwrap();
    space.merge_ops(&peer.outgoing().unwrap()).unwrap();
    assert_eq!(space.plugin_summary().unwrap(), 9);
    assert!(space.safe_mode().unwrap());
    let export = root.join("export");
    space.export(&export).unwrap();
    Space::verify_export(&export).unwrap();
    space.clean_exit().unwrap();
    drop(space);
    let space = Space::open(root).unwrap();
    assert!(!space.begin_boot(Some(false)).unwrap());
    assert!(space.provisioned_plugin(root).is_ok());
    space.clean_exit().unwrap();
}

#[test]
fn local_trust_is_bound_to_kind_publisher_and_package() {
    let folder = tempdir().unwrap();
    let root = folder.path();
    let space = Space::open(root).unwrap();
    install(root, "plugin", json!({"native":"a","web":"b"}));
    let Package::Pending(first) = space.plugin(root, Approval::Check).unwrap() else {
        panic!()
    };
    assert!(matches!(
        space.plugin(root, Approval::Confirm(&first)),
        Ok(Package::Trusted(_))
    ));
    drop(space);
    let space = Space::open(root).unwrap();
    assert!(matches!(
        space.plugin(root, Approval::Check),
        Ok(Package::Trusted(_))
    ));
    install(root, "plugin", json!({"native":"a","web":"changed"}));
    let Package::Pending(second) = space.plugin(root, Approval::Confirm(&first)).unwrap() else {
        panic!()
    };
    assert_ne!(first, second);
    assert!(space.provisioned_plugin(root).is_err());
    assert!(matches!(
        space.plugin(root, Approval::Confirm(&second)),
        Ok(Package::Trusted(_))
    ));
    let path = root.join("plugin.json");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("changed", "tampered"),
    )
    .unwrap();
    assert!(space.plugin(root, Approval::Check).is_err());
    install(root, "theme", json!({"accent":"#234abc"}));
    let Package::Pending(theme) = space.theme(root, Approval::Confirm(&first)).unwrap() else {
        panic!()
    };
    assert!(matches!(
        space.theme(root, Approval::Confirm(&theme)),
        Ok(Package::Trusted(_))
    ));
    assert!(matches!(
        space.theme(root, Approval::Check),
        Ok(Package::Trusted(_))
    ));
    install(root, "theme", json!({"accent":"#112233"}));
    assert!(matches!(
        space.theme(root, Approval::Check),
        Ok(Package::Pending(_))
    ));
}

#[test]
fn diagnostic_allowlist_drops_untrusted_text_and_rotates() {
    let folder = tempdir().unwrap();
    let mut space = Space::open(folder.path()).unwrap();
    let body = format!(
        "{} {} {} {} {}",
        "Bearer sample-token",
        "Cookie: sid=test",
        ["private", "example.invalid"].join("@"),
        "业务正文",
        ["BEGIN", "PRIVATE KEY"].join(" ")
    );
    space
        .run_job(&Reading {
            id: "hidden".into(),
            title: body.clone(),
            day: "2026-12-19".into(),
            minutes: 11,
        })
        .unwrap();
    let active = &space.manifest().active;
    let local = folder
        .path()
        .join("generations")
        .join(&active.id)
        .join(&active.local);
    let db = rusqlite::Connection::open(local).unwrap();
    db.execute(
        "INSERT INTO cache VALUES('diagnostic-events',?1)",
        [json!([{"message":body}]).to_string().as_bytes()],
    )
    .unwrap();
    let status = AccountSummary::default();
    let output = folder.path().join("diagnostics.json");
    for i in 0..130 {
        if i == 1 {
            space.export_diagnostics(&output, status).unwrap();
            assert!(
                !fs::read_to_string(&output)
                    .unwrap()
                    .contains("sample-token")
            )
        }
        space.record_event(Event::SyncFailed, status).unwrap();
    }
    space.export_diagnostics(&output, status).unwrap();
    let text = fs::read_to_string(output).unwrap();
    for marker in body.split_whitespace() {
        assert!(!text.contains(marker))
    }
    let report: Value = serde_json::from_str(&text).unwrap();
    let events = report["events"].as_array().unwrap();
    assert_eq!(events.len(), 128);
    assert_eq!(events[127]["event"], "diagnostics");
    assert_eq!(events[127]["published"], 3);
}
