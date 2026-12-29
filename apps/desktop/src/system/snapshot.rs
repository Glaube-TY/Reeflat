use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const CHANGED: Error = Error("external_change");
static NEXT: AtomicU64 = AtomicU64::new(1);

pub(super) struct Snapshot {
    db: Connection,
    pub id: u64,
    order: String,
    descending: bool,
    query: String,
    filter: (Value, Value),
    limit: u64,
}

fn natural(value: &str) -> Vec<u8> {
    let lower = value.to_lowercase();
    let mut rest = lower.as_bytes();
    let mut key = Vec::new();
    while let Some(&first) = rest.first() {
        if !first.is_ascii_digit() {
            key.push(first);
            rest = &rest[1..];
            continue;
        }
        let end = rest
            .iter()
            .position(|n| !n.is_ascii_digit())
            .unwrap_or(rest.len());
        let start = rest[..end]
            .iter()
            .position(|n| *n != b'0')
            .unwrap_or(end - 1);
        key.push(b'0');
        key.extend(((end - start) as u32).to_be_bytes());
        key.extend(&rest[start..end]);
        rest = &rest[end..];
    }
    key
}

impl Snapshot {
    pub fn new(v: &Value) -> Result<Self> {
        let limit = v
            .get("limit")
            .map_or(Some(20), Value::as_u64)
            .filter(|n| (1..=20).contains(n))
            .ok_or(INVALID)?;
        let order = v
            .get("sort")
            .map_or(Some("default"), Value::as_str)
            .filter(|s| matches!(*s, "default" | "name" | "type"))
            .ok_or(INVALID)?;
        let query = v
            .get("query")
            .map_or(Some(""), Value::as_str)
            .filter(|s| s.len() <= 4096)
            .ok_or(INVALID)?;
        let db = Connection::open("")?;
        db.execute_batch("PRAGMA cache_size=-512; PRAGMA journal_mode=OFF;
           CREATE TABLE entries(rank BLOB PRIMARY KEY, id TEXT NOT NULL UNIQUE, line TEXT NOT NULL, proof BLOB NOT NULL) WITHOUT ROWID;
           CREATE TABLE boundaries(start INTEGER PRIMARY KEY, last_key BLOB NOT NULL, prior INTEGER);
           INSERT INTO boundaries VALUES(0,x'',NULL);")?;
        Ok(Self {
            db,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            order: order.into(),
            descending: v["descending"] == true,
            query: query.to_lowercase(),
            filter: (v["kinds"].clone(), v["exclude"].clone()),
            limit,
        })
    }
    pub fn check(&self, v: &Value) -> Result<()> {
        if v["snapshot"].as_u64() != Some(self.id)
            || self.filter.0 != v["kinds"]
            || self.filter.1 != v["exclude"]
            || v.get("limit").map_or(Some(20), Value::as_u64) != Some(self.limit)
            || v["sort"].as_str().unwrap_or("default") != self.order
            || (v["descending"] == true) != self.descending
            || v["query"].as_str().unwrap_or("").to_lowercase() != self.query
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    pub fn insert(&self, id: &str, row: &Value, proof: &[u8]) -> Result<()> {
        let title = row["displayName"].as_str().ok_or(INVALID)?;
        if !self.query.is_empty() && !title.to_lowercase().contains(&self.query) {
            return Ok(());
        }
        let kind = row["kind"].as_str().unwrap_or("");
        let mut key = vec![if self.order == "default" && kind == "system" {
            0
        } else if kind == "directory" {
            1
        } else {
            2
        }];
        if self.order == "type" {
            let extension = if kind == "file" {
                title.rsplit_once('.').map_or("", |(_, ext)| ext)
            } else {
                kind
            };
            key.extend(natural(extension));
            key.push(0);
        }
        if self.order == "default" {
            key.extend(title.to_lowercase().as_bytes());
        } else {
            key.extend(natural(title));
        }
        key.push(0);
        key.extend(id.as_bytes());
        key.push(0);
        if self.descending {
            let start = usize::from(self.order != "default");
            for byte in &mut key[start..] {
                *byte = !*byte;
            }
        }
        self.db
            .prepare_cached("INSERT OR IGNORE INTO entries VALUES(?,?,?,?)")?
            .execute(params![key, id, row.to_string(), proof])?;
        Ok(())
    }
    pub fn proof(&self, id: &str) -> Result<Vec<u8>> {
        self.db
            .query_row("SELECT proof FROM entries WHERE id=?", [id], |r| r.get(0))
            .optional()?
            .ok_or(CHANGED)
    }
    pub fn page(&self, offset: u64) -> Result<Value> {
        let (after, prior): (Vec<u8>, Option<u64>) = self
            .db
            .query_row(
                "SELECT last_key,prior FROM boundaries WHERE start=?",
                [offset],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(CHANGED)?;
        let mut statement = self
            .db
            .prepare_cached("SELECT rank,line FROM entries WHERE rank>? ORDER BY rank LIMIT ?")?;
        let mut rows = statement.query(params![after, self.limit + 1])?;
        let mut page =
            json!({"items":[],"nextOffset":null,"previousOffset":prior,"snapshot":self.id});
        let mut last = Vec::new();
        let mut count = 0;
        let mut length = serde_json::to_vec(&page).map_err(|_| INVALID)?.len() + 16;
        while let Some(record) = rows.next()? {
            let line: String = record.get(1)?;
            length += line.len() + 1;
            if count == self.limit || length > 6144 {
                if count == 0 {
                    return Err(Error("body_too_large"));
                }
                let end = offset + count;
                self.db.execute(
                    "INSERT OR IGNORE INTO boundaries VALUES(?,?,?)",
                    params![end, last, offset],
                )?;
                page["nextOffset"] = json!(end);
                break;
            }
            last = record.get(0)?;
            page["items"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::from_str(&line).map_err(|_| INVALID)?);
            count += 1;
        }
        Ok(page)
    }
}

#[test]
fn snapshot_uses_index_and_rejects_mixed_order() -> Result<()> {
    let mut query = json!({"sort":"type","descending":true,"limit":2});
    let rows = Snapshot::new(&query)?;
    for name in ["a.aa", "z.aa", "2.zz", "10.zz"] {
        rows.insert(name, &json!({"displayName":name,"kind":"file"}), b"pin")?;
    }
    rows.insert(
        "dir",
        &json!({"displayName":"dir","kind":"directory"}),
        b"pin",
    )?;
    let first = rows.page(0)?;
    assert_eq!(first["items"][0]["displayName"], "dir");
    assert_eq!(first["items"][1]["displayName"], "10.zz");
    assert_eq!(rows.page(2)?["items"][0]["displayName"], "2.zz");
    assert_eq!(rows.page(3), Err(CHANGED));
    query["snapshot"] = first["snapshot"].clone();
    rows.check(&query)?;
    query["sort"] = json!("name");
    assert_eq!(rows.check(&query), Err(CHANGED));
    let plan: String = rows.db.query_row(
        "EXPLAIN QUERY PLAN SELECT rank,line FROM entries WHERE rank>? ORDER BY rank LIMIT ?",
        params![b"first", 2],
        |row| row.get(3),
    )?;
    assert!(plan.contains("SEARCH entries USING PRIMARY KEY"));
    eprintln!("RESOURCE_SEEK {plan}");
    Ok(())
}
