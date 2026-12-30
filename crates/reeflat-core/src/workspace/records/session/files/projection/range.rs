use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const PAGE: usize = 5;
type Key = (String, String, String);

fn instant(value: &str) -> Result<OffsetDateTime> {
    require(value.len() == 24 && value.ends_with('Z'), ARG)?;
    OffsetDateTime::parse(value, &Rfc3339).map_err(|_| ARG)
}

fn lower_bound(start: OffsetDateTime, exponent: u32) -> Result<String> {
    require(exponent <= 49, ARG)?;
    let Some(earliest) = start.checked_sub(time::Duration::milliseconds(1 << exponent)) else {
        return Ok(String::new());
    };
    earliest
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .map_err(|_| ARG)
}

fn continuation(root: &Root, scope: &str, cursor: &str) -> Result<(Key, usize, bool)> {
    let (key, signature) = cursor.split_once('.').ok_or(ARG)?;
    let decode = |s| URL_SAFE_NO_PAD.decode(s).map_err(|_| ARG);
    ring::hmac::verify(
        &root.cursor_key,
        format!("{scope}/{key}").as_bytes(),
        &decode(signature)?,
    )
    .map_err(|_| CONFLICT)?;
    serde_json::from_slice(&decode(key)?).map_err(|_| ARG)
}

fn token(root: &Root, scope: &str, after: &Key, count: usize, backward: bool) -> Result<String> {
    let key = URL_SAFE_NO_PAD.encode(encode(&(after, count, backward))?);
    let signature = ring::hmac::sign(&root.cursor_key, format!("{scope}/{key}").as_bytes());
    Ok(format!(
        "{key}.{}",
        URL_SAFE_NO_PAD.encode(signature.as_ref())
    ))
}

fn intervals(
    db: &Connection,
    module: &str,
    group: &str,
    range: &Value,
    after: Option<&Key>,
    backward: bool,
) -> Result<(Vec<Key>, usize, Vec<i64>)> {
    let from = string(range, "from");
    let until = string(range, "until");
    let start = instant(from)?;
    require(instant(until)? > start, ARG)?;
    let bounds = range["boundaries"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|v| v.as_str().ok_or(ARG))
        .collect::<Result<Vec<_>>>()?;
    let preview = range["preview"] == true;
    let summary = !bounds.is_empty();
    if summary {
        require(
            bounds.len() <= if preview { 5 } else { 373 }
                && bounds.first() == Some(&from)
                && bounds.last() == Some(&until)
                && bounds.windows(2).all(|p| p[0] < p[1])
                && bounds.iter().all(|v| instant(v).is_ok())
                && after.is_none(),
            ARG,
        )?;
    }
    let mut counts = vec![0_i64; bounds.len()];
    let mut samples = vec![Vec::new(); if preview { bounds.len() } else { 0 }];
    let mut keys = Vec::new();
    let mut total = 0;
    let mut classes = db.prepare_cached(
        "SELECT min(duration_key) FROM file_value_rows WHERE module=? AND group_key=? AND duration_key>?",
    )?;
    let mut count = db.prepare_cached(
        "SELECT count(*) FROM file_value_rows INDEXED BY file_value_periods
         WHERE module=? AND group_key=? AND duration_key=? AND sort_key>=? AND sort_key<? AND end_key>?",
    )?;
    let order = if backward { "DESC" } else { "ASC" };
    let mut seek = db.prepare_cached(&format!(
        "SELECT sort_key,title_key,id,end_key FROM file_value_rows INDEXED BY file_value_periods
         WHERE module=? AND group_key=? AND duration_key=? AND (sort_key,title_key,id)>(?,?,?)
         AND (sort_key,title_key,id)<(?,?,?) AND end_key>?
         ORDER BY sort_key {order},title_key {order},id {order} LIMIT ?"
    ))?;
    let end = (until.to_owned(), String::new(), String::new());
    let mut previous = -1_i64;
    while let Some(power) = classes.query_row(params![module, group, previous], |r| {
        r.get::<_, Option<u32>>(0)
    })? {
        previous = i64::from(power);
        let lower = (lower_bound(start, power)?, String::new(), String::new());
        let bound = after
            .filter(|_| !backward)
            .map_or(&lower, |key| key.max(&lower));
        let upper = after.filter(|_| backward).unwrap_or(&end);
        if !summary && after.is_none() {
            total += count.query_row(params![module, group, power, bound.0, until, from], |r| {
                r.get::<_, usize>(0)
            })?;
        }
        let mut rows = seek.query(params![
            module,
            group,
            power,
            bound.0,
            bound.1,
            bound.2,
            upper.0,
            upper.1,
            upper.2,
            from,
            if summary { -1 } else { PAGE as i64 + 1 }
        ])?;
        while let Some(row) = rows.next()? {
            let key = || -> rusqlite::Result<Key> { Ok((row.get(0)?, row.get(1)?, row.get(2)?)) };
            if !summary {
                keys.push(key()?);
                continue;
            }
            total += 1;
            let begin = row.get::<_, String>(0)?;
            let end = row.get::<_, String>(3)?;
            let first = bounds
                .partition_point(|v| *v <= begin.as_str())
                .saturating_sub(1);
            let last = bounds
                .partition_point(|v| *v < end.as_str())
                .min(bounds.len() - 1);
            counts[first] += 1;
            counts[last] -= 1;
            if preview {
                for sample in &mut samples[first..last] {
                    if sample.len() < 2 || key()? < sample[1] {
                        sample.push(key()?);
                        sample.sort();
                        sample.truncate(2);
                    }
                }
            }
        }
    }
    #[cfg(test)]
    for statement in [&seek, &count, &classes] {
        assert_eq!(
            statement.get_status(rusqlite::StatementStatus::FullscanStep),
            0
        );
        assert_eq!(statement.get_status(rusqlite::StatementStatus::Sort), 0);
    }
    if summary {
        counts.pop();
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        keys.extend(samples.into_iter().flatten());
    }
    keys.sort();
    keys.dedup();
    Ok((keys, total, counts))
}

