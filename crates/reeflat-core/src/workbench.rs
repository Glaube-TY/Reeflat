use crate::{Space, storage};
use reeflat_contract::Fault;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Panel {
    x: i32,
    y: i32,
    zoom: u16,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Table {
        start: usize,
        descending: bool,
        filter: String,
    },
    Layout,
    Adjust {
        id: String,
        minutes: u32,
    },
    Conflicts,
    Place {
        panels: [Panel; 2],
    },
}

impl Space {
    pub fn workbench(&mut self, message: &str) -> Result<Value, Fault> {
        let action: Action = serde_json::from_str(message).map_err(|_| Fault::Invalid)?;
        match action {
            Action::Conflicts => Ok(json!(self.conflicts()?)),
            Action::Adjust { id, minutes } => {
                let exists: bool = self
                    .stores
                    .records
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM reading WHERE id=?1)",
                        [&id],
                        |row| row.get(0),
                    )
                    .map_err(storage)?;
                if !exists {
                    return Err(Fault::Invalid);
                }
                let op = self.edit("reading", &id, "minutes", None, Some(minutes.into()))?;
                self.merge_ops(&[op])?;
                Ok(json!(minutes))
            }
            Action::Table {
                start,
                descending,
                filter,
            } => {
                if start > 100_000
                    || filter.len() > 6
                    || !filter.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return Err(Fault::Invalid);
                }
                let mut ids: Vec<_> = (1..=100_000)
                    .filter(|id: &u32| filter.is_empty() || id.to_string().contains(&filter))
                    .collect();
                if descending {
                    ids.reverse()
                }
                let total = ids.len();
                let rows: Vec<_> = ids
                    .into_iter()
                    .skip(start)
                    .take(256)
                    .map(|id| json!({"id":id,"minutes":id%120+1,"title":format!("阅读计划 {id}")}))
                    .collect();
                Ok(json!({"start":start,"total":total,"rows":rows}))
            }
            Action::Place { panels } => {
                if !panels.iter().all(Panel::valid) {
                    return Err(Fault::Invalid);
                }
                let revision = self.layout()?["revision"]
                    .as_u64()
                    .ok_or(Fault::Corrupt)?
                    .checked_add(1)
                    .ok_or(Fault::Invalid)?;
                let value = json!({"revision":revision,"panels":panels});
                self.save_layout(value.clone())?;
                Ok(value)
            }
            Action::Layout => self.layout(),
        }
    }

    fn save_layout(&mut self, value: Value) -> Result<(), Fault> {
        let op = self.edit("workbench", "canvas", "layout", None, Some(value))?;
        self.merge_ops(&[op])
    }

    fn layout(&self) -> Result<Value, Fault> {
        let row: Option<String> = self
            .stores
            .records
            .query_row(
                "SELECT value_json FROM attributes WHERE entity_type='workbench'
             AND entity_id='canvas' AND attr_key='layout' AND element_id='' AND deleted=0",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        match row {
            Some(encoded) => serde_json::from_str(&encoded).map_err(storage),
            None => Ok(
                json!({"revision":0,"panels":[{"x":14,"y":16,"zoom":100},{"x":146,"y":136,"zoom":100}]}),
            ),
        }
    }

    pub(crate) fn import_workbench(&mut self) -> Result<(), Fault> {
        let path = self.root.join("reading.sqlite");
        if !path.try_exists().map_err(storage)? {
            return Ok(());
        }
        if !std::fs::symlink_metadata(&path).map_err(storage)?.is_file() {
            return Err(Fault::Integrity);
        }
        let original =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(storage)?;
        original
            .execute_batch("PRAGMA trusted_schema=OFF;")
            .map_err(storage)?;
        let mut query = original
            .prepare("SELECT id,day,title,minutes FROM reading ORDER BY rowid")
            .map_err(storage)?;
        for entry in query.query_map([], crate::read_row).map_err(storage)? {
            self.run_job(&entry.map_err(storage)?)?;
        }
        if original.table_exists(None, "layout").map_err(storage)?
            && let Some((revision, encoded)) = original
                .query_row("SELECT revision,panels FROM layout WHERE id=1", [], |row| {
                    Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
                })
                .optional()
                .map_err(storage)?
        {
            let panels: [Panel; 2] = serde_json::from_str(&encoded).map_err(storage)?;
            self.save_layout(json!({"revision":revision,"panels":panels}))?;
        }
        Ok(())
    }

    pub fn plugin_summary(&self) -> Result<u64, Fault> {
        self.stores
            .records
            .query_row("SELECT COALESCE(SUM(minutes),0) FROM reading", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }
}

pub(crate) fn validate_field(op: &reeflat_contract::SparseOp) -> Result<(), Fault> {
    use reeflat_contract::Reading;
    if op.entity_type == "reading" && !Reading::valid_id(&op.entity_id) {
        return Err(Fault::Invalid);
    }
    if op.deleted {
        return Ok(());
    }
    let valid = match (op.entity_type.as_str(), op.attr_key.as_str()) {
        ("reading", "title") => {
            op.element_id.is_none() && op.value.as_str().is_some_and(Reading::valid_title)
        }
        ("reading", "day") => {
            op.element_id.is_none() && op.value.as_str().is_some_and(Reading::valid_day)
        }
        ("reading", "minutes") => {
            op.element_id.is_none() && op.value.as_u64().is_some_and(Reading::valid_minutes)
        }
        ("workbench", "layout") => {
            let panels: [Panel; 2] =
                serde_json::from_value(op.value["panels"].clone()).map_err(|_| Fault::Invalid)?;
            op.element_id.is_none()
                && op.value["revision"].is_u64()
                && panels.iter().all(Panel::valid)
        }
        _ => true,
    };
    if valid { Ok(()) } else { Err(Fault::Invalid) }
}

impl Panel {
    fn valid(&self) -> bool {
        (-4096..=4096).contains(&self.x)
            && (-4096..=4096).contains(&self.y)
            && (50..=200).contains(&self.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paging_filter_and_atomic_layout() {
        let root = tempfile::tempdir().unwrap();
        let mut space = Space::open(root.path()).unwrap();
        for (filter, total, first) in [("", 100000, 100000), ("99999", 1, 99999)] {
            let table = space
                .workbench(
                    &json!({"op":"table","start":0,"descending":true,"filter":filter}).to_string(),
                )
                .unwrap();
            assert_eq!(table["total"], total);
            assert_eq!(table["rows"][0]["id"], first);
            assert!(table["rows"].as_array().unwrap().len() <= 256);
        }
        let mut change = space.layout().unwrap();
        assert_eq!(change["revision"], 0);
        change["panels"][0]["x"] = json!(42);
        let request = json!({"op":"place","panels":change["panels"]});
        let saved = space.workbench(&request.to_string()).unwrap();
        assert_eq!(saved["revision"], 1);
        assert!(
            space
                .workbench(&request.to_string().replace("42", "99999"))
                .is_err()
        );
        drop(space);
        assert_eq!(Space::open(root.path()).unwrap().layout().unwrap(), saved);
    }
}
