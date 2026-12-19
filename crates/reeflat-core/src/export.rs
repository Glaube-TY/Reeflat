use crate::{Space, generation::atomic_json, sparse, storage};
use reeflat_contract::{Fault, SPARSE_FORMAT, SparseOp, canonical_json, sha256};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::Path,
};

const MANIFEST: &str = "export-manifest.json";
const OPERATIONS: &str = "operations.jsonl";

fn lines<T: Serialize>(items: impl IntoIterator<Item = T>) -> Result<Vec<u8>, Fault> {
    let mut output = Vec::new();
    for item in items {
        output.extend(canonical_json(&json!(item))?);
        output.push(b'\n');
    }
    Ok(output)
}

fn snapshot(connection: &Connection) -> Result<BTreeMap<&'static str, Vec<u8>>, Fault> {
    let mut statement = connection
        .prepare("SELECT payload FROM operations ORDER BY op_id")
        .map_err(storage)?;
    let mut operations = Vec::new();
    for payload in statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
    {
        operations.extend_from_slice(payload.map_err(storage)?.as_bytes());
        operations.push(b'\n');
    }
    let rows = sparse::projected(connection)?;
    let conflicts = sparse::branches(connection)?;
    Ok(BTreeMap::from([
        (OPERATIONS, operations),
        (
            "attributes.jsonl",
            lines(
                rows.iter()
                    .filter(|op| !op.deleted && op.element_id.is_none()),
            )?,
        ),
        (
            "edges.jsonl",
            lines(
                rows.iter()
                    .filter(|op| !op.deleted && op.element_id.is_some()),
            )?,
        ),
        (
            "tombstones.jsonl",
            lines(rows.iter().filter(|op| op.deleted))?,
        ),
        ("conflicts.jsonl", lines(conflicts)?),
    ]))
}

fn describe(files: &BTreeMap<&str, Vec<u8>>) -> Result<Value, Fault> {
    let mut parts = BTreeMap::new();
    for (name, content) in files {
        let count = content.iter().filter(|byte| **byte == b'\n').count();
        parts.insert(
            name,
            json!({"rows":count,"sha256":sha256(content.as_slice())?}),
        );
    }
    Ok(json!({
        "format":SPARSE_FORMAT,
        "encoding":"UTF-8 canonical JSON Lines, LF",
        "entity":["entity_type","entity_id"],
        "register":["attr_key","element_id"],
        "winner":["hlc.wall_ms","hlc.logical","hlc.node_id","op_id"],
        "meaning":{
            "value":"JSON null is a value. Exact decimals are strings.",
            "deleted":"A tombstone. Empty attr_key deletes the entity through this rank.",
            "element_id":"Non-null identifies a separate set member or edge.",
            "seen":"Observed node clocks [wall_ms, logical] for this register.",
            "conflicts":"Each branch is an unobserved edit paired with its winner_id.",
            "operations":"Replay this complete history to rebuild every projection."
        },
        "files":parts
    }))
}

fn regular(path: &Path) -> Result<File, Fault> {
    if !fs::symlink_metadata(path)
        .map_err(|_| Fault::Integrity)?
        .is_file()
    {
        return Err(Fault::Integrity);
    }
    File::open(path).map_err(storage)
}

fn verified(folder: &Path) -> Result<Vec<SparseOp>, Fault> {
    let mut ops = Vec::new();
    for line in BufReader::new(regular(&folder.join(OPERATIONS))?).lines() {
        ops.push(
            serde_json::from_str(&line.map_err(|_| Fault::Integrity)?)
                .map_err(|_| Fault::Integrity)?,
        );
    }
    let connection = Connection::open_in_memory().map_err(storage)?;
    connection.execute_batch(sparse::SCHEMA).map_err(storage)?;
    sparse::apply(&connection, &ops).map_err(|_| Fault::Integrity)?;
    let files = snapshot(&connection)?;
    let expected = canonical_json(&describe(&files)?)?;
    if sha256(regular(&folder.join(MANIFEST))?)? != sha256(expected.as_slice())? {
        return Err(Fault::Integrity);
    }
    for (name, content) in files {
        if sha256(regular(&folder.join(name))?)? != sha256(content.as_slice())? {
            return Err(Fault::Integrity);
        }
    }
    Ok(ops)
}

impl Space {
    pub fn export(&self, folder: &Path) -> Result<(), Fault> {
        let files = snapshot(&self.stores.records)?;
        fs::create_dir(folder).map_err(storage)?;
        for (name, content) in &files {
            let mut file = File::create_new(folder.join(name)).map_err(storage)?;
            file.write_all(content).map_err(storage)?;
            file.sync_all().map_err(storage)?;
        }
        atomic_json(&folder.join(MANIFEST), &describe(&files)?)
    }

    pub fn verify_export(folder: &Path) -> Result<(), Fault> {
        verified(folder).map(|_| ())
    }

    pub fn import_export(&mut self, folder: &Path) -> Result<(), Fault> {
        self.merge_ops(&verified(folder)?)
    }
}
