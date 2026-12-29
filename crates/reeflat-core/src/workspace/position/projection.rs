use super::*;

const SOFT_LIMIT: usize = 256;
const KEY_BUDGET: usize = 1024;
const CURRENT: &str = "workspace-order";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    generation: String,
    parent: String,
    operation: String,
    depth: i64,
    cut: String,
    members: Vec<(String, String, String)>,
}

fn short_key(index: usize) -> String {
    format!("{index:08x}8")
}

fn metadata(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .prepare_cached(
            "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
        )?
        .query_row([key], |row| row.get(0))
        .optional()?)
}

pub(in crate::workspace) fn generation(db: &Connection, space: &str) -> Result<String> {
    Ok(metadata(db, CURRENT)?.unwrap_or_else(|| space.to_owned()))
}

fn checkpoint(db: &Connection, generation: &str) -> Result<Option<Checkpoint>> {
    metadata(db, &format!("{CURRENT}:{generation}"))?
        .map(|raw| Ok(serde_json::from_str(&raw)?))
        .transpose()
}

fn current(db: &Connection) -> Result<Option<Checkpoint>> {
    let Some(generation) = metadata(db, CURRENT)? else {
        return Ok(None);
    };
    checkpoint(db, &generation)?.ok_or(BAD).map(Some)
}

fn save(db: &Connection, basis: &Checkpoint) -> Result<()> {
    let key = format!("{CURRENT}:{}", basis.generation);
    let raw = serde_json::to_string(basis)?;
    db.execute(
        "INSERT INTO plugin_metadata VALUES('platform',?,?) ON CONFLICT DO NOTHING",
        params![key, raw],
    )?;
    require(metadata(db, &key)?.as_ref() == Some(&raw), CONFLICT)?;
    if current(db)?
        .is_none_or(|prior| (basis.depth, &basis.generation) > (prior.depth, &prior.generation))
    {
        db.execute(
            "INSERT OR REPLACE INTO plugin_metadata VALUES('platform',?,?)",
            params![CURRENT, basis.generation],
        )?;
    }
    Ok(())
}

fn proposal(db: &Connection, space: &str, operation: &str, next: &str) -> Result<Checkpoint> {
    let prior = current(db)?;
    let parent = prior
        .as_ref()
        .map_or(space, |basis| basis.generation.as_str());
    let mut hash = Sha256::new();
    hash.update(encode(&(space, parent))?);
    let mut members = Vec::new();
    let mut statement = db.prepare("SELECT w.workspace_id,w.position,w.deleted_at,coalesce((SELECT op_id FROM workspace_moves WHERE workspace_id=w.workspace_id ORDER BY logical_seq DESC,writer_gen DESC,op_id DESC LIMIT 1),w.workspace_id) FROM workspaces w ORDER BY w.position,w.workspace_id")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let workspace: String = row.get(0)?;
        let key: String = row.get(1)?;
        let deleted: Option<i64> = row.get(2)?;
        let winner: String = row.get(3)?;
        hash.update(encode(&(&workspace, key, deleted, &winner))?);
        if deleted.is_none() {
            members.push((workspace, winner, short_key(members.len())));
        }
    }
    Ok(Checkpoint {
        generation: next.to_owned(),
        parent: parent.to_owned(),
        operation: operation.to_owned(),
        depth: prior.as_ref().map_or(1, |basis| basis.depth + 1),
        cut: hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        members,
    })
}

fn install(db: &Connection, space: &str, plan: &Checkpoint) -> Result<()> {
    require(
        !db.is_autocommit()
            && !db.prepare("SELECT 1 FROM workbench_merge_status WHERE entity_kind='workspace' AND conflict_count>0")?.exists([])?
            && proposal(db, space, &plan.operation, &plan.generation)? == *plan,
        CONFLICT,
    )?;
    save(db, plan)
}

pub(in crate::workspace) fn attach(db: &Connection, mut placement: Value) -> Result<Value> {
    if let Some(list) = placement["listGeneration"].as_str()
        && let Some(basis) = checkpoint(db, list)?
    {
        placement["basis"] = json!(basis);
    }
    Ok(placement)
}

