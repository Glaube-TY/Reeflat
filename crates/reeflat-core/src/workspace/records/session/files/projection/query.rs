use super::*;
use base64::engine::general_purpose::URL_SAFE;
use ring::hmac;
use rusqlite::params_from_iter;

struct Source {
    sql: String,
    args: Vec<String>,
}

impl Source {
    fn new(projection: &Projection<'_>, parameters: &Value) -> Result<Self> {
        let group = string(parameters, "group");
        let spec = &projection.schema["groups"][group];
        require(!group.is_empty() && spec.is_object(), ARG)?;
        let mut args = vec![projection.module.to_owned(), group.to_owned()];
        let mut sql =
            "FROM file_value_rows r INDEXED BY file_value_order WHERE r.module=? AND r.group_key=?"
                .to_owned();
        if let Some(filters) = parameters["filters"].as_object() {
            for (position, (field, value)) in filters.iter().enumerate() {
                require(spec["facets"][field].is_array(), ARG)?;
                if position == 0 {
                    sql="FROM file_value_terms t CROSS JOIN file_value_rows r ON r.module=t.module AND r.id=t.id WHERE t.module=? AND t.group_key=? AND t.field=? AND t.term=?".into();
                } else {
                    sql.push_str(" AND EXISTS(SELECT 1 FROM file_value_terms m WHERE m.module=r.module AND m.id=r.id AND m.field=? AND m.term=?)");
                }
                args.push(field.to_owned());
                args.push(body(value)?);
            }
        }
        let mut result = Self { sql, args };
        for (field, op) in [("from", ">="), ("until", "<"), ("through", "<=")] {
            if let Some(edge) = parameters[field].as_str() {
                result
                    .sql
                    .push_str(&format!(" AND {}.sort_key{op}?", result.alias()));
                result.args.push(edge.to_owned());
            }
        }
        if let Some(id) = parameters["id"].as_str() {
            require(is_id(id), ARG)?;
            result.sql = result.sql.replace(" INDEXED BY file_value_order", "");
            result.sql.push_str(" AND r.id=?");
            result.args.push(id.to_owned());
        }
        Ok(result)
    }
    fn alias(&self) -> &'static str {
        if self.sql.starts_with("FROM file_value_terms") {
            "t"
        } else {
            "r"
        }
    }
}

#[derive(Default)]
struct Total {
    sum: i128,
    count: u64,
    min: String,
}
fn balance(db: &Connection, module: &str, values: &Value, request: &Value) -> Result<i128> {
    let key = values[string(request, "key")].as_str().ok_or(ARG)?;
    let mut net = values[string(request, "initial")].as_i64().ok_or(ARG)? as i128;
    let mut movements=db.prepare_cached("SELECT r.payload FROM file_value_terms t CROSS JOIN file_value_rows r ON r.module=t.module AND r.id=t.id WHERE t.module=? AND t.group_key=? AND t.field=? AND t.term=?")?;
    let mut rows = movements.query(params![
        module,
        string(request, "group"),
        string(request, "field"),
        body(&key)?
    ])?;
    while let Some(row) = rows.next()? {
        let movement: Value = serde_json::from_str(row.get_ref(0)?.as_str().map_err(|_| BAD)?)?;
        let change = movement[string(request, "value")].as_i64().ok_or(ARG)? as i128;
        let negative = movement[string(request, "key")] == key
            && request["subtract"]
                .as_array()
                .is_some_and(|names| names.contains(&movement[string(request, "direction")]));
        net = net
            .checked_add(if negative { -change } else { change })
            .ok_or(ARG)?;
    }
    Ok(net)
}

