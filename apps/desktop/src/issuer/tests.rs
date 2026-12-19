use super::*;
use crate::loopback::Server;

use ed25519_dalek::{Signer, SigningKey};
use reeflat_contract::{Reading, sha256};
use reeflat_core::Space;
use serde_json::Value;

const ACCOUNT: &str = "00112233-4455-7666-8777-8899aa112233";
const DEVICE: &str = "00112233-4455-7666-8777-8899aa112244";
const SPACE: &str = "00112233-4455-7666-8777-8899aa112255";
const KEYS: &str = "GET /api/reeflat/entitlement-key";
const SIGN_IN: &str = "POST /api/reeflat/login";
const GRANTS: &str = "GET /api/reeflat/account/grants";
const PROOF: &str = "POST /api/reeflat/entitlements";

fn key(signer: &SigningKey, generation: u32, status: &str) -> Value {
    let bytes = signer.verifying_key().to_bytes();
    json!({"purpose":"account-entitlement","keyId":format!("reeflat-{}",&sha256(bytes.as_slice()).unwrap()[..32]),
    "publicKey":URL_SAFE_NO_PAD.encode(bytes),"status":status,"algorithm":"Ed25519","generation":generation})
}

fn ring(minimum: u32, keys: Vec<Value>) -> Vec<u8> {
    json!({"minGeneration":minimum,"keys":keys})
        .to_string()
        .into_bytes()
}

fn claims(signer: &SigningKey) -> Value {
    json!({"proofVersion":1,"issuer":ISSUER,"capability":SYNC_CAPABILITY,"keyId":key(signer,1,"active")["keyId"],"deviceId":DEVICE,"entitlementId":DEVICE,"accountId":ACCOUNT,"dataSpaceId":SPACE,"issuedAt":1704067200})
}

fn sign(signer: &SigningKey, ticket: &Value) -> String {
    let bytes = serde_json::to_vec(ticket).unwrap();
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(&bytes),
        URL_SAFE_NO_PAD.encode(signer.sign(&bytes).to_bytes())
    )
}

fn login() -> Login {
    Login {
        email: ["tester", "example.invalid"].join("@"),
        password: "fixture".into(),
        installation_key: Some(URL_SAFE_NO_PAD.encode([37; 32])),
        device_id: DEVICE.into(),
        data_space_id: SPACE.into(),
    }
}

fn session(expiry: Option<&str>) -> Vec<u8> {
    json!({"accessToken":"example-access","refreshToken":"example-refresh","accessExpiresAt":"2098-01-01T00:00:00Z","refreshExpiresAt":"2099-01-01T00:00:00Z","account":{"accountId":ACCOUNT,"emailLabel":"masked","membership":if expiry.is_some(){"term"}else{"permanent"},"membershipState":if expiry.is_some(){"term_active"}else{"permanent"},"expiresAt":expiry},"entitlements":[SYNC_CAPABILITY],"redemptionAvailable":false}).to_string().into_bytes()
}

fn grant() -> Vec<u8> {
    json!({"accountId":ACCOUNT,"effectiveAccess":{"selfHostedSync":{"state":"permanent","endsAt":null},"officialCloudHub":{"state":"term_active","endsAt":"2099-01-01T00:00:00Z","purchasable":false}},
        "grants":[{"entitlementKey":"self_hosted_sync","grantType":"permanent","status":"active","startsAt":"2023-01-01T00:00:00Z","endsAt":null},{"entitlementKey":"official_cloud_hub","grantType":"term","startsAt":"2024-01-01T00:00:00Z","endsAt":"2099-01-01T00:00:00Z","status":"active"}],"redemptions":[]}).to_string().into_bytes()
}

fn proof(signer: &SigningKey) -> Vec<u8> {
    json!({"token":sign(signer,&claims(signer)),"capability":SYNC_CAPABILITY,"issuedAt":"2024-01-01T00:00:00.000Z"}).to_string().into_bytes()
}

#[test]
fn issuer_binding_time_signature_and_unknown_kid() {
    let signer = SigningKey::from_bytes(&[21; 32]);
    let mut history = KeyHistory::default();
    history
        .rotate(serde_json::from_slice(&ring(1, vec![key(&signer, 1, "active")])).unwrap())
        .unwrap();
    let binding = Binding {
        account_id: ACCOUNT.into(),
        device_id: DEVICE.into(),
        data_space_id: SPACE.into(),
    };
    let ticket = claims(&signer);
    let mut independent = ticket.clone();
    independent["entitlementId"] = json!("grant+A");
    let valid = sign(&signer, &independent);
    assert!(history.verify(&valid, &binding, 1704067170).is_ok());
    assert!(history.verify(&valid, &binding, 1704067169).is_err());
    for field in [
        "issuer",
        "deviceId",
        "accountId",
        "capability",
        "dataSpaceId",
        "keyId",
    ] {
        let mut wrong = ticket.clone();
        wrong[field] = json!("other");
        assert!(
            history
                .verify(&sign(&signer, &wrong), &binding, 1704067200)
                .is_err()
        );
    }
    assert!(
        history
            .verify(
                &sign(&SigningKey::from_bytes(&[25; 32]), &ticket),
                &binding,
                1704067200
            )
            .is_err()
    );
}

