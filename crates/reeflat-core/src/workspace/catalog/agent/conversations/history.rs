use super::*;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Browse {
    window: bool,
    grouped: bool,
    archived: bool,
    external: bool,
    cursor: String,
    around: String,
    query: String,
    folded: Vec<String>,
    id: String,
}

fn phrase(text: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for character in text.chars().flat_map(char::to_lowercase) {
        write!(result, "{:x} ", character as u32).unwrap();
    }
    result
}

impl Store<'_> {
    fn index_segment(&self, key: &str, sid: &str, text: &str, overlap: &mut String) -> Result<()> {
        let mut remaining = text;
        while !remaining.is_empty() {
            let part = clip(remaining, 16384);
            overlap.push_str(part);
            self.db.execute(
                "INSERT INTO agent_text VALUES(?,?,?)",
                params![self.scope, key, sid],
            )?;
            self.db.execute(
                "INSERT INTO agent_words(rowid,tokens) VALUES(?,?)",
                params![self.db.last_insert_rowid(), phrase(overlap)],
            )?;
            let boundary = overlap.floor_char_boundary(overlap.len().saturating_sub(256));
            overlap.drain(..boundary);
            remaining = &remaining[part.len()..];
        }
        Ok(())
    }
    fn rebuild_search(&self) -> Result<()> {
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='agent_words')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            self.db.execute_batch(
                "CREATE VIRTUAL TABLE temp.agent_words USING fts5(tokens,tokenize='ascii');
                 INSERT OR REPLACE INTO agent_dirty SELECT scope,setting_key FROM app_settings WHERE scope GLOB 'agent:*' AND (setting_key GLOB 'message:*' OR setting_key GLOB 'session:*');"
            )?;
        }
        let mut work = self.db.prepare(
            "SELECT setting_key FROM agent_dirty WHERE scope=? ORDER BY setting_key LIMIT 32",
        )?;
        loop {
            let keys = work
                .query_map([&self.scope], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if keys.is_empty() {
                break;
            }
            for key in keys {
                self.db.execute("DELETE FROM agent_words WHERE rowid IN (SELECT rowid FROM agent_text WHERE scope=? AND setting_key=?)",params![self.scope,key])?;
                self.db.execute(
                    "DELETE FROM agent_text WHERE scope=? AND setting_key=?",
                    params![self.scope, key],
                )?;
                if let Some(sid) = key.strip_prefix("session:") {
                    if let Some(session) = self.read::<Conversation>(&key)? {
                        if session.external != Some(true) {
                            self.index_segment(&key, sid, &session.title, &mut String::new())?;
                            for message in session.messages {
                                self.index_segment(&key, sid, &message.text, &mut String::new())?;
                            }
                        }
                    }
                } else if let Some(message) = self.read::<Message>(&key)? {
                    let sid = key.get(8..44).ok_or(BAD)?;
                    let mut overlap = String::new();
                    for part in 0..message.text_parts {
                        let body: String = self
                            .read(&format!("agent-part:{}:{part:016}", message.text_key))?
                            .ok_or(BAD)?;
                        self.index_segment(&key, sid, &body, &mut overlap)?;
                    }
                    self.index_segment(&key, sid, &message.text, &mut overlap)?;
                }
                self.db.execute(
                    "DELETE FROM agent_dirty WHERE scope=? AND setting_key=?",
                    params![self.scope, key],
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn browse(&self, op: &str, input: Value) -> Result<Value> {
        let mut view: Browse = parse(input)?;
        view.query = view.query.trim().to_lowercase();
        let search = op == "sessions.search";
        let folders = op == "groups.list";
        require(
            search == !view.query.is_empty()
                && view.query.len() <= 256
                && !view.query.contains('\0')
                && (view.id.is_empty() || is_id(&view.id))
                && (view.around.is_empty() || is_id(&view.around))
                && view.folded.iter().all(|key| is_id(key))
                && (!view.external || op == "sessions.list" && !view.grouped)
                && (!view.grouped || !folders)
                && (view.cursor.is_empty() || view.window && view.around.is_empty()),
            INVALID,
        )?;
        self.shelf()?;
        self.db.execute(
            "INSERT OR IGNORE INTO agent_epoch VALUES(?,?)",
            params![self.scope, id()?],
        )?;
        let revision: String = self.db.query_row(
            "SELECT revision FROM agent_epoch WHERE scope=?",
            [&self.scope],
            |r| r.get(0),
        )?;
        let binding = digest(
            json!([
                revision,
                op,
                view.query,
                view.archived,
                view.external,
                view.grouped,
                view.folded,
                view.id
            ])
            .to_string(),
        );
        let mut rank = String::new();
        let mut anchor = String::new();
        let mut reverse = false;
        let mut include = false;
        if !view.cursor.is_empty() {
            let (saved, key, identifier, prior): (String, String, String, bool) =
                serde_json::from_slice(&B64.decode(&view.cursor).map_err(|_| INVALID)?)
                    .map_err(|_| INVALID)?;
            require(saved == binding, CONFLICT)?;
            (rank, anchor, reverse) = (key, identifier, prior);
        } else if !view.around.is_empty() {
            if let Some(pair)=self.db.query_row("SELECT rank,id FROM agent_shelf WHERE scope=? AND setting_key IN (?,?) AND archive=? AND external=?",
                params![self.scope,format!("session:{}",view.around),format!("group:{}",view.around),view.archived,view.external],|r|Ok((r.get(0)?,r.get(1)?))).optional()? {
                (rank,anchor)=pair;
                include=true;
            }
        }
        let mut filter = if folders {
            "kind='group'"
        } else if view.grouped && !view.archived && !search {
            "kind IN ('group','session')"
        } else {
            "kind='session'"
        }
        .to_owned();
        if view.grouped && !view.folded.is_empty() && !search && !view.archived {
            filter.push_str(" AND gid NOT IN (SELECT value FROM json_each(?6))");
        }
        if !view.id.is_empty() {
            filter.push_str(" AND id=?7");
        }
        if view.external {
            filter.push_str(" AND expires>unixepoch()");
        }
        if search {
            self.rebuild_search()?;
            filter.push_str(" AND id IN (SELECT t.sid FROM agent_words JOIN agent_text t ON t.rowid=agent_words.rowid WHERE t.scope=?1 AND agent_words MATCH ?8)");
        }
        let (order, compare) = if reverse {
            ("DESC", "<")
        } else if include {
            ("ASC", ">=")
        } else {
            ("ASC", ">")
        };
        let ordering = if !view.window && !folders && !search {
            String::from("modified DESC,id DESC")
        } else {
            format!("rank {order},id {order}")
        };
        let sql = format!(
            "SELECT rank,id,kind FROM agent_shelf WHERE scope=?1 AND external=?2 AND archive=?3 AND (rank,id){compare}(?4,?5) AND {filter} ORDER BY {ordering} LIMIT ?9"
        );
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt
            .query_map(
                params![
                    self.scope,
                    view.external,
                    view.archived,
                    rank,
                    anchor,
                    serde_json::to_string(&view.folded)?,
                    view.id,
                    format!("\"{}\"", phrase(&view.query)),
                    25
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > 24;
        rows.truncate(24);
        if reverse {
            rows.reverse();
        }
        let mut items = Vec::new();
        for (_, key, kind) in &rows {
            if kind == "group" {
                let mut group = json!(self.group(key)?.ok_or(BAD)?);
                if view.grouped {
                    group["count"] = json!(self.db.query_row(
                        "SELECT count(*) FROM agent_shelf WHERE scope=? AND gid=? AND archive=0",
                        params![self.scope, key],
                        |r| r.get::<_, i64>(0)
                    )?);
                }
                items.push(group);
            } else {
                items.push(self.session(key)?.summary());
            }
        }
        if !view.window {
            return Ok(Value::Array(items));
        }
        let token = |prev: bool| {
            let row = if prev { rows.first() } else { rows.last() }?;
            let present = if prev == reverse {
                more
            } else {
                !anchor.is_empty()
            };
            present.then(|| B64.encode(json!([binding, row.0, row.1, prev]).to_string()))
        };
        let archived=self.db.query_row("SELECT count(*) FROM agent_shelf WHERE scope=? AND kind='session' AND archive=1 AND external=0",[&self.scope],|r|r.get::<_,i64>(0))?;
        Ok(
            json!({"items":items,"nextCursor":token(false),"previousCursor":token(true),"archivedCount":archived}),
        )
    }
}
