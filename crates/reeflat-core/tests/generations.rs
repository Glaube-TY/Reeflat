use reeflat_contract::{Fault, Reading, SpaceManifest, sha256};
use reeflat_core::Space;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use tempfile::tempdir;

fn current(root: &Path) -> (SpaceManifest, PathBuf) {
    let manifest: SpaceManifest =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
    let folder = root.join("generations").join(&manifest.active.id);
    (manifest, folder)
}

fn reading(id: &str) -> Reading {
    Reading {
        id: id.into(),
        day: "2026-01-02".into(),
        title: "记录".into(),
        minutes: 15,
    }
}

#[test]
fn recovery_skips_damaged_history_and_archives_original_bytes() {
    let root = tempdir().unwrap();
    let path = root.path();
    let mut space = Space::open(path).unwrap();
    space.run_job(&reading("first")).unwrap();
    space.checkpoint().unwrap();
    space.run_job(&reading("second")).unwrap();
    space.checkpoint().unwrap();
    drop(space);
    let (manifest, folder) = current(path);
    let failed = folder.join(&manifest.active.data);
    fs::write(&failed, b"damaged").unwrap();
    let digest = sha256(File::open(&failed).unwrap()).unwrap();
    let prior = &manifest.history[0];
    let prior_sync = path.join("generations").join(&prior.id).join(&prior.sync);
    Connection::open(prior_sync)
        .unwrap()
        .execute("DROP TABLE checkpoints", [])
        .unwrap();
    let mut recovered = Space::open(path).unwrap();
    assert_eq!(recovered.plugin_summary().unwrap(), 15);
    assert_eq!(recovered.manifest().history, &manifest.history[1..]);
    assert_ne!(recovered.manifest().active.id, manifest.active.id);
    let archive = path.join("quarantine").join(&manifest.active.id);
    assert_eq!(
        sha256(File::open(archive.join(&manifest.active.data)).unwrap()).unwrap(),
        digest
    );
    let report: Value =
        serde_json::from_slice(&fs::read(archive.join("evidence.json")).unwrap()).unwrap();
    assert_eq!(report["sha256"][&manifest.active.data], digest);
    let (next, folder) = current(path);
    let local = Connection::open(folder.join(next.active.local)).unwrap();
    assert_eq!(
        local
            .query_row(
                "SELECT count(*) FROM audit WHERE event='restore'",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
        2
    );
    recovered.run_job(&reading("third")).unwrap();
    drop(recovered);
    assert_eq!(Space::open(path).unwrap().plugin_summary().unwrap(), 30);
}

#[test]
fn missing_history_requires_an_explicit_rebuild() {
    let root = tempdir().unwrap();
    let path = root.path();
    drop(Space::open(path).unwrap());
    assert!(matches!(Space::rebuild(path), Err(Fault::Conflict)));
    let (manifest, folder) = current(path);
    fs::write(folder.join(&manifest.active.meta), vec![0; 4096]).unwrap();
    for _ in 0..2 {
        assert!(matches!(Space::open(path), Err(Fault::RecoveryRequired)));
        assert_eq!(current(path).0, manifest);
    }
    let rebuilt = Space::rebuild(path).unwrap();
    assert_ne!(rebuilt.manifest().active.id, manifest.active.id);
    assert_eq!(rebuilt.manifest().space_id, manifest.space_id);
    assert!(rebuilt.rows().unwrap().is_empty());
    assert!(
        path.join("quarantine")
            .join(manifest.active.id)
            .join(manifest.active.meta)
            .exists()
    );
}

#[test]
fn manifest_is_authoritative_and_cannot_escape_the_space() {
    let root = tempdir().unwrap();
    let path = root.path();
    let mut space = Space::open(path).unwrap();
    space.run_job(&reading("one")).unwrap();
    drop(space);
    let (mut manifest, folder) = current(path);
    fs::rename(
        folder.join(&manifest.active.data),
        folder.join("renamed.db"),
    )
    .unwrap();
    manifest.active.data = "renamed.db".into();
    let pointer = path.join("manifest.json");
    fs::write(&pointer, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(Space::open(path).unwrap().plugin_summary().unwrap(), 15);
    manifest.active.data = "../other.db".into();
    fs::write(&pointer, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(matches!(Space::open(path), Err(Fault::Integrity)));
    assert!(!path.join("quarantine").exists());
}

#[test]
fn prior_workbench_is_imported_once_without_modification() {
    let root = tempdir().unwrap();
    let source = root.path().join("reading.sqlite");
    let original = Connection::open(&source).unwrap();
    original
        .execute_batch(
            r#"CREATE TABLE reading(id,day,title,minutes);
    INSERT INTO reading VALUES('n2','2026-01-02','阅读',19);
    CREATE TABLE layout(id,revision,panels);
    INSERT INTO layout VALUES(1,8,'[{"x":3,"y":9,"zoom":95},{"x":8,"y":23,"zoom":100}]');"#,
        )
        .unwrap();
    drop(original);
    let digest = sha256(File::open(&source).unwrap()).unwrap();
    for _ in 0..2 {
        let mut space = Space::open(root.path()).unwrap();
        assert_eq!(space.plugin_summary().unwrap(), 19);
        assert_eq!(
            space.workbench(r#"{"op":"layout"}"#).unwrap()["revision"],
            8
        );
        assert_eq!(space.rows().unwrap().len(), 4);
    }
    assert_eq!(digest, sha256(File::open(source).unwrap()).unwrap());
}

#[test]
fn interrupted_change_delivery_repairs_once() {
    let root = tempdir().unwrap();
    let mut space = Space::open(root.path()).unwrap();
    space.run_job(&reading("once")).unwrap();
    drop(space);
    let (manifest, folder) = current(root.path());
    let log = folder.join(&manifest.active.sync);
    Connection::open(&log)
        .unwrap()
        .execute_batch("DELETE FROM outbox; DELETE FROM changes;")
        .unwrap();
    for _ in 0..2 {
        Connection::open(folder.join(&manifest.active.data))
            .unwrap()
            .execute("UPDATE operations SET pending=1", [])
            .unwrap();
        drop(Space::open(root.path()).unwrap());
        assert_eq!(
            Connection::open(&log)
                .unwrap()
                .query_row("SELECT count(*) FROM outbox", [], |row| row
                    .get::<_, u32>(0))
                .unwrap(),
            3
        );
    }
}
