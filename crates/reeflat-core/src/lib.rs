pub mod account;
pub mod blob;
mod export;
mod generation;
pub use generation::valid_generation_id;
pub mod maintenance;
pub mod plugin;
pub mod replication;
mod sparse;
pub mod update;
mod workbench;
pub mod workspace;

use generation::Stores;
use reeflat_contract::{Daily, Fault, Hlc, Reading, Receipt, Request, SpaceManifest, week_ending};
use rusqlite::OptionalExtension;
use serde_json::json;
use std::{fs::File, path::PathBuf};

pub struct Space {
    root: PathBuf,
    manifest: SpaceManifest,
    stores: Stores,
    clock: Hlc,
    _lease: File,
    object_lock: std::sync::Arc<std::sync::Mutex<()>>,
}

struct StagingPath(PathBuf);

impl StagingPath {
    fn create(folder: &std::path::Path) -> Result<(Self, File), Fault> {
        let path = folder.join(format!(".{}.stage", reeflat_contract::ordered_id()?));
        let file = File::create_new(&path).map_err(storage)?;
        Ok((Self(path), file))
    }
}

impl Drop for StagingPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn storage<T>(_: T) -> Fault {
    Fault::Storage
}

impl Space {
    pub fn run_job(&mut self, reading: &Reading) -> Result<String, Fault> {
        reading.validate()?;
        let prior = self
            .stores
            .records
            .query_row(
                "SELECT id,day,title,minutes FROM reading WHERE id=?1",
                [&reading.id],
                read_row,
            )
            .optional()
            .map_err(storage)?;
        if let Some(entry) = prior {
            if entry != *reading {
                return Err(Fault::Conflict);
            }
            self.flush_changes()?;
        } else {
            let ops = [
                self.edit(
                    "reading",
                    &reading.id,
                    "day",
                    None,
                    Some(json!(reading.day)),
                )?,
                self.edit(
                    "reading",
                    &reading.id,
                    "title",
                    None,
                    Some(json!(reading.title)),
                )?,
                self.edit(
                    "reading",
                    &reading.id,
                    "minutes",
                    None,
                    Some(json!(reading.minutes)),
                )?,
            ];
            self.merge_ops(&ops)?;
        }
        self.stores
            .local
            .execute(
                "INSERT INTO jobs VALUES(?1,'done') ON CONFLICT DO NOTHING",
                [&reading.id],
            )
            .map_err(storage)?;
        Ok(reading.id.clone())
    }

    pub fn execute(&mut self, request: Request) -> Result<Receipt, Fault> {
        let week = match request {
            Request::Week { end } => week_ending(&end)?,
            Request::Record { reading } => {
                let interval = week_ending(&reading.day)?;
                self.run_job(&reading)?;
                interval
            }
        };
        let mut query = self
            .stores.records
            .prepare(
                "SELECT id,day,title,minutes FROM reading
             WHERE day BETWEEN ?1 AND ?2 ORDER BY day DESC,wall_ms DESC,logical DESC,node_id DESC,id DESC",
            )
            .map_err(storage)?;
        let records = query
            .query_map([&week[0], &week[6]], read_row)
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let mut days = week.map(|day| Daily { day, minutes: 0 });
        for record in &records {
            days.iter_mut()
                .find(|daily| daily.day == record.day)
                .ok_or(Fault::Storage)?
                .minutes += u64::from(record.minutes);
        }
        Ok(Receipt {
            records,
            days: days.into(),
        })
    }

    pub fn dispatch(&mut self, message: &str) -> String {
        if let Ok(request) = serde_json::from_str(message) {
            serde_json::to_string(&self.execute(request)).expect("serializable receipt")
        } else {
            serde_json::to_string(&self.workbench(message)).expect("serializable workbench")
        }
    }
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Reading> {
    Ok(Reading {
        id: row.get(0)?,
        day: row.get(1)?,
        title: row.get(2)?,
        minutes: row.get(3)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn each_connection_uses_the_space_policy() {
        let root = tempdir().unwrap();
        std::fs::write(root.path().join("space.lock"), b"stale").unwrap();
        let space = Space::open(root.path()).unwrap();
        for store in [
            &space.stores.meta,
            &space.stores.records,
            &space.stores.sync,
            &space.stores.local,
        ] {
            for (name, expected) in [
                ("journal_mode", "wal"),
                ("foreign_keys", "1"),
                ("synchronous", "2"),
                ("busy_timeout", "5000"),
                ("quick_check", "ok"),
            ] {
                let actual: String = store
                    .pragma_query_value(None, name, |row| {
                        if let Ok(number) = row.get::<_, i64>(0) {
                            Ok(number.to_string())
                        } else {
                            row.get(0)
                        }
                    })
                    .unwrap();
                assert_eq!(actual, expected);
            }
        }
    }

    fn sample() -> Reading {
        Reading {
            id: "job-1".into(),
            day: "2026-12-19".into(),
            title: "海底两万里".into(),
            minutes: 25,
        }
    }

    #[test]
    fn exclusive_reopen_and_week_boundary() {
        let root = tempdir().unwrap();
        let mut space = Space::open(root.path()).unwrap();
        assert!(matches!(Space::open(root.path()), Err(Fault::Busy)));
        for (id, day) in [
            ("a", "12"),
            ("b", "13"),
            ("c", "19"),
            ("d", "19"),
            ("e", "20"),
        ] {
            space
                .execute(Request::Record {
                    reading: Reading {
                        id: id.into(),
                        day: format!("2026-12-{day}"),
                        ..sample()
                    },
                })
                .unwrap();
        }
        drop(space);
        let mut reopened = Space::open(root.path()).unwrap();
        let week = reopened
            .execute(Request::Week { end: sample().day })
            .unwrap();
        assert_eq!(week.records.len(), 3);
        assert_eq!(week.records[0].title, "海底两万里");
        assert_eq!(
            week.days
                .iter()
                .map(|daily| daily.minutes)
                .collect::<Vec<_>>(),
            [25, 0, 0, 0, 0, 0, 50]
        );
    }

    #[test]
    fn headless_retry_returns_same_id_and_rejects_different_payload() {
        let root = tempdir().unwrap();
        let first = Space::open(root.path())
            .unwrap()
            .run_job(&sample())
            .unwrap();
        let mut space = Space::open(root.path()).unwrap();
        assert_eq!(space.run_job(&sample()).unwrap(), first);
        assert_eq!(
            space.run_job(&Reading {
                minutes: 1,
                ..sample()
            }),
            Err(Fault::Conflict)
        );
        assert_eq!(
            space.run_job(&Reading {
                minutes: 0,
                ..sample()
            }),
            Err(Fault::Invalid)
        );
        assert_eq!(space.dispatch("{}"), r#"{"Err":"invalid"}"#);
        let week = space.execute(Request::Week { end: sample().day }).unwrap();
        assert_eq!(week.records, [sample()]);
    }
}
