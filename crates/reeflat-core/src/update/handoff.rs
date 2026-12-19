use super::{Value, Version, diagnostics, json, release_channel};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

const NAME: &str = "update-handoff.json";

fn valid(row: &Value, now: u64) -> Option<()> {
    let stamp = row["handedOffAt"].as_u64()?;
    let id = row["attemptId"].as_str()?;
    let from = Version::parse(row["fromVersion"].as_str()?).ok()?;
    let target = Version::parse(row["targetVersion"].as_str()?).ok()?;
    release_channel(&from)?;
    (row.as_object()?.len() == 7
        && row["platform"] == "windows"
        && row["stage"] == "handed_off"
        && row["channel"] == release_channel(&target)?
        && target > from
        && (8..=16).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && stamp > 0
        && stamp <= now
        && now - stamp <= diagnostics::RETENTION)
        .then_some(())
}

pub fn begin(dir: &Path, from: &str, target: &str, channel: &str, now: u64) -> io::Result<()> {
    let attempt = reeflat_contract::ordered_id()
        .map_err(|_| io::Error::other("identity"))?
        .replace('-', "");
    let marker = json!({"attemptId":&attempt[..12],"platform":"windows","fromVersion":from,"targetVersion":target,"channel":channel,"stage":"handed_off","handedOffAt":now});
    valid(&marker, now).ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let pending = dir.join(format!("{attempt}.pending"));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&pending)?;
    let result = (|| {
        file.write_all(marker.to_string().as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, dir.join(NAME))
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    result
}

#[derive(Default)]
pub struct Boot {
    pending: Option<Value>,
    notice: Option<Value>,
}

impl Boot {
    pub fn read(dir: &Path, actual: &str, now: u64, edition: &str) -> Self {
        let path = dir.join(NAME);
        let load = || {
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > 1024 {
                return None;
            }
            let mut bytes = Vec::new();
            fs::File::open(&path)
                .ok()?
                .take(1025)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() > 1024 || bytes.iter().filter(|&&b| b == b':').count() != 7 {
                return None;
            }
            let row: Value = serde_json::from_slice(&bytes).ok()?;
            valid(&row, now)?;
            Some(row)
        };
        let mut boot = Self::default();
        let Some(row) = load() else {
            let _ = fs::remove_file(&path);
            return boot;
        };
        let outcome = if row["fromVersion"] == actual {
            "incomplete"
        } else if row["targetVersion"] == actual {
            "booted"
        } else {
            "external_change"
        };
        boot.pending = Some(row);
        if outcome != "booted" {
            boot.finish(dir, actual, outcome, now, edition);
        }
        boot
    }
    pub fn target(&self) -> Option<String> {
        Some(self.pending.as_ref()?["targetVersion"].as_str()?.to_owned())
    }
    pub fn enrich(&self, state: &mut Value) {
        state["bootPending"] = json!(self.pending.is_some());
        if let Some(notice) = &self.notice {
            state["postUpdate"] = notice.clone();
        }
    }
    pub fn finish(&mut self, dir: &Path, actual: &str, outcome: &str, now: u64, edition: &str) {
        let (stage, code) = match outcome {
            "safe_mode_manual" | "safe_mode_automatic" => ("safe_mode", outcome),
            "incomplete" => ("incomplete", "update_incomplete"),
            "verified" | "external_change" => (outcome, "ok"),
            _ => return,
        };
        let Some(marker) = self.pending.take() else {
            return;
        };
        let _ = fs::remove_file(dir.join(NAME));
        let event = json!({"ts":now,"attemptId":marker["attemptId"],"platform":"windows","edition":edition,
            "channel":marker["channel"],"event":"verify","source":"none","route":"none","elapsedBucket":"<500ms",
            "currentVersion":actual,"targetVersion":marker["targetVersion"],"stage":stage,"code":code});
        let _ = diagnostics::journal(dir, now, Some(&event));
        if outcome != "external_change" {
            self.notice = Some(
                json!({"outcome":outcome,"fromVersion":marker["fromVersion"],"targetVersion":marker["targetVersion"]}),
            );
        }
    }
}

#[test]
fn first_boot_is_version_bound_and_private() {
    let dir = std::env::temp_dir().join(reeflat_contract::ordered_id().unwrap());
    let path = dir.join(NAME);
    let now = diagnostics::RETENTION + 10;
    for outcome in [
        "incomplete",
        "external_change",
        "verified",
        "safe_mode_automatic",
        "safe_mode_manual",
    ] {
        begin(&dir, "0.0.3", "0.0.4", "stable", now).unwrap();
        let actual = match outcome {
            "incomplete" => "0.0.3",
            "external_change" => "0.1.0",
            _ => "0.0.4",
        };
        let mut boot = Boot::read(&dir, actual, now, "development");
        if actual == "0.0.4" {
            assert_eq!(boot.target().as_deref(), Some(actual));
            assert!(path.exists());
            boot.finish(&dir, actual, "", now, "development");
            assert!(path.exists());
            boot.finish(&dir, actual, outcome, now, "development");
        }
        assert!(!path.exists());
        if outcome == "external_change" {
            assert!(boot.notice.is_none())
        } else {
            assert_eq!(boot.notice.unwrap()["outcome"], outcome)
        }
    }
    begin(&dir, "0.0.3", "0.0.4", "stable", 1).unwrap();
    assert!(
        Boot::read(&dir, "0.0.4", now, "development")
            .target()
            .is_none()
    );
    assert!(!path.exists());
    begin(&dir, "0.0.3", "0.0.4", "stable", now).unwrap();
    let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    row["path"] = json!("PRIVATE_CANARY");
    for bytes in [row.to_string(), "{".to_string(), "x".repeat(1025)] {
        fs::write(&path, bytes).unwrap();
        assert!(
            Boot::read(&dir, "0.0.4", now, "development")
                .target()
                .is_none()
        );
        assert!(!path.exists());
    }
    let logs = diagnostics::journal(&dir, now, None).unwrap();
    assert_eq!(logs.lines().count(), 5);
    assert!(!logs.contains("PRIVATE_CANARY"));
    for entry in fs::read_dir(&dir).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap()
    }
    fs::remove_dir(dir).unwrap();
}
