use super::*;
#[derive(Clone, Default, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StartupSnapshot {
    pub received_bytes: u64,
    pub applied_records: u64,
    pub last_progress_at_ms: i64,
    pub slow: bool,
    pub upstream: String,
    pub instance: String,
    pub space_context: String,
    pub attempt: String,
    pub stage: String,
    pub actions: Vec<String>,
    pub progress: u8,
    pub error_category: String,
}
pub struct Startup {
    pub state: StartupSnapshot,
    required: bool,
    waiting: bool,
    cancelled: bool,
}
impl Startup {
    pub fn new(instance: &str, space_context: &str) -> Self {
        Self {
            state: StartupSnapshot {
                instance: instance.into(),
                space_context: space_context.into(),
                attempt: space_context.into(),
                ..Default::default()
            },
            required: true,
            waiting: false,
            cancelled: false,
        }
    }
    fn phase(&mut self, stage: &str, ms: i64, actions: &[&str]) {
        self.state.stage = stage.into();
        self.state.actions = actions.iter().map(|s| s.to_string()).collect();
        self.state.last_progress_at_ms = ms;
        self.state.slow = false
    }
    pub fn begin(&mut self, required: bool, ms: i64) {
        self.required = required;
        self.waiting = false;
        self.cancelled = false;
        self.state.received_bytes = 0;
        self.state.applied_records = 0;
        self.state.upstream = "checking".into();
        self.state.error_category.clear();
        self.phase("probe", ms, &[])
    }
    pub fn claim(&mut self, ms: i64) -> Result<()> {
        require(self.state.stage == "probe", CONFLICT)?;
        self.phase("sync", ms, &[]);
        Ok(())
    }
    pub fn advance(&mut self, stage: &str, received: u64, applied: u64, ms: i64) -> Result<()> {
        require(
            matches!(self.state.stage.as_str(), "sync" | "verify" | "publish")
                && matches!(stage, "" | "sync" | "verify" | "publish"),
            CONFLICT,
        )?;
        self.state.received_bytes += received;
        self.state.applied_records += applied;
        if !stage.is_empty() && stage != self.state.stage {
            self.phase(stage, ms, &[])
        } else if received > 0 || applied > 0 {
            self.state.last_progress_at_ms = ms;
            self.state.slow = false
        }
        Ok(())
    }
    fn drain(&mut self, ms: i64, skip: bool) {
        if skip {
            self.state.upstream = "deferred".into()
        } else {
            self.state.error_category = "timeout".into()
        }
        self.phase("draining", ms, &[]);
        self.cancelled = true
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }
    pub fn tick(&mut self, ms: i64) {
        let elapsed = ms.saturating_sub(self.state.last_progress_at_ms);
        match self.state.stage.as_str() {
            "probe" => {
                if !self.waiting && !self.required {
                    if elapsed >= 5000 {
                        return self.drain(ms, true);
                    }
                    if elapsed >= 1000 && self.state.actions.is_empty() {
                        self.state.actions = vec!["skip".into(), "wait".into()]
                    }
                }
            }
            "sync" | "verify" => (),
            "draining" => {
                if elapsed >= 10000 {
                    self.state.error_category = "drain".into();
                    self.phase("failed", ms, &["restart", "safe", "close"])
                }
                return;
            }
            _ => return,
        }
        if elapsed >= 30000 {
            self.drain(ms, false)
        } else if elapsed >= 10000 {
            self.state.slow = true
        }
    }
    pub fn action(
        &mut self,
        instance: &str,
        space: &str,
        attempt: &str,
        action: &str,
        ms: i64,
    ) -> Result<()> {
        require(
            !instance.is_empty()
                && instance == self.state.instance
                && space == self.state.space_context
                && attempt == self.state.attempt
                && self.state.actions.iter().any(|a| a == action),
            CONFLICT,
        )?;
        match action {
            "skip" => self.drain(ms, true),
            "wait" => {
                self.waiting = true;
                self.state.actions = vec!["skip".into()]
            }
            "choose" => self.phase("choosing", ms, &[]),
            "retry" | "local" => {
                if action == "retry" {
                    self.state.attempt = id()?
                } else {
                    self.state.upstream = "deferred".into()
                }
                self.phase("resuming", ms, &[])
            }
            _ => (),
        }
        Ok(())
    }
    pub fn finish(&mut self, ms: i64, safe_point: bool, verified: bool) -> Result<()> {
        require(
            safe_point
                && matches!(
                    self.state.stage.as_str(),
                    "probe" | "sync" | "verify" | "publish" | "draining" | "resuming"
                ),
            CONFLICT,
        )?;
        if !verified && (self.required || self.state.upstream != "deferred") {
            self.state.upstream = "pending".into();
            if self.required {
                self.phase("joinFailed", ms, &["retry", "choose", "close"])
            } else {
                self.phase("syncFailed", ms, &["retry", "local", "close"])
            }
            return Err(MISSING);
        }
        if verified {
            self.state.upstream = "current".into()
        }
        self.phase("ready", ms, &["restart", "safe", "close"]);
        self.state.progress = 100;
        Ok(())
    }
}
