use super::*;
use crate::loopback::Server;
use base64::{Engine, engine::general_purpose::STANDARD};
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};
use reeflat_contract::sha256;
use std::{cell::Cell, fs};

#[test]
fn minisign_loopback_stream_cancel_tamper_and_explicit_handoff() {
    let signer = SigningKey::from_bytes(&[44; 32]);
    let id = b"test-key";
    let public =
        STANDARD.encode([b"Ed".as_slice(), id, signer.verifying_key().as_bytes()].concat());
    let bytes = vec![0x51; 384 * 1024];
    let digest = sha256(bytes.as_slice()).unwrap();
    let version = "1.2.10";
    let comment = format!(
        "reeflat nsis stable Reeflat_{version}_x64-setup.exe {} {digest}",
        bytes.len()
    );
    let sign = |input: &[u8], comment: &str| {
        let signature = signer.sign(&Blake2b512::digest(input)).to_bytes();
        let packet = STANDARD.encode([b"ED".as_slice(), id, &signature].concat());
        let global = STANDARD.encode(
            signer
                .sign(&[signature.as_slice(), comment.as_bytes()].concat())
                .to_bytes(),
        );
        format!("untrusted comment: test\n{packet}\ntrusted comment: {comment}\n{global}\n")
    };
    let signed = sign(&bytes, &comment);
    let prefix = format!(
        "https://github.com/Glaube-TY/Reeflat/releases/download/v{version}/Reeflat_{version}_"
    );
    let artifact = |suffix: &str| serde_json::json!({"size":bytes.len(),"sha256":digest,"url":format!("{prefix}{suffix}")});
    let setup = artifact("x64-setup.exe");
    let mut apk = artifact("arm64-v8a.apk");
    apk["minSdk"] = 26.into();
    apk["versionCode"] = 1.into();
    apk["packageId"] = "app.reeflat.mobile".into();
    apk["abi"] = "arm64-v8a".into();
    let manifest=serde_json::json!({"version":version,"platforms":{"windows-x86_64":{"url":setup["url"],"signature":STANDARD.encode(signed)}},"reeflat":{"format":"reeflat-release","schema":1,"commit":"a".repeat(40),"channel":"stable","windowsSetup":setup,"windowsPortable":artifact("x64-portable.zip"),"android":apk}}).to_string();
    let valid = |s: &str| reeflat_core::update::manifest::parse(s.as_bytes(), "stable").is_some();
    assert!(valid(&manifest));
    assert!(!valid(&manifest.replacen(
        '{',
        "{\"version\":\"extra\",",
        1
    )));
    for (field, value) in [("size", "268435457"), ("size", "0")] {
        assert!(!valid(&manifest.replace(
            &format!("\"{field}\":{}", bytes.len()),
            &format!("\"{field}\":{value}")
        )));
    }
    for name in [
        "windowsSetup",
        "windowsPortable",
        "android",
        "windows-x86_64",
    ] {
        assert!(!valid(&manifest.replace(name, "missing")))
    }

    let detached = sign(manifest.as_bytes(), "release manifest");
    let mut tampered = bytes.clone();
    tampered[5000] ^= 1;
    let server = Server::start(vec![
        ("GET /manifest", 200, manifest.as_bytes().to_vec()),
        ("GET /setup", 200, bytes.clone()),
        ("GET /setup", 200, tampered.clone()),
        ("GET /setup", 200, bytes),
    ]);
    let response = crate::issuer::transport()
        .get(format!("{}/manifest", server.origin))
        .call()
        .unwrap()
        .body_mut()
        .read_to_vec()
        .unwrap();
    let update = Update::parse(&response, &detached, "stable", &public).unwrap();
    assert!(Update::parse(&response, &detached, "preview", &public).is_err());
    let downgrade = manifest.replace(version, "0.0.1");
    assert!(
        Update::parse(
            downgrade.as_bytes(),
            &sign(downgrade.as_bytes(), "release manifest"),
            "stable",
            &public
        )
        .is_err()
    );
    for other in ["0.0.1", "1.2.11", "1.0.0+build", "0.0.0"] {
        assert!(
            Update::parse(
                manifest.replace(version, other).as_bytes(),
                &detached,
                "stable",
                &public
            )
            .is_err()
        );
    }
    let root = tempfile::tempdir().unwrap();
    let folder = root.path();
    let url = format!("{}/setup", server.origin);
    let count = Cell::new(0);
    assert!(matches!(
        fetch(
            &update,
            folder,
            &url,
            false,
            &mut "direct",
            |_| {},
            || {
                count.set(count.get() + 1);
                count.get() == 4
            }
        ),
        Err(Fault::Busy)
    ));
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    assert!(matches!(
        fetch(
            &update,
            folder,
            &url,
            false,
            &mut "direct",
            |_| {},
            || false
        ),
        Err(Fault::Integrity)
    ));
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    let setup = fetch(
        &update,
        folder,
        &url,
        false,
        &mut "direct",
        |_| {},
        || false,
    )
    .unwrap();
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
