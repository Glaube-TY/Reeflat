use super::{json, release_channel, Value, Version};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

const LIMIT: usize = 65536;
pub(super) const RETENTION: u64 = 14 * 86400000;

fn encode(row: &Value, now: u64) -> Option<String> {
    let stamp = row["ts"].as_u64()?;
    let attempt = row["attemptId"].as_str()?;
    if stamp > now
        || now - stamp > RETENTION
        || !(8..=16).contains(&attempt.len())
        || !attempt.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let fields = &[
        ("platform", "windows"),
        ("edition", "installed portable development"),
        ("event", "check download install verify"),
        ("channel", "stable preview"),
        ("source", "none r2 github"),
        ("route", "none direct proxy"),
        (
            "stage",
            "available current empty ahead unavailable ready handoff verifying cancelled failed restart_required verified incomplete external_change safe_mode",
        ),
        (
            "code",
            "ok update_unavailable upgrade_required update_download_failed update_shutdown_failed update_snapshot_failed update_drain_timeout update_drafts_pending cancelled insufficient_storage update_incomplete safe_mode_automatic safe_mode_manual",
        ),
        ("elapsedBucket", "<500ms <2s <10s >=10s"),
    ];
    let mut clean = json!({"ts":stamp,"attemptId":attempt});
    for (key, choices) in fields {
        let value = row[*key].as_str()?;
        if !choices.split_whitespace().any(|v| v == value) {
            return None;
        }
        clean[*key] = json!(value);
    }
    for key in ["currentVersion", "targetVersion"] {
        if let Some(version) = row.get(key) {
            release_channel(&Version::parse(version.as_str()?).ok()?)?;
            clean[key] = version.clone();
        }
    }
    if &clean != row {
        return None;
    }
    let line = format!("{clean}\n");
    (line.len() <= 512).then_some(line)
}

fn segment(path: &Path, now: u64) -> io::Result<String> {
    let mut bytes = Vec::new();
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Ok(meta) if meta.file_type().is_file() => (),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    fs::File::open(path)?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    let mut clean = String::new();
    if bytes.len() <= LIMIT {
        for line in bytes.split_inclusive(|&c| c == b'\n') {
            if line.len() <= 512 && line.ends_with(b"\n") {
                if let Some(valid) = serde_json::from_slice(line)
                    .ok()
                    .and_then(|row| encode(&row, now))
                {
                    if clean.len() + valid.len() <= LIMIT {
                        clean.push_str(&valid);
                    }
                }
            }
        }
    }
    if bytes != clean.as_bytes() {
        fs::write(path, &clean)?;
    }
    Ok(clean)
}

pub(super) fn journal(directory: &Path, now: u64, row: Option<&Value>) -> io::Result<String> {
    fs::create_dir_all(directory)?;
    let current = directory.join("update-diagnostics.jsonl");
    let backup = directory.join("update-diagnostics.jsonl.1");
    let previous = segment(&backup, now)?;
    let recent = segment(&current, now)?;
    if let Some(record) = row {
        if let Some(line) = encode(record, now) {
            if recent.len() + line.len() > LIMIT {
                fs::rename(&current, &backup)?;
            }
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(current)?
                .write_all(line.as_bytes())?;
        }
        return Ok(String::new());
    }
    let mut lines: Vec<_> = previous
        .lines()
        .chain(recent.lines())
        .rev()
        .take(8)
        .collect();
    lines.reverse();
    Ok(lines.join("\n"))
}

#[test]
fn rotation_revalidates_both_segments() {
    let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&directory).unwrap();
    let now = RETENTION + 2;
    let row = json!({"ts":now,"attemptId":"12abcdef","platform":"windows","edition":"development","channel":"stable","currentVersion":"0.0.4","source":"github","route":"direct","stage":"current","code":"ok","elapsedBucket":"<2s","event":"check"});
    let line = encode(&row, now).unwrap();
    for (stage, code) in [
        ("cancelled", "cancelled"),
        ("failed", "insufficient_storage"),
        ("verifying", "ok"),
    ] {
        let mut event = row.clone();
        event["stage"] = json!(stage);
        event["code"] = json!(code);
        assert!(encode(&event, now).is_some());
    }
    for poison in [
        "/private/fixture.log",
        "Token-secret",
        "https://secret",
        "device-serial",
    ] {
        let mut injected = row.clone();
        injected["code"] = json!(poison);
        assert!(encode(&injected, now).is_none());
        injected = row.clone();
        injected["extra"] = json!(poison);
        assert!(encode(&injected, now).is_none());
        journal(&directory, now, Some(&injected)).unwrap();
        assert!(!directory.join("update-diagnostics.jsonl").exists());
    }
    let current = directory.join("update-diagnostics.jsonl");
    let backup = directory.join("update-diagnostics.jsonl.1");
    let filled = line.repeat(LIMIT / line.len());
    fs::write(&current, &filled).unwrap();
    fs::write(&backup, "{\"url\":\"https://secret\"}\n").unwrap();
    journal(&directory, now, Some(&row)).unwrap();
    assert_eq!(fs::read_to_string(&backup).unwrap(), filled);
    assert_eq!(fs::read_to_string(&current).unwrap(), line);
    fs::write(
        &current,
        format!("{}Token-secret\n{}", line, "x".repeat(513)),
    )
    .unwrap();
    assert_eq!(
        journal(&directory, now, None).unwrap(),
        line.repeat(8).trim_end()
    );
    assert_eq!(fs::read_to_string(&current).unwrap(), line);
    assert!(journal(&directory, now + RETENTION + 1, None)
        .unwrap()
        .is_empty());
    fs::remove_dir_all(directory).unwrap();
}
