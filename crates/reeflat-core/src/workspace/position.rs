use super::*;

mod projection;
pub(super) use projection::{attach, generation, place, previous_index, project, slots};

fn between(left: &str, right: &str, op: &str) -> Result<String> {
    require((right.is_empty() || left < right) && is_id(op), INVALID)?;
    let mut key = String::new();
    let mut bounded = !right.is_empty();
    let mut index = 0;
    loop {
        let low = left.as_bytes().get(index).copied().unwrap_or(b'0');
        let high = if bounded {
            right.as_bytes().get(index).copied().ok_or(INVALID)?
        } else {
            b'z'
        };
        require(low <= high && low >= b'0' && high <= b'z', INVALID)?;
        if high - low > 1 {
            key.push((low + (high - low) / 2) as char);
            key.push_str(&op.replace('-', ""));
            key.push('8');
            return Ok(key);
        }
        key.push(low as char);
        bounded &= low == high;
        index += 1;
    }
}
pub(super) fn placement(db: &Connection, id: &str) -> Result<Value> {
    let body:Option<String>=db.query_row("SELECT json_object('key',position,'logicalSeq',logical_seq,'writerGen',writer_gen,'opId',op_id,'leftId',left_id,'rightId',right_id,'listGeneration',list_generation) FROM workspace_moves WHERE workspace_id=? ORDER BY logical_seq DESC,writer_gen DESC,op_id DESC LIMIT 1",[id],|row|row.get(0)).optional()?;
    match body {
        Some(body) => attach(db, serde_json::from_str(&body)?),
        None => Ok(json!({"key":"8","logicalSeq":0,"opId":id,"writerGen":id})),
    }
}
fn order(value: &Value) -> (i64, &str, &str) {
    (
        value["logicalSeq"].as_i64().unwrap_or(-1),
        value["writerGen"].as_str().unwrap_or(""),
        value["opId"].as_str().unwrap_or(""),
    )
}
pub(super) fn accept(
    db: &Connection,
    space: &str,
    id: &str,
    value: &Value,
    prior: &Value,
) -> Result<bool> {
    let (logical, writer, op) = order(value);
    let key = value["key"].as_str().ok_or(INVALID)?;
    require(
        is_id(writer)
            && is_id(op)
            && !key.is_empty()
            && !key.ends_with('0')
            && key.bytes().all(|b| (b'0'..=b'z').contains(&b)),
        INVALID,
    )?;
    if logical == 0 {
        require(op == id && writer == id && key == "8", INVALID)?;
    } else {
        let left = value["leftId"].as_str().ok_or(INVALID)?;
        let right = value["rightId"].as_str().ok_or(INVALID)?;
        require(
            (1..wire::SAFE).contains(&logical)
                && left != id
                && right != id
                && [left, right].iter().all(|s| s.is_empty() || is_id(s)),
            INVALID,
        )?;
        projection::verify_generation(db, space, value)?;
        let generation = value["listGeneration"].as_str().ok_or(INVALID)?;
        if key == "8" {
            projection::defer(db)?;
        }
        db.execute(
            "INSERT INTO workspace_moves VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(op_id) DO NOTHING",
            params![op, id, key, logical, writer, left, right, generation],
        )?;
        require(db.prepare("SELECT 1 FROM workspace_moves WHERE op_id=? AND workspace_id=? AND position=? AND logical_seq=? AND writer_gen=? AND left_id=? AND right_id=? AND list_generation=?")?.exists(params![op,id,key,logical,writer,left,right,generation])?,CONFLICT)?;
    }
    Ok(order(value) > order(prior))
}

#[test]
fn logical_order_keeps_both_moves_across_delivery_orders() -> Result<()> {
    let workspace = id()?;
    let space = id()?;
    let writers = [id()?, id()?];
    for skew in [-31536000000i64, 0, 31536000000] {
        let mut moves = Vec::new();
        for (index, writer) in writers.iter().enumerate() {
            let op = id()?;
            moves.push(json!({"key":between("8","9",&op)?,"logicalSeq":12,"opId":op,"writerGen":writer,"listGeneration":space,"leftId":"","rightId":"","updated":if index==0{skew}else{0}}));
        }
        let winner = moves.iter().max_by(|a, b| order(a).cmp(&order(b))).unwrap();
        for sequence in [[0, 1], [1, 0]] {
            let db = Connection::open_in_memory()?;
            let schema = include_str!("state.sql")
                .lines()
                .find(|line| line.starts_with("CREATE TABLE workspace_moves "))
                .unwrap();
            db.execute_batch(schema)?;
            db.execute_batch("CREATE TABLE plugin_metadata(plugin_key TEXT,setting_key TEXT,value TEXT,PRIMARY KEY(plugin_key,setting_key))")?;
            let mut current = Value::Null;
            for index in sequence {
                if accept(&db, &space, &workspace, &moves[index], &current)? {
                    current = moves[index].clone();
                }
            }
            assert_eq!(current, *winner);
            assert_eq!(placement(&db, &workspace)?["key"], winner["key"]);
            assert_eq!(
                db.query_row("SELECT count(*) FROM workspace_moves", [], |row| row
                    .get::<_, usize>(0))?,
                2
            );
            assert!(!accept(&db, &space, &workspace, winner, &current)?);
            println!("clock offset {skew} delivery {sequence:?} both retained");
        }
    }
    Ok(())
}

#[test]
fn fractional_gap_is_dense_even_for_parallel_moves() -> Result<()> {
    let mut same = [between("8", "9", &id()?)?, between("8", "9", &id()?)?];
    same.sort();
    let middle = between(&same[0], &same[1], &id()?)?;
    assert!(same[0] < middle && middle < same[1]);
    let mut end = "8".to_string();
    for _ in 0..1024 {
        let next = between("", &end, &id()?)?;
        assert!(next < end);
        end = next;
    }
    Ok(())
}