#[test]
fn loopback_rotation_protected_cache_and_offline_matrix() {
    let old = SigningKey::from_bytes(&[21; 32]);
    let new = SigningKey::from_bytes(&[22; 32]);
    let first = ring(1, vec![key(&old, 1, "active")]);
    let both = ring(1, vec![key(&old, 1, "active"), key(&new, 2, "active")]);
    let revoked = ring(1, vec![key(&old, 1, "revoked"), key(&new, 2, "active")]);
    let floor = ring(2, vec![key(&new, 2, "active")]);
    let server = Server::start(vec![
        (SIGN_IN, 200, session(None)),
        (KEYS, 200, first),
        (GRANTS, 200, grant()),
        (PROOF, 200, proof(&old)),
        (KEYS, 200, both.clone()),
        (KEYS, 503, vec![]),
        (KEYS, 200, revoked.clone()),
        (KEYS, 200, both),
        (SIGN_IN, 200, session(None)),
        (KEYS, 200, revoked.clone()),
        (GRANTS, 200, grant()),
        (PROOF, 200, proof(&new)),
        (KEYS, 200, floor.clone()),
        (KEYS, 200, revoked),
        (SIGN_IN, 200, session(Some("2024-02-01T00:00:00Z"))),
        (KEYS, 200, floor.clone()),
        (GRANTS, 200, grant()),
        (PROOF, 200, proof(&new)),
        (SIGN_IN, 200, session(None)),
        (KEYS, 200, floor.clone()),
        (GRANTS, 200, grant()),
        (PROOF, 403, vec![]),
        (SIGN_IN, 200, session(None)),
        (KEYS, 200, floor),
        (GRANTS, 200, grant()),
        (PROOF, 200, proof(&new)),
    ]);
    let root = tempfile::tempdir().unwrap();
    let store = AccountStore {
        origin: format!("{}/api/reeflat", server.origin),
        path: root.path().join("vault"),
    };
    let mut space = Space::open(&root.path().join("space")).unwrap();
    let mut exercise = |state: &str, expected: Access| {
        let status = store.summary();
        assert_eq!(status.self_hosted_sync, expected);
        let serialized = serde_json::to_string(&status).unwrap();
        for secret in [
            ACCOUNT,
            DEVICE,
            "example-access",
            "example-refresh",
            "masked",
        ] {
            assert!(!serialized.contains(secret))
        }
        space
            .run_job(&Reading {
                id: state.into(),
                day: "2026-12-19".into(),
                title: state.into(),
                minutes: 3,
            })
            .unwrap();
        space.checkpoint().unwrap();
        let archive = root.path().join(state);
        space.export(&archive).unwrap();
        Space::verify_export(&archive).unwrap();
        assert!(!space.outgoing().unwrap().is_empty());
    };
    exercise("anonymous", Access::SignedOut);
    store.login(login()).unwrap();
    assert_eq!(store.summary().official_cloud_hub, Access::OnlineOnly);
    let sealed = fs::read(&store.path).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("example-access"));
    assert!(windows_credentials(&sealed, b"unrelated", false).is_err());
    let mut different = login();
    different.device_id = ACCOUNT.into();
    assert_eq!(store.login(different), Err(Fault::Conflict));
    store.refresh_keys().unwrap();
    assert_eq!(store.summary().self_hosted_sync, Access::Verified);
    assert!(store.refresh_keys().is_err());
    exercise("unavailable", Access::Verified);
    store.refresh_keys().unwrap();
    assert_eq!(store.summary().self_hosted_sync, Access::Rejected);
    assert!(store.refresh_keys().is_err());
    assert_eq!(store.summary().self_hosted_sync, Access::Rejected);
    store.login(login()).unwrap();
    assert_eq!(store.summary().self_hosted_sync, Access::Verified);
    store.refresh_keys().unwrap();
    assert!(store.refresh_keys().is_err());
    store.login(login()).unwrap();
    exercise("expired", Access::Expired);
    assert!(store.login(login()).is_err());
    exercise("revoked", Access::SignedOut);
    store.login(login()).unwrap();
    server.finish();
    assert!(store.refresh_keys().is_err());
    exercise("cached-offline", Access::Verified);
}
#[test]
fn root_credentials_and_account_transport() {
    use workspace::SecretProtector;
    let secret = [11; 32];
    let mut sealed = WindowsCredentials.protect("first", &secret).unwrap();
    assert!(!sealed.windows(32).any(|w| w == secret));
    assert_eq!(
        WindowsCredentials.unprotect("first", &sealed).unwrap(),
        secret
    );
    assert!(WindowsCredentials.unprotect("other", &sealed).is_err());
    let last = sealed.len() - 1;
    sealed[last] ^= 1;
    assert!(WindowsCredentials.unprotect("first", &sealed).is_err());
    let server = Server::start(vec![
        ("POST /api/reeflat/login", 401, b"{}".to_vec()),
        ("GET /api/reeflat/account/grants", 500, b"{}".to_vec()),
    ]);
    let http = AccountHttp {
        loopback: Some(server.origin.clone()),
        ..Default::default()
    };
    let header = URL_SAFE_NO_PAD.encode(
        json!({"key":URL_SAFE_NO_PAD.encode([37;32]),"displayName":"Reeflat","platform":"windows"})
            .to_string(),
    );
    let body = json!({"email":"fixture","password":"fixture"}).to_string();
    for (path, installation, access, body, status) in [
        (
            "/api/reeflat/login",
            Some(header.as_str()),
            "",
            Some(body.as_bytes()),
            401,
        ),
        ("/api/reeflat/account/grants", None, "fixture", None, 500),
    ] {
        let reply = http
            .send(AccountRequest {
                path,
                access,
                installation,
                body,
                timeout: Duration::from_secs(3),
            })
            .unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(reply.bytes, b"{}")
    }
    server.finish()
}
