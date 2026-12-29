use super::*;
use crate::loopback::Server;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use reeflat_contract::sha256;
use serde_json::{Value, json};
use std::{cell::Cell, fs};

fn sign(doc: &mut Value, signer: &SigningKey, domain: &str) {
    doc.as_object_mut().unwrap().remove("signature");
    doc["signature"] = json!(
        STANDARD.encode(
            signer
                .sign(format!("reeflat-release-{domain}\n{doc}").as_bytes())
                .to_bytes()
        )
    );
}

fn release(bytes: &[u8]) -> (Value, String, SigningKey, SigningKey) {
    let root = SigningKey::from_bytes(&[34; 32]);
    let signer = SigningKey::from_bytes(&[44; 32]);
    let now = reeflat_contract::now_ms();
    let mut delegation = json!({"keyId":"test","publicKey":STANDARD.encode(signer.verifying_key().as_bytes()),"generation":1,"revoked":false,"validFrom":now-60000,"validUntil":now+300000});
    sign(&mut delegation, &root, "root");
    let mut doc = json!({"series":"reeflat","version":"1.2.10","sequence":2,"channel":"stable","commit":"a".repeat(40),"sourceDirty":false,"publishedAt":now-5000,"expiresAt":now+150000,"notes":"测试","keyId":"test","delegation":delegation,"requiredFeatures":[],"assets":{"windowsSetup":{"filename":"Reeflat_1.2.10_x64-setup.exe","size":bytes.len(),"sha256":sha256(bytes).unwrap()}}});
    sign(&mut doc, &signer, "manifest");
    (
        doc,
        STANDARD.encode(root.verifying_key().as_bytes()),
        signer,
        root,
    )
}

#[test]
fn signed_watermarks_bind_equal_versions_generations_and_channels() {
    let folder = tempfile::tempdir().unwrap();
    let (doc, key, signer, root) = release(&[11; 32]);
    let admit = |value: &Value| {
        Update::rehearsal(
            value.to_string().as_bytes(),
            "stable",
            folder.path(),
            false,
            &key,
        )
    };
    let mut same = doc.clone();
    let installed = reeflat_contract::APP_VERSION;
    same["version"] = json!(installed);
    same["assets"]["windowsSetup"]["filename"] =
        json!(format!("Reeflat_{installed}_x64-setup.exe"));
    assert!(admit(&same).is_err());
    sign(&mut same, &signer, "manifest");
    assert_eq!(admit(&same).unwrap().offer()["phase"], "current");
    assert!(admit(&doc).is_err());
    let mut next = doc.clone();
    next["sequence"] = json!(3);
    sign(&mut next, &signer, "manifest");
    let old = admit(&next).unwrap();
    assert!(admit(&next).is_ok());
    assert!(admit(&same).is_err());
    assert!(
        Update::rehearsal(
            next.to_string().as_bytes(),
            "preview",
            folder.path(),
            false,
            &key
        )
        .is_err()
    );
    let duplicate = next.to_string().replacen('{', "{\"version\":\"x\",", 1);
    assert!(Update::rehearsal(duplicate.as_bytes(), "stable", folder.path(), false, &key).is_err());
    for (field, value) in [
        ("sequence", json!(1)),
        ("requiredFeatures", json!(["unknown"])),
        ("expiresAt", json!(1)),
        ("sourceDirty", json!(true)),
        ("commit", json!("short")),
    ] {
        let mut bad = next.clone();
        bad["sequence"] = json!(4);
        bad[field] = value;
        sign(&mut bad, &signer, "manifest");
        assert!(admit(&bad).is_err(), "{field}");
    }
    let mut revoked = next.clone();
    revoked["sequence"] = json!(4);
    revoked["delegation"]["generation"] = json!(2);
    revoked["delegation"]["revoked"] = json!(true);
    sign(&mut revoked["delegation"], &root, "root");
    sign(&mut revoked, &signer, "manifest");
    assert!(admit(&revoked).is_err());
    revoked["delegation"]["revoked"] = json!(false);
    sign(&mut revoked["delegation"], &root, "root");
    sign(&mut revoked, &signer, "manifest");
    assert!(admit(&revoked).is_ok());
    let mut rollback = next;
    rollback["sequence"] = json!(5);
    sign(&mut rollback, &signer, "manifest");
    assert!(admit(&rollback).is_err());
    assert!(old.refresh(folder.path()).is_err());
    assert!(!manifest::redirect(
        "https://release-assets.githubusercontent.com.bad/"
    ));
    assert_eq!(manifest::feeds("stable").unwrap().len(), 2);
    assert_eq!(manifest::feeds("preview").unwrap().len(), 1);
}

