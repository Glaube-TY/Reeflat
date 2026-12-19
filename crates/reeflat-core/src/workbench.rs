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
    Place {
        panels: [Panel; 2],
    },
}

impl Space {
    pub fn workbench(&mut self, message: &str) -> Result<Value, Fault> {
        let action: Action = serde_json::from_str(message).map_err(|_| Fault::Invalid)?;
        match action {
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
                if panels.iter().any(|panel| {
                    !(-4096..=4096).contains(&panel.x)
                        || !(-4096..=4096).contains(&panel.y)
                        || !(50..=200).contains(&panel.zoom)
                }) {
                    return Err(Fault::Invalid);
                }
                self.connection.execute("INSERT INTO layout(id,revision,panels) VALUES(1,1,?1) ON CONFLICT(id) DO UPDATE SET revision=revision+1,panels=excluded.panels",[json!(panels).to_string()]).map_err(storage)?;
                self.layout()
            }
            Action::Layout => self.layout(),
        }
    }

    fn layout(&self) -> Result<Value, Fault> {
        let row: Option<(i64, String)> = self
            .connection
            .query_row("SELECT revision,panels FROM layout WHERE id=1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(storage)?;
        match row {
            None => Ok(
                json!({"revision":0,"panels":[{"x":14,"y":16,"zoom":100},{"x":146,"y":136,"zoom":100}]}),
            ),
            Some((revision, text)) => Ok(
                json!({"revision":revision,"panels":serde_json::from_str::<[Panel;2]>(&text).map_err(storage)?}),
            ),
        }
    }

    pub fn plugin_summary(&self) -> Result<u64, Fault> {
        self.connection
            .query_row("SELECT COALESCE(SUM(minutes),0) FROM reading", [], |row| {
                row.get(0)
            })
            .map_err(storage)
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