fn flush(db: &Connection, module: &str, scope: &str, groups: &mut Map<Total>) -> Result<()> {
    let mut lookup = db.prepare_cached(
        "SELECT amount,n,earliest FROM file_value_groups WHERE module=? AND scope=? AND k=?",
    )?;
    let mut save =
        db.prepare_cached("INSERT OR REPLACE INTO file_value_groups VALUES(?,?,?,?,?,?)")?;
    for (key, mut total) in std::mem::take(groups) {
        if let Some((sum, count, min)) = lookup
            .query_row(params![module, scope, key], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()?
        {
            total.sum = total
                .sum
                .checked_add(sum.parse::<i128>().map_err(|_| BAD)?)
                .ok_or(ARG)?;
            total.count += count;
            total.min = total.min.min(min);
        }
        save.execute(params![
            module,
            scope,
            key,
            total.sum.to_string(),
            total.count,
            total.min
        ])?;
    }
    Ok(())
}

fn aggregate(db: &Connection, source: &Source, request: &Value, scope: &str) -> Result<usize> {
    let module = &source.args[0];
    if let Some(total) = db
        .prepare_cached("SELECT n FROM file_value_plans WHERE module=? AND scope=?")?
        .query_row(params![module, scope], |r| r.get::<_, usize>(0))
        .optional()?
    {
        return Ok(total);
    }
    let tx = db.unchecked_transaction()?;
    if db.query_row(
        "SELECT count(*) FROM file_value_plans WHERE module=?",
        [module],
        |r| r.get::<_, i64>(0),
    )? >= 32
    {
        let oldest: String = db.query_row(
            "SELECT scope FROM file_value_plans WHERE module=? ORDER BY rowid LIMIT 1",
            [module],
            |r| r.get(0),
        )?;
        db.execute(
            "DELETE FROM file_value_groups WHERE module=? AND scope=?",
            params![module, oldest],
        )?;
        db.execute(
            "DELETE FROM file_value_plans WHERE module=? AND scope=?",
            params![module, oldest],
        )?;
    }
    let by = request["by"].as_array().ok_or(ARG)?;
    require(by.len() <= 8, ARG)?;
    let mut groups: BTreeMap<String, Total> = BTreeMap::new();
    let mut statement =
        db.prepare_cached(&format!("SELECT r.payload,r.sort_key,r.id {}", source.sql))?;
    let mut rows = statement.query(params_from_iter(&source.args))?;
    let measure = string(request, "sum");
    while let Some(row) = rows.next()? {
        if request["except"]
            .as_str()
            .is_some_and(|id| row.get::<_, String>(2).is_ok_and(|item| item == id))
        {
            continue;
        }
        let values: Value = serde_json::from_str(row.get_ref(0)?.as_str().map_err(|_| BAD)?)?;
        if let Some(only) = request["only"].as_object()
            && only.iter().any(|(name, value)| values[name] != *value)
        {
            continue;
        }
        let net = if request["balance"].is_object() {
            Some(balance(db, &source.args[0], &values, &request["balance"])?)
        } else {
            None
        };
        let key: &str = row.get_ref(1)?.as_str().map_err(|_| BAD)?;
        let mut include = |part: &Value| -> Result<()> {
            let field = |name: &str| part.get(name).unwrap_or(&values[name]);
            let mut group = by
                .iter()
                .map(|k| {
                    let name = k.as_str().unwrap_or_default();
                    if let Some(target) = request["equals"].get(name) {
                        json!(field(name) == target)
                    } else if let Some((parent, child)) = name.split_once('.') {
                        field(parent)[child].clone()
                    } else {
                        field(name).clone()
                    }
                })
                .collect::<Vec<_>>();
            if let Some(net) = net {
                group.push(json!(net < 0));
            }
            if let Some(target) = request["wherePart"].as_object()
                && target.iter().any(|(name, value)| field(name) != value)
            {
                return Ok(());
            }
            if let Some(choices) = request["whereIn"].as_object()
                && choices.iter().any(|(name, list)| {
                    !list
                        .as_array()
                        .is_some_and(|options| options.contains(field(name)))
                })
            {
                return Ok(());
            }
            if groups.len() >= 256 {
                flush(db, module, scope, &mut groups)?;
            }
            let total = groups.entry(body(&group)?).or_default();
            if let Some(net) = net {
                total.sum = total.sum.checked_add(net).ok_or(ARG)?;
            }
            if !measure.is_empty() {
                let negative = request["negate"]
                    .as_object()
                    .is_some_and(|rules| rules.iter().any(|(name, value)| field(name) == value));
                let magnitude = field(measure).as_i64().ok_or(ARG)? as i128;
                total.sum = total
                    .sum
                    .checked_add(if negative { -magnitude } else { magnitude })
                    .ok_or(ARG)?;
            }
            if total.count == 0 || key < total.min.as_str() {
                total.min = key.to_owned();
            }
            total.count += 1;
            Ok(())
        };
        if let Some(parts) = values[string(request, "split")].as_array() {
            for part in parts {
                include(part)?;
            }
        } else {
            include(&Value::Null)?;
        }
    }
    flush(db, module, scope, &mut groups)?;
    let total = db.query_row(
        "SELECT count(*) FROM file_value_groups WHERE module=? AND scope=?",
        params![module, scope],
        |r| r.get::<_, usize>(0),
    )?;
    db.execute(
        "INSERT INTO file_value_plans VALUES(?,?,?)",
        params![module, scope, total],
    )?;
    tx.commit()?;
    Ok(total)
}

pub(super) fn query(
    projection: &Projection<'_>,
    v: &Value,
    state: &str,
    root: &Root,
) -> Result<Value> {
    let db = projection.db;
    if v["sequence"].is_object() {
        return first_missing(db, projection.module, &v["sequence"], state);
    }
    let source = Source::new(projection, v)?;
    let mut constraints = v.clone();
    let query = constraints.as_object_mut().ok_or(ARG)?;
    query.remove("cursor");
    query.remove("around");
    let scope = hash(&(state, &constraints))?;
    let signer = &root.cursor_key;
    let token = |back: bool, sort: &str, id: &str, total: usize| -> Result<String> {
        let encoded = URL_SAFE.encode(encode(&(back, sort, id, total))?);
        let signature = hmac::sign(signer, format!("{scope}/{encoded}").as_bytes());
        Ok(format!("{encoded}.{}", URL_SAFE.encode(signature)))
    };
    let seek = if let Some(cursor) = v["cursor"].as_str() {
        let (encoded, signature) = cursor.split_once('.').ok_or(ARG)?;
        hmac::verify(
            signer,
            format!("{scope}/{encoded}").as_bytes(),
            &URL_SAFE.decode(signature).map_err(|_| ARG)?,
        )
        .map_err(|_| CONFLICT)?;
        let edge: (bool, String, String, usize) =
            serde_json::from_slice(&URL_SAFE.decode(encoded).map_err(|_| ARG)?).map_err(|_| ARG)?;
        Some(edge)
    } else {
        None
    };
    let mut items = Vec::new();
    let mut previous = None;
    let mut next = None;
    let mut size = 0;
    let total;
    if v["aggregate"].is_object() {
        total = aggregate(db, &source, &v["aggregate"], &scope)?;
        let reverse = seek.as_ref().is_some_and(|edge| edge.0);
        let cursor = seek.as_ref().map(|edge| edge.1.as_str()).unwrap_or("");
        let (op, order) = if reverse { ("<", "DESC") } else { (">", "ASC") };
        let limit = v["limit"].as_u64().unwrap_or(96);
        require((1..=128).contains(&limit), ARG)?;
        let mut stmt=db.prepare_cached(&format!("SELECT k,amount,n,earliest FROM file_value_groups WHERE module=? AND scope=? AND k{op}? ORDER BY k {order} LIMIT ?"))?;
        let mut rows = stmt.query(params![projection.module, scope, cursor, limit + 1])?;
        let mut keys = Vec::new();
        let mut more = false;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let fields: Value = serde_json::from_str(&key)?;
            let value = json!({"keys":fields,"sum":row.get::<_,String>(1)?,"count":row.get::<_,u64>(2)?,"min":row.get::<_,String>(3)?});
            size += encode(&value)?.len();
            if !items.is_empty() && (size > 9000 || items.len() >= limit as usize) {
                more = true;
                break;
            }
            keys.push(key);
            items.push(value);
        }
        if reverse {
            keys.reverse();
            items.reverse();
        }
        if (if reverse { more } else { seek.is_some() })
            && let Some(first) = keys.first()
        {
            previous = Some(token(true, first, "", total)?);
        }
        if (if reverse { seek.is_some() } else { more })
            && let Some(last) = keys.last()
        {
            next = Some(token(false, last, "", total)?);
        }
    } else {
        total = if let Some(edge) = &seek {
            edge.3
        } else {
            db.prepare_cached(&format!("SELECT count(*) {}", source.sql))?
                .query_row(params_from_iter(&source.args), |r| r.get::<_, usize>(0))?
        };
        let limit = v["limit"].as_u64().unwrap_or(16);
        require((1..=32).contains(&limit), ARG)?;
        let reverse = seek.as_ref().is_some_and(|edge| edge.0);
        let op = if reverse { ">" } else { "<" };
        let order = if reverse { "ASC" } else { "DESC" };
        let alias = source.alias();
        let mut args = source.args;
        let mut sql = format!(
            "SELECT r.sort_key,r.id,r.version,r.revision,r.payload {} ",
            source.sql
        );
        let mut anchored = false;
        if let Some((_, sort, id, _)) = &seek {
            sql.push_str(&format!(" AND ({alias}.sort_key,{alias}.id){op}(?,?)"));
            args.extend([sort.clone(), id.clone()]);
        } else if let Some(anchor) = v["around"].as_str()
            && let Some(sort) = db
                .query_row(
                    "SELECT sort_key FROM file_value_rows WHERE module=? AND id=?",
                    params![projection.module, anchor],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
        {
            sql.push_str(&format!(" AND ({alias}.sort_key,{alias}.id)<=(?,?)"));
            args.extend([sort, anchor.to_owned()]);
            anchored = true;
        }
        sql.push_str(&format!(
            " ORDER BY {alias}.sort_key {order},{alias}.id {order} LIMIT {}",
            limit + 1
        ));
        let mut statement = db.prepare_cached(&sql)?;
        let mut rows = statement.query(params_from_iter(&args))?;
        let mut boundaries = Vec::new();
        let mut more = false;
        while let Some(row) = rows.next()? {
            let payload: String = row.get(4)?;
            size += payload.len() + 132;
            if items.len() >= limit as usize || !items.is_empty() && size > 9000 {
                more = true;
                break;
            }
            let mut value: Value = serde_json::from_str(&payload)?;
            value["versionId"] = json!(row.get::<_, String>(2)?);
            value["revision"] = json!(row.get::<_, i64>(3)?);
            boundaries.push((row.get::<_, String>(0)?, row.get::<_, String>(1)?));
            items.push(value);
        }
        if reverse {
            boundaries.reverse();
            items.reverse();
        }
        if (if reverse {
            more
        } else {
            seek.is_some() || anchored
        }) && let Some((sort, id)) = boundaries.first()
        {
            previous = Some(token(true, sort, id, total)?);
        }
        if (if reverse { seek.is_some() } else { more })
            && let Some((sort, id)) = boundaries.last()
        {
            next = Some(token(false, sort, id, total)?);
        }
    }
    Ok(
        json!({"items":items,"nextCursor":next,"previousCursor":previous,"totalCount":total,"state":state}),
    )
}
fn day(raw: &str) -> Result<time::Date> {
    time::Date::parse(
        raw,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| ARG)
}

fn increment(start: time::Date, days: i64, months: i32, index: i32) -> Option<time::Date> {
    if days != 0 {
        return start
            .checked_add(time::Duration::days(days * i64::from(index)))
            .filter(|day| day.year() <= 9999);
    }
    let position =
        start.year() * 12 + i32::from(start.month() as u8) - 1 + months.checked_mul(index)?;
    let year = position / 12;
    if year > 9999 {
        return None;
    }
    let month = time::Month::try_from((position % 12 + 1) as u8).ok()?;
    (1..=start.day())
        .rev()
        .find_map(|n| time::Date::from_calendar_date(year, month, n).ok())
}

fn first_missing(db: &Connection, module: &str, spec: &Value, state: &str) -> Result<Value> {
    let target = string(spec, "target");
    let field = string(spec, "field");
    let days = number(spec, "days");
    let months = i32::try_from(number(spec, "months")).map_err(|_| ARG)?;
    require(
        is_id(target)
            && (days == 0 && (1..=120000).contains(&months)
                || months == 0 && (1..=3660000).contains(&days)),
        ARG,
    )?;
    let mut stmt=db.prepare_cached("SELECT series_key FROM file_value_links WHERE module=? AND field=? AND target=? AND series_key IS NOT NULL ORDER BY series_key")?;
    let mut rows = stmt.query(params![module, field, target])?;
    let start = day(string(spec, "start"))?;
    let mut candidate = Some(start);
    let mut index = 0;
    let mut occupied = false;
    while let Some(row) = rows.next()? {
        occupied = true;
        let Some(required) = candidate else { break };
        let found = day(row.get_ref(0)?.as_str().map_err(|_| BAD)?)?;
        if found > required {
            break;
        }
        if found == required {
            index += 1;
            candidate = increment(start, days, months, index);
        }
    }
    Ok(
        json!({"occupied":occupied,"firstMissing":candidate.map(|date|date.to_string()),"state":state}),
    )
}

#[test]
fn accounting_date_series_boundaries() -> Result<()> {
    let start = day("2024-01-31")?;
    assert_eq!(increment(start, 0, 1, 1), Some(day("2024-02-29")?));
    assert_eq!(increment(start, 0, 1, 2), Some(day("2024-03-31")?));
    assert_eq!(
        increment(day("2024-02-29")?, 0, 12, 1),
        Some(day("2025-02-28")?)
    );
    assert_eq!(increment(day("9999-12-31")?, 7, 0, 1), None);
    assert_eq!(increment(day("9999-12-31")?, 0, 12, 1), None);
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE managed_files(module_key,file_id); CREATE TABLE file_conflicts(file_id);",
    )?;
    db.execute_batch(WATCH)?;
    let target = id()?;
    let mut insert =
        db.prepare("INSERT INTO file_value_links VALUES('test',?1,'date',?2,'','','',0,?3)")?;
    for index in 0..5000 {
        if index != 4307 {
            insert.execute(params![
                index,
                target,
                increment(start, 7, 0, index).unwrap().to_string()
            ])?;
        }
    }
    let found = first_missing(
        &db,
        "test",
        &json!({"target":target,"field":"date","days":7,"start":"2024-01-31"}),
        "",
    )?;
    assert_eq!(
        found["firstMissing"],
        increment(start, 7, 0, 4307).unwrap().to_string()
    );
    println!("ACCOUNTING_SEQUENCE 4999 4307 {}", found["firstMissing"]);
    Ok(())
}
