use super::*;
pub(in crate::workspace::catalog) struct Safety {
    path: PathBuf,
    record: Value,
    attempt: String,
    start: Instant,
    stable: Option<Instant>,
    last: Option<Instant>,
    forced: bool,
    damaged: bool,
}
impl Safety {
    pub(in crate::workspace::catalog) fn begin(root: &Root, options: &Options) -> Result<Self> {
        let s = root.inner.lock().unwrap();
        s.check()?;
        let key = format!(
            "{}\0{}\0{}\0{}",
            options.backend,
            s.g.space_id,
            s.g.device_id,
            s.path.display()
        );
        let path = options
            .settings
            .join(format!(".reeflat-startup-{}.json", digest(key)));
        let mut previous = json!({});
        let mut damaged = false;
        if present(&path)? {
            match read(&path, 16384).and_then(|v| wire::decode_value(&v).map_err(|_| BAD)) {
                Ok(v)
                    if v["startup"].is_boolean()
                        && is_id(string(&v, "instance"))
                        && v["failures"].as_i64().is_some_and(|n| (0..=2).contains(&n)) =>
                {
                    previous = v
                }
                _ => damaged = true,
            }
        }
        let mut failures = number(&previous, "failures");
        if previous["network"] == true || previous["background"] == true {
            failures = 0
        } else if previous["startup"] == true || previous["activation"].is_object() {
            failures = (failures + 1).min(2);
            if previous["activation"]["key"].is_string() {
                previous["suspect"] = previous["activation"].clone()
            }
        }
        let marker = options.settings.join(".reeflat-safe-mode");
        let manual = options.force_safe || present(&marker)?;
        let automatic = damaged || failures >= 2;

        let mut record = json!({"instance":id()?,"startup":true,"failures":failures,"manual":manual,"automatic":automatic});
        if previous["suspect"].is_object() {
            record["suspect"] = previous["suspect"].clone()
        }
        let state = Self {
            path,
            record,
            attempt: id()?,
            start: Instant::now(),
            stable: None,
            last: None,
            forced: options.backend == "docker" && options.force_safe,
            damaged,
        };
        state.save()?;
        Ok(state)
    }
    fn save(&self) -> Result<()> {
        if self.damaged {
            return Ok(());
        }
        let bytes = encode(&self.record)?;
        if present(&self.path)? {
            replace(&self.path, &bytes)
        } else {
            write_new(&self.path, &bytes)
        }
    }
    pub(in crate::workspace::catalog) fn safe(&self) -> bool {
        self.record["manual"] == true || self.record["automatic"] == true
    }
    pub(super) fn suspect(&self) -> &Value {
        &self.record["suspect"]
    }
    pub(super) fn mark(&mut self, b: Option<&Package>) -> Result<()> {
        self.record["activation"] = match b {
            Some(p) => {
                json!({"attempt":self.attempt,"key":p.key(),"digest":p.digest,"stage":"activation"})
            }
            None => Value::Null,
        };
        self.save()
    }
    pub(in crate::workspace::catalog) fn timeout(&mut self, now: Instant) -> Result<()> {
        if now.duration_since(self.start) >= Duration::from_secs(45)
            && self.record["timedOut"] != true
            && (self.record["startup"] == true || self.record["activation"].is_object())
            && self.record["network"] != true
            && self.record["background"] != true
        {
            self.record["timedOut"] = json!(true);
            self.save()?
        }
        Ok(())
    }
    fn pulse(&mut self, now: Instant) -> Result<()> {
        if self
            .last
            .is_none_or(|t| now.duration_since(t) > Duration::from_secs(6))
        {
            self.stable = Some(now)
        }
        self.last = Some(now);
        if now.duration_since(self.stable.unwrap()) >= Duration::from_secs(8) {
            self.record["activation"] = Value::Null;
            self.record["startup"] = json!(false);
            self.record["failures"] = json!(0);
            self.save()?
        }
        Ok(())
    }
    pub(super) fn status(
        &mut self,
        h: &Host,
        op: &str,
        v: &Value,
        browser_session: bool,
    ) -> Result<Value> {
        if !browser_session || op != "platform.safety.read" {
            self.timeout(Instant::now())?;
        }
        match op {
            "platform.safety.read" => require(shape(v, "", ""), INVALID)?,
            "platform.safety.heartbeat" => {
                require(
                    shape(v, "instance attempt stage", "")
                        && !string(v, "instance").is_empty()
                        && !string(v, "attempt").is_empty()
                        && matches!(string(v, "stage"), "shell" | "active" | "interactive"),
                    INVALID,
                )?;
                require(
                    v["instance"] == self.record["instance"] && v["attempt"] == h.context,
                    CONFLICT,
                )?;
                if h.options.backend != "docker" {
                    require(self.record["timedOut"] != true, CONFLICT)?;
                    if v["stage"] == "shell" {
                        self.record["background"] = json!(false);
                        if self.record["startup"] == true {
                            self.record["startup"] = json!(false);
                            self.record["activation"] =
                                json!({"attempt":self.record["instance"],"stage":"restore"});
                        }
                        self.save()?
                    } else {
                        self.pulse(Instant::now())?
                    }
                }
            }
            "platform.safety.startup" => {
                require(
                    shape(v, "spaceContext", "instance attempt action")
                        && !string(v, "spaceContext").is_empty()
                        && ["instance", "attempt", "action"]
                            .iter()
                            .all(|key| v.get(key).is_none_or(Value::is_string))
                        && v["action"] != "close",
                    INVALID,
                )?;
            }
            _ => return Err(INVALID),
        }
        let failed = self.record["timedOut"] == true;
        let mut snapshot = json!({
            "instance":self.record["instance"], "spaceContext":h.context, "attempt":h.context,
            "stage":if failed {"failed"} else {"ready"}, "actions":["restart","safe","close"],
            "receivedBytes":0,"appliedRecords":0,"lastProgressAtMs":0,"slow":false,"upstream":"",
            "progress":if failed {0} else {4},"errorCategory":if failed {"startup"} else {""}
        });
        if op != "platform.safety.startup" {
            snapshot["context"] = self.record["instance"].clone();
            snapshot["trusted"] = json!(h.trusted.load(Ordering::Acquire));
            snapshot["safeMode"] = json!(self.safe());
            snapshot["forced"] = json!(self.forced);
            snapshot["automatic"] = self.record["automatic"].clone();
            snapshot["failures"] = self.record["failures"].clone();
            snapshot["starting"] = self.record["startup"].clone();
            snapshot["activating"] = json!(self.record["activation"].is_object());
            snapshot["timedOut"] = json!(failed);
        }
        Ok(snapshot)
    }
    pub(in crate::workspace::catalog) fn finish(&mut self) {
        self.record["startup"] = json!(false);
        self.record["activation"] = Value::Null;
        let _ = self.save();
    }
}
impl Host {
    pub fn confirm_update(&self) -> Option<(&'static str, &'static str)> {
        let safety = self.safety.lock().ok()?;
        if safety.record["timedOut"] == true
            || safety.record["startup"] != false
            || safety.record["activation"].is_object()
            || safety.last?.checked_duration_since(safety.stable?)? < Duration::from_secs(8)
        {
            return None;
        }
        if safety.safe() {
            return Some((
                if safety.record["automatic"] == true {
                    "safe_mode_automatic"
                } else {
                    "safe_mode_manual"
                },
                "protected",
            ));
        }
        drop(safety);
        let protection = match self.root.release_pre_update(true, false) {
            Ok(()) => "released",
            Err(crate::workspace::CONFLICT) => "pending",
            Err(_) => "protected",
        };
        Some(("verified", protection))
    }
    pub fn launch_interruption(&self, background: bool, network: bool) -> Result<()> {
        let mut s = self.safety.lock().unwrap();
        s.record["background"] = json!(background);
        s.record["network"] = json!(network);
        s.stable = None;
        s.last = None;
        s.start = Instant::now();
        s.save()
    }
    pub fn request_safe_mode(&self, enabled: bool) -> Result<()> {
        require(!self.safety.lock().unwrap().forced, DENIED)?;
        let path = self.options.settings.join(".reeflat-safe-mode");
        match (enabled, present(&path)?) {
            (true, false) => write_new(&path, &[]),
            (false, true) => {
                require(read(&path, 0)?.is_empty(), BAD)?;
                fs::remove_file(path)?;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
#[test]
fn launch_boundaries() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("launch");
    let start = Instant::now();
    let mut safety = Safety {
        path,
        record: json!({"startup":true,"failures":1}),
        attempt: id()?,
        start,
        stable: None,
        last: None,
        forced: false,
        damaged: false,
    };
    for seconds in [0, 6, 13, 19] {
        safety.pulse(start + Duration::from_secs(seconds))?;
        assert_eq!(safety.record["startup"], true)
    }
    safety.pulse(start + Duration::from_secs(21))?;
    assert_eq!(safety.record["failures"], 0);
    safety.record["startup"] = json!(true);
    safety.timeout(start + Duration::from_secs(44))?;
    assert!(safety.record["timedOut"].is_null());
    safety.timeout(start + Duration::from_secs(45))?;
    assert_eq!(safety.record["timedOut"], true);
    Ok(())
}

#[test]
fn startup_confirmation_requires_stable_heartbeat_and_new_snapshot() -> Result<()> {
    let (parent, _proof, root) = crate::workspace::tests::create()?;
    let root = Arc::new(root);
    let settings = parent.path().join("settings");
    fs::create_dir(&settings)?;
    let host = Host::new(
        root.clone(),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )?;
    let pin = root.ensure_pre_update(reeflat_contract::APP_VERSION)?;
    assert_eq!(host.confirm_update(), None);
    {
        let mut safety = host.safety.lock().unwrap();
        let start = Instant::now();
        for delay in [0, 4, 8] {
            safety.pulse(start + Duration::from_secs(delay))?
        }
        safety.record["automatic"] = json!(true);
    }
    assert_eq!(
        host.confirm_update(),
        Some(("safe_mode_automatic", "protected"))
    );
    host.safety.lock().unwrap().record["automatic"] = json!(false);
    host.safety.lock().unwrap().record["manual"] = json!(true);
    assert_eq!(
        host.confirm_update(),
        Some(("safe_mode_manual", "protected"))
    );
    host.safety.lock().unwrap().record["manual"] = json!(false);
    assert_eq!(host.confirm_update(), Some(("verified", "pending")));
    assert_eq!(root.snapshots()?.2, pin.id);
    std::thread::sleep(Duration::from_secs(1));
    root.inner.lock().unwrap().changed();
    root.rotate_snapshots()?;
    assert!(root.snapshots()?.2.is_empty());
    assert_eq!(host.confirm_update(), Some(("verified", "released")));
    host.close();
    Ok(())
}
