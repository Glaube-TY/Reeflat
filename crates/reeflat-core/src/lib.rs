pub mod plugin;
mod workbench;
use reeflat_contract::{Daily, Fault, Reading, Receipt, Request, week_ending};
use rusqlite::{Connection, params};
use std::{fs::File, path::Path};

pub struct Space {
    connection: Connection,
    _lease: File,
}

fn storage<T>(_: T) -> Fault {
    Fault::Storage
}

impl Space {
    pub fn open(directory: &Path) -> Result<Self, Fault> {
        std::fs::create_dir_all(directory).map_err(storage)?;
        let lease = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("space.lock"))
            .map_err(storage)?;
        lease.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => Fault::Busy,
            _ => Fault::Storage,
        })?;
        let connection = Connection::open(directory.join("reading.sqlite")).map_err(storage)?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS reading(
            id TEXT PRIMARY KEY NOT NULL, day TEXT NOT NULL, title TEXT NOT NULL,
            minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440)
        ) STRICT;
        CREATE INDEX IF NOT EXISTS reading_day ON reading(day);
        CREATE TABLE IF NOT EXISTS layout(id INTEGER PRIMARY KEY,revision INTEGER NOT NULL,panels TEXT NOT NULL) STRICT;",
            )
            .map_err(storage)?;
        Ok(Self {
            connection,
            _lease: lease,
        })
    }

    pub fn run_job(&mut self, reading: &Reading) -> Result<String, Fault> {
        reading.validate()?;
        let transaction = self.connection.transaction().map_err(storage)?;
        transaction
            .execute(
                "INSERT INTO reading(id, day, title, minutes) VALUES (?1,?2,?3,?4)
            ON CONFLICT(id) DO NOTHING",
                params![reading.id, reading.day, reading.title, reading.minutes],
            )
            .map_err(storage)?;
        let stored = transaction
            .query_row(
                "SELECT id,day,title,minutes FROM reading WHERE id=?1",
                [&reading.id],
                read_row,
            )
            .map_err(storage)?;
        if &stored != reading {
            return Err(Fault::Conflict);
        }
        transaction.commit().map_err(storage)?;
        Ok(stored.id)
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
            .connection
            .prepare(
                "SELECT id,day,title,minutes FROM reading
             WHERE day BETWEEN ?1 AND ?2 ORDER BY day DESC,rowid DESC",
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