pub(super) fn verify_generation(db: &Connection, space: &str, value: &Value) -> Result<()> {
    let list = value["listGeneration"].as_str().ok_or(INVALID)?;
    if list == space {
        return require(value.get("basis").is_none(), INVALID);
    }
    let basis: Checkpoint = serde_json::from_value(value["basis"].clone()).map_err(|_| INVALID)?;
    let mut seen = BTreeSet::new();
    require(
        is_id(list)
            && value["key"]
                .as_str()
                .is_some_and(|key| key.len() <= KEY_BUDGET)
            && basis.generation == list
            && basis.parent != list
            && is_id(&basis.parent)
            && basis.operation != list
            && is_id(&basis.operation)
            && (1..wire::SAFE).contains(&basis.depth)
            && basis.cut.len() == 64
            && basis.cut.bytes().all(|b| b.is_ascii_hexdigit())
            && basis
                .members
                .iter()
                .enumerate()
                .all(|(index, (workspace, winner, key))| {
                    is_id(workspace)
                        && is_id(winner)
                        && seen.insert(workspace)
                        && *key == short_key(index)
                }),
        INVALID,
    )?;
    save(db, &basis)
}

pub(in crate::workspace) type Slots = Vec<(String, String)>;

pub(in crate::workspace) fn slots(db: &Connection) -> Result<Slots> {
    Ok(db.prepare_cached("SELECT workspace_id,position FROM workspaces WHERE deleted_at IS NULL ORDER BY position,workspace_id")?
        .query_map([], |row| Ok((row.get(0)?,row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn insertion(list: &Slots, left: &str, right: &str, anchors: Option<&Checkpoint>) -> usize {
    let rank = |id: &str| list.iter().position(|(member, _)| member == id);
    match (rank(left), rank(right)) {
        (Some(l), Some(r)) if l < r => return r,
        (Some(l), _) => return l + 1,
        (_, Some(r)) => return r,
        _ => (),
    }
    if let Some(prior) = anchors {
        let index = |id: &str| prior.members.iter().position(|(member, _, _)| member == id);
        let before = index(left);
        let after = index(right);
        for distance in 1..prior.members.len() {
            for (candidate, offset) in [
                (before.and_then(|i| i.checked_sub(distance)), 1),
                (after.map(|i| i + distance), 0),
            ] {
                if let Some(i) = candidate
                    && let Some((member, _, _)) = prior.members.get(i)
                    && let Some(found) = rank(member)
                {
                    return found + offset;
                }
            }
        }
    }
    list.len()
}

fn gap(list: &Slots, index: usize, operation: &str) -> Result<String> {
    let left = list[..index].last().map_or("", |(_, key)| key);
    let right = list[index..].first().map_or("", |(_, key)| key);
    if !right.is_empty() && left >= right {
        return Ok("8".into());
    }
    between(left, right, operation)
}

pub(in crate::workspace) fn previous_index(
    db: &Connection,
    list: &Slots,
    workspace: &str,
) -> Result<Option<usize>> {
    let previous = db.prepare_cached("SELECT left_id,right_id,list_generation,position FROM workspace_moves WHERE workspace_id=? ORDER BY logical_seq DESC,writer_gen DESC,op_id DESC LIMIT 1 OFFSET 1")?
        .query_row([workspace], |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?, row.get::<_,String>(3)?))).optional()?;
    let Some((left, right, generation, key)) = previous else {
        return Ok(None);
    };
    if metadata(db, CURRENT)?.is_none() {
        return Ok(Some(
            list.partition_point(|(_, position)| position < &key)
                - usize::from(
                    list.iter()
                        .any(|(id, position)| id == workspace && position < &key),
                ),
        ));
    }
    let anchors = checkpoint(db, &generation)?.or(current(db)?);
    let rank = insertion(list, &left, &right, anchors.as_ref());
    Ok(Some(
        rank - usize::from(list[..rank].iter().any(|(id, _)| id == workspace)),
    ))
}

pub(super) fn defer(db: &Connection) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO plugin_metadata VALUES('platform','workspace-deferred','true')",
        [],
    )?;
    Ok(())
}

pub(in crate::workspace) fn project(db: &Connection) -> Result<()> {
    let basis = current(db)?;
    if basis.is_none() && !db.prepare_cached("SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key='workspace-deferred'")?.exists([])? {
        return Ok(());
    }
    let mut active = slots(db)?.into_iter().collect::<BTreeMap<_, _>>();
    let mut list = Slots::new();
    let mut covered = BTreeMap::new();
    if let Some(cut) = &basis {
        for (id, winner, key) in &cut.members {
            if active.contains_key(id) {
                list.push((id.clone(), key.clone()));
                covered.insert(id.as_str(), winner.as_str());
            }
        }
    }
    let mut winners = db.prepare_cached("SELECT w.workspace_id,m.op_id,m.position,m.left_id,m.right_id,m.list_generation FROM workspaces w JOIN workspace_moves m ON m.op_id=(SELECT op_id FROM workspace_moves WHERE workspace_id=w.workspace_id ORDER BY logical_seq DESC,writer_gen DESC,op_id DESC LIMIT 1) WHERE w.deleted_at IS NULL ORDER BY m.logical_seq,m.writer_gen,m.op_id")?;
    let mut rows = winners.query([])?;
    let mut moves = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let op: String = row.get(1)?;
        let key: String = row.get(2)?;
        if basis.is_none() && key != "8" {
            active.insert(id, key);
        } else {
            active.remove(&id);
            if covered.get(id.as_str()).copied() != Some(op.as_str()) {
                moves.push((
                    id,
                    op,
                    key,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ));
            }
        }
    }
    for (id, key) in active {
        if !covered.contains_key(id.as_str()) {
            list.push((id, key));
        }
    }
    if basis.is_none() {
        list.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    } else {
        for (index, (_, key)) in list.iter_mut().enumerate() {
            *key = short_key(index);
        }
    }
    for (workspace, op, original, left, right, generation) in moves {
        list.retain(|(id, _)| id != &workspace);
        let source = if basis
            .as_ref()
            .is_some_and(|cut| cut.generation == generation)
        {
            None
        } else {
            checkpoint(db, &generation)?
        };
        let index = insertion(&list, &left, &right, source.as_ref().or(basis.as_ref()));
        let mut key = if original != "8"
            && original.len() <= KEY_BUDGET
            && basis
                .as_ref()
                .is_some_and(|cut| cut.generation == generation)
            && list[..index]
                .last()
                .is_none_or(|(_, before)| before < &original)
            && list[index..]
                .first()
                .is_none_or(|(_, after)| after > &original)
        {
            original
        } else {
            gap(&list, index, &op)?
        };
        if key == "8" || key.len() > KEY_BUDGET {
            for (rank, (_, slot)) in list.iter_mut().enumerate() {
                *slot = short_key(rank);
            }
            key = gap(&list, index, &op)?;
        }
        list.insert(index, (workspace, key));
    }
    let mut update = db.prepare_cached("UPDATE workspaces SET position=?1 WHERE workspace_id=?2 AND position<>?1 AND deleted_at IS NULL")?;
    for (id, key) in list {
        update.execute(params![key, id])?;
    }
    Ok(())
}

