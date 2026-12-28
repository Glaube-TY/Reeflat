use super::*;
use std::net::{TcpListener as Probe, TcpStream};

#[test]
fn dual_mode_health_and_drain() -> Result<()> {
    let area = tempfile::tempdir()?;
    let path = area.path();
    std::fs::write(path.join("volume"), [7; 32])?;
    std::fs::write(path.join("token"), "t".repeat(44))?;
    std::fs::write(path.join("password"), "p".repeat(44))?;
    std::fs::write(
        path.join("keys"),
        r#"{"minGeneration":1,"keys":[{"keyId":"test","purpose":"account-entitlement","algorithm":"Ed25519","publicKey":"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo","status":"active","generation":1}]}"#,
    )?;
    std::fs::create_dir(path.join("web"))?;
    std::fs::write(path.join("web/index.html"), "workbench")?;
    std::fs::write(
        path.join("inventory.json"),
        serde_json::to_vec(
            &serde_json::json!({"index.html":reeflat_contract::sha256("workbench".as_bytes())?}),
        )?,
    )?;
    for mode in ["--workbench", "--hub"] {
        let service = Probe::bind("127.0.0.1:0")?;
        let mut child = std::process::Command::new(env::current_exe()?);
        child
            .args(["--exact", "modes::isolated_service", "--nocapture"])
            .env("TEST_SERVICE", mode)
            .env_remove("REEFLAT_SPACE")
            .env("REEFLAT_BIND", service.local_addr()?.to_string())
            .env("REEFLAT_ORIGIN", "http://127.0.0.1")
            .env("REEFLAT_API", "1")
            .env("REEFLAT_HUB", "1")
            .env("REEFLAT_ACCOUNT", "test")
            .env("REEFLAT_EPOCH", "018bcfe5-6800-7000-8000-000000000001")
            .env("REEFLAT_SETTINGS", path.join(mode))
            .env("REEFLAT_WEB", path.join("web"))
            .env("REEFLAT_HUB_STORE", path.join("hub"))
            .env("REEFLAT_SECRET_FILE", path.join("volume"))
            .env("REEFLAT_TOKEN_FILE", path.join("token"))
            .env("REEFLAT_PASSWORD_FILE", path.join("password"))
            .env("REEFLAT_ACCOUNT_KEYS", path.join("keys"));
        if mode == "--workbench" {
            child.env("REEFLAT_SPACE", path.join("workspace"));
        }
        child.env_remove("REEFLAT_SPACE_ID");
        drop(service);
        assert!(child.status()?.success());
        assert!(
            path.join(if mode == "--workbench" {
                "workspace"
            } else {
                "hub"
            })
            .join("database/format-workspace-2")
            .exists()
        );
    }
    Ok(())
}
#[test]
fn isolated_service() -> Result<()> {
    let Ok(mode) = env::var("TEST_SERVICE") else {
        return Ok(());
    };
    let workbench = mode == "--workbench";
    let runtime = tokio::runtime::Runtime::new()?;
    let receipt = PathBuf::from(env::var("REEFLAT_SETTINGS")?).join("volume.receipt");
    assert!(runtime.block_on(serve(vec![mode.clone()])).is_err());
    assert!(!receipt.exists());
    let init = || runtime.block_on(serve(vec![mode.clone(), "--init".into()]));
    if workbench {
        let password = env::var("REEFLAT_PASSWORD_FILE")?;
        for invalid in ["short".to_owned(), format!("{}  \n", "t".repeat(44))] {
            std::fs::write(&password, invalid)?;
            assert!(init().is_err());
            assert!(!receipt.exists());
        }
        std::fs::write(password, "p".repeat(44))?;
        let index = PathBuf::from(env::var("REEFLAT_WEB")?).join("index.html");
        std::fs::write(&index, "tampered")?;
        assert!(init().is_err());
        std::fs::write(index, "workbench")?;
    }
    let key = env::var("REEFLAT_SECRET_FILE")?;
    std::fs::write(&key, "a".repeat(64))?;
    assert!(init().is_err());
    std::fs::write(key, [7; 32])?;
    assert!(!receipt.exists());
    init()?;
    let seal = std::fs::read(&receipt)?;
    init()?;
    assert_eq!(std::fs::read(&receipt)?, seal);
    let job =
        runtime.spawn(async move { serve(vec![mode]).await.map_err(|error| error.to_string()) });
    for _ in 0..2400 {
        if job.is_finished() {
            return Err(format!("early stop {:?}", runtime.block_on(job)?).into());
        }
        if healthcheck().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    healthcheck()?;
    let request = |route: &str| -> Result<String> {
        let mut stream = TcpStream::connect(env::var("REEFLAT_BIND")?)?;
        stream.set_read_timeout(Some(Duration::from_secs(4)))?;
        write!(
            stream,
            "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        )?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    };
    let folder = if workbench {
        "REEFLAT_SPACE"
    } else {
        "REEFLAT_HUB_STORE"
    };
    let manifest = PathBuf::from(env::var(folder)?).join("reeflat.json");
    let original = std::fs::read(&manifest)?;
    std::fs::write(&manifest, "{}")?;
    assert!(healthcheck().is_err());
    std::fs::write(manifest, original)?;
    healthcheck()?;
    std::fs::write(&receipt, "broken")?;
    assert!(request("/health")?.starts_with("HTTP/1.1 503"));
    assert!(healthcheck().is_err());
    std::fs::write(&receipt, seal)?;
    healthcheck()?;
    let entry = request("/")?;
    assert_eq!(entry.contains("workbench"), workbench);
    if workbench {
        assert!(
            entry
                .to_ascii_lowercase()
                .contains("cache-control: no-store")
        );
    }
    assert!(request("/api/catalog")?.starts_with(if workbench {
        "HTTP/1.1 401"
    } else {
        "HTTP/1.1 404"
    }));
    assert!(
        request("/api/sync/capabilities")?.starts_with(if workbench {
            "HTTP/1.1 426"
        } else {
            "HTTP/1.1 401"
        })
    );
    if workbench {
        std::fs::remove_file(PathBuf::from(env::var("REEFLAT_WEB")?).join("index.html"))?;
        assert!(healthcheck().is_err());
    }
    STOP.store(true, Ordering::Release);
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(10), job).await })???;
    assert!(healthcheck().is_err());
    Ok(())
}
