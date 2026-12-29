use super::*;
pub(super) const ANALYZER: i64 = 1;
pub(super) const SUBSTRING: i64 = 2;
const CHECKS: usize = 256;
fn normalize(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '！'..='～' => char::from_u32(ch as u32 - 65248).unwrap_or(ch),
            '　' => ' ',
            _ => ch,
        })
        .flat_map(char::to_lowercase)
        .collect()
}
fn word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '\u{c0}'..='\u{24f}') && ch.is_alphabetic()
}
fn phrase(text: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    let mut latin = false;
    for ch in text.chars() {
        if word(ch) {
            if !latin {
                result.push_str(" l")
            }
            result.push(ch);
            latin = true;
        } else {
            latin = false;
            if !ch.is_whitespace() {
                if matches!(ch, '\u{3400}'..='\u{9fff}') {
                    result.push(' ');
                    result.push(ch)
                } else {
                    let _ = write!(result, " p{:x}", ch as u32);
                }
            }
        }
    }
    result
}
pub(super) fn substring(text: &str) -> String {
    use std::fmt::Write;
    let mut phrase = String::new();
    for ch in text.chars() {
        let _ = write!(phrase, " u{:x}", ch.to_ascii_lowercase() as u32);
    }
    phrase
}
pub(super) fn tokens(group: &str, text: &str) -> String {
    format!(
        "z{}{}",
        group.replace('-', "").to_ascii_lowercase(),
        phrase(&normalize(text))
    )
}
fn snippet(text: &str, query: &str) -> Option<String> {
    let folded = normalize(text);
    let starts_word = query.starts_with(word);
    let at = folded
        .match_indices(query)
        .find(|(i, _)| !starts_word || !folded[..*i].ends_with(word))?
        .0;
    let first = folded[..at].chars().count().saturating_sub(24);
    Some(text.chars().skip(first).take(144).collect())
}
impl Session<'_> {
    pub(in crate::workspace::records::session::mutations::query) fn search_records(
        &self,
        snapshot: &Snapshot,
        v: &Value,
        plan: Option<&Value>,
    ) -> Result<Value> {
        let key = string(v, "typeKey");
        let declaration = self
            .authority
            .record_search()
            .iter()
            .find(|entry| entry["collection"] == key)
            .ok_or(DENY)?;
        let mut names = Map::new();
        for value in declaration["fields"].as_array().ok_or(DENY)? {
            let name = value.as_str().ok_or(DENY)?;
            if v.get("field").is_none_or(|selected| selected == name)
                && self.authority.field(key, name, false)
            {
                names.insert(field(&self.module, key, name), name);
            }
        }
        require(!names.is_empty() && names.len() <= 8, DENY)?;
        let limit = v["limit"].as_u64().unwrap_or(25) as usize;
        let query = normalize(string(v, "query").trim());
        require(
            (1..=128).contains(&limit)
                && !query.is_empty()
                && query.len() <= 256
                && !query.contains('\0'),
            ARG,
        )?;
        let index = self.secondary(snapshot, v, plan)?;
        let scope = aggregate::scope(
            snapshot,
            self,
            v,
            ("search", index.analyzer, &index.declaration, &names),
        )?;
        let start = aggregate::position(self.root, &scope, v)?;
        let (db, _) = index.ready(self.root)?;
        let expression = format!(
            "z{} AND \"{}\"{}",
            index.group.replace('-', "").to_ascii_lowercase(),
            phrase(&query).trim(),
            if query.ends_with(word) { "*" } else { "" }
        );
        let mut statement=db.prepare("SELECT rowid,entity_id,field_id,revision FROM record_search_fts WHERE record_search_fts MATCH ? AND collection=? AND rowid>? AND field_id IN (SELECT value FROM json_each(?)) ORDER BY rowid LIMIT ?")?;
        let mut candidates = statement.query(params![
            expression,
            index.group,
            start,
            body(&names.keys().collect::<Vec<_>>())?,
            CHECKS + 1
        ])?;
        let mut hits = Vec::new();
        while let Some(row) = candidates.next()? {
            hits.push((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ));
        }
        let mut visited = 0;
        let mut items = Vec::new();
        let mut bytes = 0;
        let mut fetch=snapshot.state.prepare("SELECT r.revision,r.created_at,r.updated_at,r.deleted,r.payload,r.entity_id FROM json_each(?) j CROSS JOIN sparse_records r ON r.entity_id=json_extract(j.value,'$[1]') WHERE r.collection=? AND r.deleted=0")?;
        let mut rows = fetch.query(params![body(&hits)?, index.group])?;
        for (_, id, column, revision) in hits.iter().take(CHECKS) {
            if items.len() == limit {
                break;
            }
            let row = rows.next()?.ok_or(CHANGED)?;
            require(
                row.get_ref(5)?.as_str().map_err(|_| BAD)? == id
                    && row.get::<_, i64>(0)? == *revision,
                CHANGED,
            )?;
            let record = stored_row(row)?;
            let name = names.get(column).ok_or(DENY)?;
            require(self.authority.field(key, name, false), DENY)?;
            let cell = record.cells.get(column).ok_or(CHANGED)?;
            let value = if plan.is_some() {
                typed::decode(cell)?
            } else {
                serde_json::from_str(&cell.value.scalar)?
            };
            if let Some(excerpt) = snippet(value.as_str().ok_or(CHANGED)?, &query) {
                let item =
                    json!({"entityId":id,"field":name,"revision":revision,"excerpt":excerpt});
                let size = encode(&item)?.len() + 1;
                if bytes + size > 15000 {
                    require(!items.is_empty(), LIMIT)?;
                    break;
                }
                bytes += size;
                items.push(item)
            }
            visited += 1;
        }
        let more = visited < hits.len();
        let status = if more && visited == CHECKS {
            "budget"
        } else if more {
            "more"
        } else {
            "complete"
        };
        let next = if more {
            Some(aggregate::token(self.root, &scope, hits[visited - 1].0))
        } else {
            None
        };
        let result = json!({"items":items,"nextCursor":next,"status":status,"checked":visited});
        require(encode(&result)?.len() <= 15360, LIMIT)?;
        Ok(result)
    }
}