pub(in crate::workspace) fn place(
    db: &Connection,
    stores: &Stores,
    input: &Value,
) -> Result<String> {
    let g = &stores.g;
    let value = |name: &str| input[name].as_str().unwrap_or("");
    let workspace = value("workspaceId");
    let op = value("requestId");
    let mut list = slots(db)?;
    let mut generation = generation(db, &g.space_id)?;
    let (left, right) = if value("action") == "create" {
        (
            list.last().map(|(id, _)| id.clone()).unwrap_or_default(),
            String::new(),
        )
    } else {
        let prior = value("listGeneration");
        require(
            prior == generation || prior == g.space_id || checkpoint(db, prior)?.is_some(),
            CONFLICT,
        )?;
        (value("leftId").to_string(), value("rightId").to_string())
    };
    require(workspace != left && workspace != right, INVALID)?;
    let long = list.iter().any(|(_, key)| key.len() > SOFT_LIMIT);
    list.retain(|(id, _)| id != workspace);
    let anchors = if value("action") == "reorder"
        && !list.iter().any(|(id, _)| id == &left || id == &right)
    {
        checkpoint(db, value("listGeneration"))?.or(current(db)?)
    } else {
        None
    };
    let index = insertion(&list, &left, &right, anchors.as_ref());
    let mut key = gap(&list, index, op)?;
    if (long || key.len() > SOFT_LIMIT || key == "8")
        && stores.maintenance_guard.is_none_or(|eligible| eligible(stores).unwrap_or(false))
        && !db.prepare("SELECT 1 FROM workbench_merge_status WHERE entity_kind='workspace' AND conflict_count>0")?.exists([])?
    {
        let basis = proposal(db, &g.space_id, &id()?, &id()?)?;
        install(db, &g.space_id, &basis)?;
        generation = basis.generation;
        let mapped = basis.members.into_iter().filter(|(id, _, _)| id != workspace)
            .map(|(id, _, key)| (id, key)).collect::<Slots>();
        key = gap(&mapped, index, op)?;
    }
    if key.len() > KEY_BUDGET {
        key = "8".into();
    }
    if key == "8" {
        defer(db)?;
    }
    let latest: i64 = db.query_row(
        "SELECT coalesce(max(logical_seq),0) FROM workspace_moves",
        [],
        |r| r.get(0),
    )?;
    require(
        (0..wire::SAFE - 1).contains(&latest),
        Error("workspace_clock_exhausted"),
    )?;
    db.execute(
        "INSERT INTO workspace_moves VALUES(?,?,?,?,?,?,?,?)",
        params![
            op,
            workspace,
            key,
            latest + 1,
            g.device_id,
            left,
            right,
            generation
        ],
    )?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(db: &Connection, members: &[String]) -> Result<()> {
        for (index, member) in members.iter().enumerate() {
            db.execute(
                "INSERT INTO workspaces VALUES(?,'Desk',NULL,?,1,1,NULL)",
                params![member, short_key(index)],
            )?;
        }
        Ok(())
    }

    #[test]
    fn maintenance_compares_winners_and_members_without_touching_history() -> Result<()> {
        let (_dir, _proof, root) = crate::workspace::tests::create()?;
        let stores = root.inner.lock().unwrap();
        let db = stores.db[1].unchecked_transaction()?;
        let space = &stores.g.space_id;
        let ids = (0..4).map(|_| id()).collect::<Result<Vec<_>>>()?;
        fixture(&db, &ids)?;
        let deleted = proposal(&db, space, &id()?, &id()?)?;
        db.execute(
            "UPDATE workspaces SET deleted_at=1 WHERE workspace_id=?",
            [&ids[3]],
        )?;
        assert_eq!(install(&db, space, &deleted), Err(CONFLICT));
        let stale = proposal(&db, space, &id()?, &id()?)?;
        let movement = json!({"key":short_key(0),"logicalSeq":1,"writerGen":id()?,"opId":id()?,"leftId":"","rightId":ids[1],"listGeneration":space});
        assert!(accept(&db, space, &ids[0], &movement, &Value::Null)?);
        assert_eq!(install(&db, space, &stale), Err(CONFLICT));
        let concurrent = proposal(&db, space, &id()?, &id()?)?;
        let winner = proposal(&db, space, &id()?, &id()?)?;
        install(&db, space, &winner)?;
        assert_eq!(install(&db, space, &concurrent), Err(CONFLICT));
        let original = placement(&db, &ids[0])?;
        project(&db)?;
        assert_eq!(placement(&db, &ids[0])?, original);
        assert_eq!(
            db.query_row("SELECT count(*) FROM workspace_moves", [], |row| row
                .get::<_, usize>(0))?,
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM workspaces WHERE name='Desk' AND updated_at<>1",
                [],
                |row| row.get::<_, usize>(0)
            )?,
            0
        );
        assert_eq!(previous_index(&db, &slots(&db)?, &ids[0])?, None);
        assert!(
            slots(&db)?
                .iter()
                .all(|(member, key)| member != &ids[3] && key.len() <= 9)
        );
        Ok(())
    }

    #[test]
    fn narrow_gap_generates_short_keys_and_stale_gestures_keep_their_anchors() -> Result<()> {
        let (_dir, _proof, root) = crate::workspace::tests::create()?;
        let stores = root.inner.lock().unwrap();
        let db = stores.db[1].unchecked_transaction()?;
        let space = &stores.g.space_id;
        let ids = (0..3).map(|_| id()).collect::<Result<Vec<_>>>()?;
        fixture(&db, &ids)?;
        let mut first = String::new();
        for round in 0..2 {
            for (index, member) in ids.iter().take(2).enumerate() {
                db.execute(
                    "UPDATE workspaces SET position=? WHERE workspace_id=?",
                    params![format!("{}{}", "4".repeat(256), index + 8), member],
                )?;
            }
            let request = id()?;
            let command = json!({"action":"reorder","requestId":request,"workspaceId":ids[2],"leftId":ids[0],"rightId":ids[1],"listGeneration":space});
            local_history::begin(&db, &stores.g.device_id, &request, "platform", &command)?;
            let key = place(&db, &stores, &command)?;
            assert!(key.len() < SOFT_LIMIT);
            db.execute(
                "UPDATE workspaces SET position=? WHERE workspace_id=?",
                params![key, ids[2]],
            )?;
            local_history::finish(&db)?;
            project(&db)?;
            let list = slots(&db)?;
            let index = list.iter().position(|(id, _)| id == &ids[2]).unwrap();
            assert_eq!(list[index - 1].0, ids[0]);
            assert_eq!(list[index + 1].0, ids[1]);
            let basis = current(&db)?.ok_or(BAD)?;
            assert_eq!(basis.depth, round + 1);
            if round == 0 {
                first = basis.generation;
            } else {
                assert_eq!(basis.parent, first);
                assert_eq!(previous_index(&db, &list, &ids[2])?, Some(index));
            }
        }
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM local_commit_edits WHERE entity_kind='workspace'",
                [],
                |row| row.get::<_, usize>(0)
            )?,
            2
        );
        Ok(())
    }

    #[test]
    fn late_moves_cross_two_cuts_in_any_order_and_cannot_resurrect() -> Result<()> {
        let ids = (0..6).map(|_| id()).collect::<Result<Vec<_>>>()?;
        let space = id()?;
        let member = id()?;
        let mut proposal_db = Connection::open_in_memory()?;
        proposal_db.execute_batch(include_str!("../state.sql"))?;
        let source = proposal_db.transaction()?;
        fixture(&source, &ids)?;
        let first = proposal(&source, &space, &id()?, &id()?)?;
        install(&source, &space, &first)?;
        let next = proposal(&source, &space, &id()?, &id()?)?;
        let movement = |logical, left: &str, right: &str| -> Result<Value> {
            Ok(
                json!({"key":"88","logicalSeq":logical,"writerGen":member,"opId":id()?,"leftId":left,"rightId":right,"listGeneration":space}),
            )
        };
        let stale = movement(20, &ids[1], &ids[2])?;
        let mut earlier = movement(11, &ids[2], &ids[0])?;
        earlier["listGeneration"] = json!(first.generation);
        earlier["basis"] = json!(first);
        let mut later = movement(13, "", &ids[0])?;
        later["listGeneration"] = json!(next.generation);
        later["basis"] = json!(next);
        let deleted = movement(26, "", &ids[0])?;
        let events = [(4, &stale), (3, &earlier), (5, &later), (2, &deleted)];
        let mut results = Vec::new();
        for order in [[0, 1, 2, 3, 0], [3, 2, 0, 1, 2], [2, 1, 0, 3, 1]] {
            let db = Connection::open_in_memory()?;
            db.execute_batch(include_str!("../state.sql"))?;
            fixture(&db, &ids)?;
            db.execute(
                "UPDATE workspaces SET deleted_at=1 WHERE workspace_id IN (?,?)",
                params![ids[1], ids[2]],
            )?;
            for index in order {
                let (slot, movement) = events[index];
                accept(&db, &space, &ids[slot], movement, &Value::Null)?;
                project(&db)?;
            }
            assert_eq!(current(&db)?, Some(next.clone()));
            let list = slots(&db)?;
            assert_eq!(
                list.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                vec![&ids[3], &ids[5], &ids[0], &ids[4]]
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM workspace_moves", [], |r| r
                    .get::<_, usize>(0))?,
                4
            );
            results.push(list);
        }
        assert!(results.windows(2).all(|pair| pair[0] == pair[1]));
        Ok(())
    }

    #[test]
    fn parallel_additions_above_create_limit_still_open() -> Result<()> {
        let (_dir, _proof, root) = crate::workspace::tests::create()?;
        let ids = (0..129).map(|_| id()).collect::<Result<Vec<_>>>()?;
        {
            let stores = root.inner.lock().unwrap();
            let tx = stores.db[1].unchecked_transaction()?;
            let count = slots(&tx)?.len();
            fixture(&tx, &ids[count..127])?;
            fixture(&tx, &ids[127..128])?;
            fixture(&tx, &ids[128..])?;
            tx.commit()?;
        }
        let first = root.read_workbench()?;
        let mut request = json!({"limit":32});
        let mut page = first.clone();
        let mut seen = BTreeSet::new();
        loop {
            for row in page["workspaces"].as_array().ok_or(BAD)? {
                assert!(seen.insert(row["id"].as_str().unwrap().to_owned()));
            }
            if page["nextCursor"].is_null() {
                break;
            }
            request["cursor"] = page["nextCursor"].clone();
            page = root.workbench_page(&request, "")?;
        }
        assert_eq!(seen.len(), 129);
        assert!(!page["previousCursor"].is_null());
        assert_eq!(
            root.workbench_page(&json!({"limit":31,"cursor":first["nextCursor"]}), ""),
            Err(CONFLICT)
        );
        let target = &ids[128];
        {
            let stores = root.inner.lock().unwrap();
            let tx = stores.db[1].unchecked_transaction()?;
            for i in 0..2049 {
                tx.execute(
                    "INSERT INTO workspace_panels VALUES(?,?,'notes','main',1,1,NULL)",
                    params![id()?, &ids[1 + i % 128]],
                )?;
            }
            tx.commit()?;
        }
        let window = root.workbench_page(&json!({"workspaceId":target}), "")?;
        assert_eq!(window["panels"].as_array().unwrap().len(), 16);
        let stores = root.inner.lock().unwrap();
        let db = &stores.db[1];
        let total: i64 = db.query_row("SELECT count(*) FROM panel_directory", [], |r| r.get(0))?;
        assert!(total >= 2049);
        for query in [
            "SELECT workspace_id FROM workspaces INDEXED BY workspace_positions WHERE deleted_at IS NULL AND (position,workspace_id) > ('','') ORDER BY position,workspace_id LIMIT 32",
            "SELECT panel FROM panel_directory WHERE workspace='board' AND detached=0 ORDER BY stamp,panel",
        ] {
            let plan: String =
                db.query_row(&format!("EXPLAIN QUERY PLAN {query}"), [], |r| r.get(3))?;
            println!(
                "WORKBENCH_PAGE {}",
                json!({"summaryIds":seen.len(),"panels":total,"expanded":16,"plan":plan})
            );
            assert!(plan.contains("SEARCH"));
        }
        drop(stores);
        {
            let stores = root.inner.lock().unwrap();
            stores.db[1].execute(
                "UPDATE workspaces SET deleted_at=2 WHERE workspace_id IN (?,?,?)",
                params![ids[2], ids[3], ids[4]],
            )?;
        }
        let orphans = root.read_workbench()?;
        assert_eq!(orphans["displaced"].as_array().unwrap().len(), 32);
        let tail = root.workbench_page(&json!({"orphanCursor":orphans["orphanNext"]}), "")?;
        assert_eq!(tail["displaced"].as_array().unwrap().len(), 16);
        let back = root.workbench_page(&json!({"orphanCursor":tail["orphanPrevious"]}), "")?;
        assert_eq!(back["displaced"], orphans["displaced"]);
        assert_eq!(
            root.workbench_page(&json!({"cursor":orphans["orphanNext"]}), ""),
            Err(CONFLICT)
        );
        println!("WORKBENCH_ORPHANS first=32 last=16 back=32 wrongDomain=conflict");
        Ok(())
    }
}