pub(super) fn query(
    db: &Connection,
    module: &str,
    v: &Value,
    state: &str,
    root: &Root,
) -> Result<Value> {
    let mut range = v["range"].clone();
    let cursor = range.as_object_mut().ok_or(ARG)?.remove("cursor");
    let group = string(&range, "group");
    require(v["schema"]["groups"][group]["range"].is_array(), ARG)?;
    let scope = hash(&(module, state, &v["schema"], &range))?;
    let page = cursor
        .map(|v| continuation(root, &scope, v.as_str().ok_or(ARG)?))
        .transpose()?;
    let after = page.as_ref().map(|(key, _, _)| key);
    let backward = page.as_ref().is_some_and(|(_, _, back)| *back);
    let reminders = range["reminders"] == true;
    let (mut keys, count, counts) = if reminders {
        let from = string(&range, "from");
        let until = range["until"].as_str().unwrap_or("\u{10FFFF}");
        let mut stmt = db.prepare_cached(
            "SELECT reminder_key,id FROM file_value_rows WHERE module=? AND group_key=?
             AND (reminder_key,id)>(?,?) AND reminder_key<? ORDER BY reminder_key,id LIMIT ?",
        )?;
        let keys = stmt
            .query_map(
                params![
                    module,
                    group,
                    after.map_or(from, |k| &k.0),
                    after.map_or(if from.is_empty() { "\u{10FFFF}" } else { "" }, |k| &k.2),
                    until,
                    PAGE + 1
                ],
                |r| Ok((r.get(0)?, String::new(), r.get(1)?)),
            )?
            .collect::<std::result::Result<Vec<Key>, _>>()?;
        (keys, 0, vec![])
    } else {
        intervals(db, module, group, &range, after, backward)?
    };
    let total = page.as_ref().map_or(count, |(_, n, _)| *n);
    let more = counts.is_empty() && keys.len() > PAGE;
    if more {
        if backward {
            keys.drain(..keys.len() - PAGE);
        } else {
            keys.truncate(PAGE);
        }
    }
    let next = if backward || more {
        Some(token(
            root,
            &scope,
            keys.last().ok_or(CONFLICT)?,
            total,
            false,
        )?)
    } else {
        None
    };
    let prior = if !reminders && after.is_some() && (!backward || more) {
        Some(token(
            root,
            &scope,
            keys.first().ok_or(CONFLICT)?,
            total,
            true,
        )?)
    } else {
        None
    };
    let mut load = db.prepare_cached(
        "SELECT payload,revision,version FROM file_value_rows WHERE module=? AND group_key=? AND id=?",
    )?;
    let mut items = Vec::new();
    for (_, _, id) in keys {
        let (payload, revision, version): (String, i64, String) = load
            .query_row(params![module, group, id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let mut fields: Value = serde_json::from_str(&payload)?;
        fields["revision"] = json!(revision);
        fields["versionId"] = json!(version);
        items.push(fields);
    }
    Ok(
        json!({"items":items,"nextCursor":next,"previousCursor":prior,"totalCount":total,"counts":counts}),
    )
}

#[cfg(test)]
impl Session<'_> {
    pub(in crate::workspace) fn seed_json_members(
        &self,
        folder: &str,
        members: &[(String, Value)],
    ) -> Result<()> {
        let mut stores = self.root.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        for (file, payload) in members {
            let bytes = encode(payload)?;
            let mut c = self.new_control(
                &stores,
                &json!({"fileId":file,"requestId":id()?,"expectedRevision":0,
                    "path":format!("{folder}/{file}.json"),"totalBytes":bytes.len(),
                    "fileExtension":"json","mime":"application/json"}),
            )?;
            c.content_hash = digest(&bytes);
            c.verify()?;
            self.store_packed(&stores, &c, None, &bytes)?;
        }
        tx.commit()?;
        stores.changed();
        Ok(())
    }
}
