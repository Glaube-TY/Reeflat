use crate::{Space, storage};
use reeflat_contract::{Conflict, Fault, Hlc, SparseOp, canonical_json, ordered_id};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA:&str="
CREATE TABLE operations(
 op_id TEXT PRIMARY KEY,entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,
 wall_ms INTEGER NOT NULL,logical INTEGER NOT NULL,node_id TEXT NOT NULL,
 payload TEXT NOT NULL,pending INTEGER NOT NULL
) STRICT;
CREATE INDEX by_entity ON operations(entity_type,entity_id);
CREATE INDEX by_time ON operations(wall_ms,logical,node_id);
CREATE INDEX pending_changes ON operations(pending) WHERE pending=1;
CREATE TABLE attributes(
 entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,attr_key TEXT NOT NULL,element_id TEXT NOT NULL,
 value_json TEXT NOT NULL,hlc TEXT NOT NULL,op_id TEXT UNIQUE NOT NULL REFERENCES operations,
 deleted INTEGER NOT NULL,PRIMARY KEY(entity_type,entity_id,attr_key,element_id)
) STRICT;
CREATE VIEW edges AS SELECT * FROM attributes WHERE element_id<>'' AND deleted=0;
CREATE VIEW tombstones AS SELECT * FROM attributes WHERE deleted=1;
CREATE TABLE conflicts(
 loser_id TEXT PRIMARY KEY REFERENCES operations, winner_id TEXT NOT NULL REFERENCES operations
) STRICT;
CREATE VIEW reading AS
 SELECT title.entity_id AS id,json_extract(day.value_json,'$') AS day,
 json_extract(title.value_json,'$') AS title,json_extract(minutes.value_json,'$') AS minutes,
 log.wall_ms,log.logical,log.node_id
 FROM attributes title
 JOIN attributes day USING(entity_type,entity_id)
 JOIN attributes minutes USING(entity_type,entity_id)
 JOIN operations log ON log.op_id=title.op_id
 WHERE title.entity_type='reading' AND title.attr_key='title' AND day.attr_key='day' AND minutes.attr_key='minutes'
 AND title.element_id='' AND day.element_id='' AND minutes.element_id=''
 AND title.deleted=0 AND day.deleted=0 AND minutes.deleted=0;";

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 256 && !key.chars().any(char::is_control)
}

fn validate(op: &SparseOp) -> Result<(), Fault> {
    if ![&op.op_id, &op.entity_type, &op.entity_id, &op.hlc.node_id]
        .into_iter()
        .all(|s| valid_key(s))
        || op.hlc.wall_ms >= i64::MAX as u64
        || op.element_id.as_ref().is_some_and(|id| !valid_key(id))
        || !(valid_key(&op.attr_key)
            || op.attr_key.is_empty() && op.deleted && op.element_id.is_none())
        || (op.deleted && !op.value.is_null())
        || op
            .seen
            .iter()
            .any(|(node, time)| !valid_key(node) || *time >= (op.hlc.wall_ms, op.hlc.logical))
    {
        return Err(Fault::Invalid);
    }
    crate::workbench::validate_field(op)
}

fn text(value: &Value) -> Result<String, Fault> {
    String::from_utf8(canonical_json(value)?).map_err(|_| Fault::Invalid)
}

fn decode(payload: String) -> Result<SparseOp, Fault> {
    serde_json::from_str(&payload).map_err(|_| Fault::Corrupt)
}

fn rank(op: &SparseOp) -> (&Hlc, &str) {
    (&op.hlc, &op.op_id)
}

fn observed(newer: &SparseOp, older: &SparseOp) -> bool {
    (newer.hlc.node_id == older.hlc.node_id && rank(newer) > rank(older))
        || newer
            .seen
            .get(&older.hlc.node_id)
            .is_some_and(|stamp| *stamp >= (older.hlc.wall_ms, older.hlc.logical))
}

