use crate::{Space, storage};
use reeflat_contract::{Fault, account::AccountSummary, now_ms, sha256};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::VecDeque, path::Path};

#[derive(Default, Deserialize, Serialize)]
struct Boot {
    running: bool,
    failures: u8,
    safe: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Startup,
    Shutdown,
    InvalidSignature,
    ApprovalRequired,
    ThirdPartyBlocked,
    Approved,
    Diagnostics,
    SyncFailed,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    at_ms: u64,
    event: Event,
    generation: u64,
    published: u64,
    received: Option<u64>,
    safe: bool,
    account: AccountSummary,
}

impl Space {
    pub(crate) fn local_value<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T, Fault> {
        let bytes: Option<Vec<u8>> = self
            .stores
            .local
            .query_row("SELECT value FROM cache WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(storage)?;
        match bytes {
            Some(content) => serde_json::from_slice(&content).map_err(|_| Fault::Corrupt),
            None => Ok(T::default()),
        }
    }

    pub(crate) fn save_local(&self, key: &str, value: &impl Serialize) -> Result<(), Fault> {
        let bytes = serde_json::to_vec(value).map_err(storage)?;
        self.stores
            .local
            .execute(
                "INSERT OR REPLACE INTO cache(key,value) VALUES(?1,?2)",
                rusqlite::params![key, bytes],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn begin_boot(&self, request: Option<bool>) -> Result<bool, Fault> {
        let mut state: Boot = self.local_value("boot")?;
        if state.running {
            state.failures = state.failures.saturating_add(1)
        }
        if let Some(safe) = request {
            state.safe = safe;
            state.failures = 0;
        } else if state.failures >= 2 {
            state.safe = true
        }
        state.running = true;
        self.save_local("boot", &state)?;
        Ok(state.safe)
    }

    pub fn clean_exit(&self) -> Result<(), Fault> {
        self.save_local(
            "boot",
            &Boot {
                safe: self.safe_mode()?,
                ..Boot::default()
            },
        )
    }

    pub fn safe_mode(&self) -> Result<bool, Fault> {
        Ok(self.local_value::<Boot>("boot")?.safe)
    }

    pub fn record_event(&self, event: Event, account: AccountSummary) -> Result<(), Fault> {
        let mut log: VecDeque<Entry> = self.local_value("diagnostic-events").unwrap_or_default();
        let digest = sha256(self.manifest.active.id.as_bytes())?;
        let received = self
            .stores
            .sync
            .query_row(
                "SELECT MAX(CAST(watermark AS INTEGER)) FROM checkpoints",
                [],
                |row| row.get(0),
            )
            .map_err(storage)?;
        while log.len() >= 128 {
            log.pop_front();
        }
        log.push_back(Entry {
            at_ms: now_ms(),
            event,
            generation: u64::from_str_radix(&digest[..16], 16).map_err(storage)?,
            published: self.head()?.watermark,
            received,
            safe: self.safe_mode()?,
            account,
        });
        self.save_local("diagnostic-events", &log)
    }

    pub fn export_diagnostics(&self, path: &Path, account: AccountSummary) -> Result<(), Fault> {
        self.record_event(Event::Diagnostics, account)?;
        let entries: VecDeque<Entry> = self.local_value("diagnostic-events")?;
        crate::generation::atomic_json(path, &serde_json::json!({"events":entries}))
    }
}
