use super::*;

impl Session<'_> {
    pub(in crate::workspace::records::session::mutations::query) fn timed_window(
        &self,
        snapshot: &Snapshot,
        request: &Value,
        scope: &str,
        decode: impl Fn(&str, Stored) -> Result<(Value, Map<String>)>,
    ) -> Result<Value> {
        let key = string(request, "typeKey");
        let relation = &request["related"];
        let target = string(relation, "typeKey");
        let timing = &relation["timing"];
        let lower = timing["fromMs"].as_i64().ok_or(ARG)?;
        let upper = timing["untilMs"].as_i64().ok_or(ARG)?;
        require(
            lower >= 0 && lower < upper && request["window"] == true,
            ARG,
        )?;
        let group = collection(&self.module, key);
        let cursor = string(request, "cursor");
        let signer = &self.root.cursor_key;
        let sign = |position: &str| {
            let tag = ring::hmac::sign(signer, format!("{scope}/{position}").as_bytes());
            format!("{position}.{}", URL_SAFE.encode(tag))
        };
        let position = if cursor.is_empty() {
            ""
        } else {
            let (position, tag) = cursor.split_once('.').ok_or(ARG)?;
            ring::hmac::verify(
                signer,
                format!("{scope}/{position}").as_bytes(),
                &URL_SAFE.decode(tag).map_err(|_| ARG)?,
            )
            .map_err(|_| CONFLICT)?;
            position
        };
        let mut building = None;
        let mut entries = Vec::new();
        if position.is_empty() || position.starts_with('+') {
            let plan = typed::schema(&snapshot.state, &self.module, target)?;
            let mut index = self.secondary(snapshot, relation, plan.as_ref())?;
            index.revision = snapshot.related_revision.ok_or(ARG)?;
            let column = |name: &str| -> Result<&str> {
                require(
                    valid_field(name) && self.authority.field(target, name, false),
                    DENY,
                )?;
                Ok(&index.fields.get(name).ok_or(ARG)?.id)
            };
            let condition = column(string(timing, "condition"))?;
            let matching = relation["match"].as_str().map(column).transpose()?;
            let columns = timing["columns"].as_object().ok_or(ARG)?;
            let (indexed, _) = index.ready(self.root)?;
            let selection = if matching.is_some() {
                "SELECT entity_id FROM record_index_rows WHERE collection=?1 AND field_id=?2 AND deleted=0 AND text_key=?3"
            } else {
                "SELECT ?3 AS entity_id"
            };
            let mut query = indexed.prepare(&format!("SELECT stamp.number_key FROM ({selection}) linked
                JOIN record_index_rows state ON state.collection=?1 AND state.field_id=?4 AND state.entity_id=linked.entity_id
                JOIN record_index_rows stamp ON stamp.collection=?1 AND stamp.field_id=?5 AND stamp.entity_id=linked.entity_id
                WHERE state.deleted=0 AND state.text_key=?6 AND stamp.number_key IS NOT NULL LIMIT 2"))?;
            let mut source = snapshot.state.prepare_cached("SELECT revision,created_at,updated_at,deleted,payload,entity_id
                FROM sparse_records WHERE collection=? AND deleted=0 AND entity_id>? ORDER BY entity_id LIMIT 129")?;
            let mut rows = source.query(params![group, position.trim_start_matches('+')])?;
            let mut last = String::new();
            let mut count = 0;
            while let Some(row) = rows.next()? {
                if count == 128 {
                    building = Some(sign(&format!("+{last}")));
                    break;
                }
                count += 1;
                last = row.get(5)?;
                let record = decode(&last, stored_row(row)?)?.0;
                if record[string(timing, "active")] != true {
                    continue;
                }
                let owner = string(&record, string(relation, "owner"));
                let selected = string(&record, string(timing, "choose"));
                let field_name = columns.get(selected).and_then(Value::as_str).ok_or(ARG)?;
                let offset = record[string(timing, "offset")].as_i64().ok_or(ARG)?;
                let mut instants = query.query(params![
                    index.group,
                    matching,
                    owner,
                    condition,
                    column(field_name)?,
                    string(timing, "equals")
                ])?;
                if let Some(row) = instants.next()? {
                    let due = row
                        .get::<_, i64>(0)?
                        .checked_sub(offset)
                        .and_then(|t| t.checked_mul(1000))
                        .ok_or(ARG)?;
                    require(instants.next()?.is_none(), CONFLICT)?;
                    if (lower..upper).contains(&due) {
                        entries.push((due, last.clone()));
                    }
                }
            }
        }
        let ids = {
            let stores = read_lock(self.root);
            require(stores.g == snapshot.generation, CHANGED)?;
            let db = &stores.db[3];
            db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS timed_positions(
                signature TEXT PRIMARY KEY, owner TEXT, revision INTEGER, linked INTEGER, touched INTEGER) WITHOUT ROWID;
                CREATE TEMP TABLE IF NOT EXISTS timed_keys(
                signature TEXT, due INTEGER, entity TEXT, PRIMARY KEY(signature,due,entity)) WITHOUT ROWID;
                CREATE TEMP TRIGGER IF NOT EXISTS forget_timing AFTER DELETE ON timed_positions
                BEGIN DELETE FROM timed_keys WHERE signature=OLD.signature; END;")?;
            let tx = db.unchecked_transaction()?;
            if cursor.is_empty() {
                tx.execute(
                    "DELETE FROM timed_positions WHERE touched<unixepoch()-3600
                     OR (owner=? AND (revision<? OR linked<?))",
                    params![group, snapshot.revision, snapshot.related_revision],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO timed_positions VALUES(?,?,?,?,unixepoch())",
                    params![scope, group, snapshot.revision, snapshot.related_revision],
                )?;
            }
            require(
                tx.execute(
                    "UPDATE timed_positions SET touched=unixepoch() WHERE signature=?",
                    [scope],
                )? == 1,
                CONFLICT,
            )?;
            if !entries.is_empty() {
                tx.execute("INSERT OR IGNORE INTO timed_keys SELECT ?,value->>0,value->>1 FROM json_each(?)",params![scope,serde_json::to_string(&entries)?])?;
            }
            tx.commit()?;
            if let Some(cursor) = building {
                return Ok(json!({"items":[],"nextCursor":cursor}));
            }
            let (due, entity) = if let Some((millis, id)) = position.split_once('/') {
                (millis.parse::<i64>().map_err(|_| ARG)?, id)
            } else {
                (0, "")
            };
            db.prepare_cached("SELECT due,entity FROM timed_keys WHERE signature=? AND (due,entity)>(?,?) ORDER BY due,entity LIMIT ?")?
                .query_map(params![scope,due,entity,number(request,"limit")+1],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut items = Vec::new();
        let mut bytes = 0;
        let mut next = None;
        for (due, id) in &ids {
            let record = load_row(&snapshot.state, &group, id)?.ok_or(CHANGED)?;
            let item = decode(id, record)?.0;
            bytes += encode(&item)?.len();
            if bytes > 14336 || items.len() == number(request, "limit") as usize {
                require(!items.is_empty(), LIMIT)?;
                break;
            }
            items.push(item);
            next = Some(sign(&format!("{due}/{id}")));
        }
        if items.len() == ids.len() {
            next = None;
        }
        Ok(json!({"items":items,"nextCursor":next}))
    }
}