fn entity_ops(connection: &Connection, kind: &str, id: &str) -> Result<Vec<SparseOp>, Fault> {
    let mut statement = connection
        .prepare(
            "SELECT payload FROM operations WHERE entity_type=?1 AND entity_id=?2
         ORDER BY wall_ms,logical,node_id,op_id",
        )
        .map_err(storage)?;
    statement
        .query_map([kind, id], |row| row.get(0))
        .map_err(storage)?
        .map(|entry| decode(entry.map_err(storage)?))
        .collect()
}

fn project(connection: &Connection, kind: &str, id: &str) -> Result<(), Fault> {
    let operations = entity_ops(connection, kind, id)?;
    let barrier = operations
        .iter()
        .rposition(|op| op.attr_key.is_empty())
        .unwrap_or(0);
    let mut fields = BTreeMap::new();
    for op in &operations[barrier..] {
        fields
            .entry((&op.attr_key, &op.element_id))
            .or_insert_with(Vec::new)
            .push(op);
    }
    connection
        .execute(
            "DELETE FROM conflicts WHERE winner_id IN
         (SELECT op_id FROM attributes WHERE entity_type=?1 AND entity_id=?2)",
            [kind, id],
        )
        .map_err(storage)?;
    connection
        .execute(
            "DELETE FROM attributes WHERE entity_type=?1 AND entity_id=?2",
            [kind, id],
        )
        .map_err(storage)?;
    for ((key, element), edits) in fields {
        let winner = edits.last().ok_or(Fault::Corrupt)?;
        connection
            .execute(
                "INSERT INTO attributes VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    kind,
                    id,
                    key,
                    element.as_deref().unwrap_or(""),
                    text(&winner.value)?,
                    text(&json!(winner.hlc))?,
                    winner.op_id,
                    winner.deleted
                ],
            )
            .map_err(storage)?;
        if element.is_some() || key.is_empty() {
            continue;
        }
        for (index, op) in edits.iter().enumerate().take(edits.len() - 1) {
            if (op.value != winner.value || op.deleted != winner.deleted)
                && !edits[index + 1..].iter().any(|later| observed(later, op))
            {
                connection
                    .execute(
                        "INSERT INTO conflicts VALUES(?1,?2)",
                        params![op.op_id, winner.op_id],
                    )
                    .map_err(storage)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn apply(connection: &Connection, ops: &[SparseOp]) -> Result<(), Fault> {
    let mut affected = BTreeSet::new();
    for op in ops {
        validate(op)?;
        let payload = text(&json!(op))?;
        let added = connection
            .execute(
                "INSERT INTO operations VALUES(?1,?2,?3,?4,?5,?6,?7,1)
             ON CONFLICT(op_id) DO NOTHING",
                params![
                    op.op_id,
                    op.entity_type,
                    op.entity_id,
                    op.hlc.wall_ms,
                    op.hlc.logical,
                    op.hlc.node_id,
                    payload
                ],
            )
            .map_err(storage)?;
        if added == 0 {
            let identical: bool = connection
                .query_row(
                    "SELECT payload=?2 FROM operations WHERE op_id=?1",
                    params![op.op_id, payload],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if !identical {
                return Err(Fault::Conflict);
            }
        } else {
            affected.insert((&op.entity_type, &op.entity_id));
        }
    }
    for (kind, id) in affected {
        project(connection, kind, id)?;
    }
    Ok(())
}

pub(crate) fn projected(connection: &Connection) -> Result<Vec<SparseOp>, Fault> {
    let mut query = connection
        .prepare(
            "SELECT payload FROM attributes JOIN operations USING(op_id)
         ORDER BY attributes.entity_type,attributes.entity_id,attr_key,element_id",
        )
        .map_err(storage)?;
    query
        .query_map([], |row| row.get(0))
        .map_err(storage)?
        .map(|entry| decode(entry.map_err(storage)?))
        .collect()
}

pub(crate) fn branches(connection: &Connection) -> Result<Vec<Conflict>, Fault> {
    let mut query = connection
        .prepare(
            "SELECT winner_id,payload FROM conflicts
         JOIN operations ON loser_id=op_id ORDER BY loser_id",
        )
        .map_err(storage)?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage)?
        .map(|entry| {
            let (winner_id, payload) = entry.map_err(storage)?;
            Ok(Conflict {
                winner_id,
                branch: decode(payload)?,
            })
        })
        .collect()
}

impl Space {
    pub(crate) fn resume_log(&mut self) -> Result<(), Fault> {
        if let Some((wall, logical)) = self
            .stores
            .records
            .query_row(
                "SELECT wall_ms,logical FROM operations ORDER BY wall_ms DESC,logical DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?
            && (wall, logical) > (self.clock.wall_ms, self.clock.logical)
        {
            self.clock.wall_ms = wall;
            self.clock.logical = logical;
        }
        self.flush_changes()
    }

    pub(crate) fn flush_changes(&mut self) -> Result<(), Fault> {
        let pending = {
            let mut query = self
                .stores
                .records
                .prepare(
                    "SELECT op_id,wall_ms,logical,node_id FROM operations
                 WHERE pending=1 ORDER BY rowid",
                )
                .map_err(storage)?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        Hlc {
                            wall_ms: row.get(1)?,
                            logical: row.get(2)?,
                            node_id: row.get(3)?,
                        },
                    ))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        if pending.is_empty() {
            return Ok(());
        }
        let log = self.stores.sync.transaction().map_err(storage)?;
        for (id, stamp) in pending {
            if log
                .execute(
                    "INSERT INTO changes VALUES(?1,?2) ON CONFLICT DO NOTHING",
                    params![id, text(&json!(stamp))?],
                )
                .map_err(storage)?
                != 0
            {
                log.execute("INSERT INTO outbox VALUES(?1)", [id])
                    .map_err(storage)?;
            }
        }
        log.commit().map_err(storage)?;
        self.stores
            .records
            .execute("UPDATE operations SET pending=0 WHERE pending=1", [])
            .map_err(storage)?;
        Ok(())
    }

    pub fn merge_ops(&mut self, ops: &[SparseOp]) -> Result<(), Fault> {
        let tx = self.stores.records.transaction().map_err(storage)?;
        apply(&tx, ops)?;
        tx.commit().map_err(storage)?;
        self.resume_log()
    }

    pub fn rows(&self) -> Result<Vec<SparseOp>, Fault> {
        projected(&self.stores.records)
    }

    pub fn conflicts(&self) -> Result<Vec<Conflict>, Fault> {
        branches(&self.stores.records)
    }

    pub fn resolve_conflict(
        &mut self,
        loser_id: &str,
        value: Option<Value>,
    ) -> Result<SparseOp, Fault> {
        let op = self
            .conflicts()?
            .into_iter()
            .find(|conflict| conflict.branch.op_id == loser_id)
            .ok_or(Fault::Invalid)?
            .branch;
        let resolved = self.edit(&op.entity_type, &op.entity_id, &op.attr_key, None, value)?;
        self.merge_ops(std::slice::from_ref(&resolved))?;
        Ok(resolved)
    }

    pub fn edit(
        &mut self,
        kind: &str,
        id: &str,
        key: &str,
        element_id: Option<String>,
        value: Option<Value>,
    ) -> Result<SparseOp, Fault> {
        let mut seen = BTreeMap::new();
        for prior in entity_ops(&self.stores.records, kind, id)? {
            if prior.attr_key == key && prior.element_id == element_id {
                seen.insert(prior.hlc.node_id, (prior.hlc.wall_ms, prior.hlc.logical));
            }
        }
        let op = SparseOp {
            op_id: ordered_id()?,
            entity_type: kind.into(),
            entity_id: id.into(),
            attr_key: key.into(),
            element_id,
            deleted: value.is_none(),
            value: value.unwrap_or(Value::Null),
            hlc: self.clock.tick()?,
            seen,
        };
        validate(&op)?;
        Ok(op)
    }
}
