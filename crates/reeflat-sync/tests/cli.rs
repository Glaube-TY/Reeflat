use std::io::Write;
use std::process::{Command, Stdio};
#[test]
fn explicit_workspace_commands() {
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path();
    let key = dir.join("key");
    std::fs::write(&key, [7; 32]).unwrap();
    std::fs::create_dir(dir.join("settings")).unwrap();
    let run = |action: &str, operation: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_reeflat-space"))
            .env("REEFLAT_SECRET_FILE", &key)
            .env("REEFLAT_SETTINGS", dir.join("settings"))
            .arg(action)
            .arg(dir.join("workspace"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !operation.is_empty() {
            let frame =
                serde_json::json!({"id":"cli","operationId":operation,"format":1,"input":{}});
            child
                .stdin
                .take()
                .unwrap()
                .write_all(frame.to_string().as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    };
    for rejected in ["open", "--api", "replay"] {
        assert!(!run(rejected, "").status.success())
    }
    for action in ["create", "open", "diagnostics", "export", "command"] {
        let output = run(
            action,
            if action == "command" {
                "system.status"
            } else {
                ""
            },
        );
        assert!(
            output.status.success(),
            "{action} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let body = String::from_utf8(output.stdout).unwrap();
        if action == "export" {
            assert!(body.lines().last().unwrap().contains("sha256"))
        }
        if action == "command" {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&body).unwrap()["ok"],
                true
            )
        }
    }
    assert!(!run("create", "").status.success());
    assert!(!run("command", "platform.local-api.read").status.success());
}
