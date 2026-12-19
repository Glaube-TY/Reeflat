use super::*;
use crate::loopback::Server;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
#[test]
fn root_credentials_and_account_transport() {
    use reeflat_core::workspace::SecretProtector;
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