#[test]
fn android_only_release_requires_strict_code_and_installation_floor() {
    let profile = tempfile::tempdir().unwrap();
    let (mut doc, key, signer, _) = release(&[11; 32]);
    let validate = |doc: &Value| {
        Update::rehearsal(
            doc.to_string().as_bytes(),
            "stable",
            profile.path(),
            true,
            &key,
        )
    };
    let installed = reeflat_core::update::ANDROID_VERSION_CODE;
    doc["assets"] = json!({"android":{"filename":"Reeflat_1.2.10_arm64-v8a.apk","packageId":"app.reeflat.mobile","minSdk":26,"abi":"arm64-v8a","size":32,"versionCode":installed,"sha256":sha256(&[11u8;32][..]).unwrap()}});
    sign(&mut doc, &signer, "manifest");
    assert!(validate(&doc).is_err());
    doc["assets"]["android"]["versionCode"] = json!(installed + 1);
    sign(&mut doc, &signer, "manifest");
    let available = validate(&doc).unwrap();
    assert_eq!(available.offer()["phase"], "available");
    assert!(
        Update::rehearsal(
            doc.to_string().as_bytes(),
            "stable",
            profile.path(),
            false,
            &key
        )
        .is_err()
    );
    reeflat_core::update::record_installation(profile.path(), installed + 2).unwrap();
    assert!(available.refresh(profile.path()).is_err());
    assert!(!interrupted(&std::io::ErrorKind::InvalidData.into()));
    assert!(interrupted(&std::io::ErrorKind::TimedOut.into()));
}

#[test]
fn signed_loopback_stream_cancel_tamper_failover_and_explicit_handoff() {
    let bytes = vec![0x51; 384 * 1024];
    let (doc, public, _, _) = release(&bytes);
    let profile = tempfile::tempdir().unwrap();
    let mut tampered = bytes.clone();
    tampered[5000] ^= 1;
    let server = Server::start(vec![
        ("GET /primary-head", 503, vec![]),
        ("GET /manifest", 200, doc.to_string().into_bytes()),
        ("GET /setup", 200, bytes.clone()),
        ("GET /setup", 200, tampered.clone()),
        ("GET /primary", 503, vec![]),
        ("GET /setup", 200, bytes),
    ]);
    let mut lane = "none";
    let raw = fetch_manifest(
        &[
            format!("{}/primary-head", server.origin),
            format!("{}/manifest", server.origin),
        ],
        false,
        &mut "direct",
        &mut lane,
    )
    .unwrap();
    assert_eq!(lane, "github");
    let update = Update::rehearsal(&raw, "stable", profile.path(), false, &public).unwrap();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path();
    let url = format!("{}/setup", server.origin);
    let count = Cell::new(0);
    let request = |cancel: bool| {
        download_from(
            &update,
            folder,
            [&url, "http://127.0.0.1:1/never"],
            (false, &mut "direct", &mut "r2"),
            |_| {},
            || {
                count.set(count.get() + 1);
                cancel && count.get() == 4
            },
        )
    };
    assert!(matches!(request(true), Err(Fault::Busy)));
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    assert!(matches!(request(false), Err(Fault::Integrity)));
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    let mut source = "none";
    let setup = download_from(
        &update,
        folder,
        [&format!("{}/primary", server.origin), &url],
        (false, &mut "direct", &mut source),
        |_| {},
        || false,
    )
    .unwrap();
    assert_eq!(source, "github");
    server.finish();
    assert!(handoff(&setup, folder, false, |_| unreachable!()).is_err());
    assert!(handoff(&setup, folder.parent().unwrap(), true, |_| unreachable!()).is_err());
    let called = Cell::new(false);
    handoff(&setup, folder, true, |path| {
        assert_eq!(path.file_name().unwrap(), "Reeflat_1.2.10_x64-setup.exe");
        called.set(true);
        Ok(())
    })
    .unwrap();
    assert!(called.get());
    fs::write(setup.path(), tampered).unwrap();
    assert_eq!(
        handoff(&setup, folder, true, |_| unreachable!()),
        Err(Fault::Integrity)
    );
}
