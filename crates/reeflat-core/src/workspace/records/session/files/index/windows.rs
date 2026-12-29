use super::*;
use ring::hmac;

mod fields;
#[cfg(test)]
mod tests;
mod words;
use words::split;

const UPDATES: &str = "
CREATE TEMP TABLE IF NOT EXISTS document_readers(module TEXT,scope TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE IF NOT EXISTS document_changes(scope TEXT,file TEXT,PRIMARY KEY(scope,file)) WITHOUT ROWID;
CREATE TEMP TRIGGER IF NOT EXISTS index_new_file AFTER INSERT ON main.managed_files BEGIN
 INSERT INTO document_changes SELECT scope,NEW.file_id FROM document_readers WHERE module=NEW.module_key ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS index_file_version AFTER UPDATE ON main.managed_files BEGIN
 INSERT INTO document_changes SELECT scope,NEW.file_id FROM document_readers WHERE module=NEW.module_key ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS index_removed_file AFTER DELETE ON main.managed_files BEGIN
 INSERT INTO document_changes SELECT scope,OLD.file_id FROM document_readers WHERE module=OLD.module_key ON CONFLICT DO NOTHING;
END;";

const PATH_KEY: &str = "lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)";

type Edge = (i64, String);

pub(super) struct Model<'a> {
    db: &'a Connection,
    pub(super) scope: String,
}

impl Model<'_> {
    fn get(&self, field: &str, file: &str) -> Result<Option<String>> {
        Ok(self.db.prepare_cached("SELECT text_key FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?")?
            .query_row(params![self.scope,field,file],|r|r.get(0)).optional()?)
    }

    fn put(&self, field: &str, file: &str, text: &str) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key) VALUES(?,?,?,1,0,?)")?
            .execute(params![self.scope,field,file,text])?;
        Ok(())
    }

    fn remove(&self, field: &str, file: &str) -> Result<()> {
        self.db
            .prepare_cached(
                "DELETE FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?",
            )?
            .execute(params![self.scope, field, file])?;
        Ok(())
    }

    fn place(&self, field: &str, file: &str, number: i64, row: i64) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,number_key) VALUES(?,?,?,?,0,?)")?
            .execute(params![self.scope,field,file,row,number])?;
        Ok(())
    }

    fn ready(&self, state: &str) -> Result<bool> {
        Ok(self.get("status", "source")?.as_deref() == Some(state))
    }

    pub(super) fn ensure(
        &self,
        owner: &Session<'_>,
        stores: &Stores,
        state: &str,
        mut update: impl FnMut(&str, Option<&Control>, i64) -> Result<bool>,
    ) -> Result<Option<Value>> {
        let catalog = &stores.db[1];
        if !catalog
            .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE name='document_readers'")?
            .exists([])?
        {
            catalog.execute_batch(UPDATES)?;
        }
        let new = catalog
            .prepare_cached("INSERT OR IGNORE INTO document_readers VALUES(?,?)")?
            .execute(params![owner.module, self.scope])?
            != 0;
        let pending = || -> Result<bool> {
            Ok(catalog
                .prepare_cached("SELECT 1 FROM document_changes WHERE scope=?")?
                .exists([&self.scope])?)
        };
        let changed = pending()?;
        if !changed && self.ready(state)? {
            return Ok(None);
        }
        let tx = self.db.unchecked_transaction()?;
        let bound = self.get("status", "building")?;
        let resume = bound.as_deref() == Some(state);
        let mut after = self.get("status", "path")?;
        if !resume && !new && !changed && self.get("status", "source")?.is_some() {
            self.put("status", "source", state)?;
            tx.commit()?;
            return Ok(None);
        }
        if !resume && (new || !changed || after.is_some()) {
            after = Some(String::new());
        }
        self.remove("status", "source")?;
        self.put("status", "building", state)?;
        let mut visited = if resume {
            self.get("status", "progress")?
                .unwrap_or_default()
                .parse::<i64>()
                .unwrap_or(0)
        } else {
            0
        };
        let mut completed = Vec::new();
        let mut budget = 0u64;
        let start = std::time::Instant::now();
        let mut catchup = false;
        let mut batch = Vec::new();
        if let Some(path) = after.as_ref() {
            let mut scan = catalog.prepare_cached(&format!("SELECT file_id,{PATH_KEY} FROM managed_files INDEXED BY file_catalog_path WHERE module_key=? AND {PATH_KEY}>? ORDER BY {PATH_KEY} LIMIT 128"))?;
            for row in scan.query_map(params![owner.module, path], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })? {
                batch.push(row?);
            }
            catchup = batch.len() == 128;
        } else {
            let mut dirty = catalog.prepare_cached(
                "SELECT file FROM document_changes WHERE scope=? ORDER BY file LIMIT 128",
            )?;
            for row in dirty.query_map([&self.scope], |r| r.get::<_, String>(0))? {
                batch.push((row?, String::new()));
            }
        }
        let mut paused = false;
        let mut verify = None;
        for (file, path) in batch {
            if !completed.is_empty()
                && (budget >= 1 << 20 || completed.len() >= 32 && start.elapsed().as_millis() >= 36)
            {
                paused = true;
                break;
            }
            owner.check(false)?;
            let control = owner.current_file(stores, &file)?;
            let at = catalog
                .prepare_cached("SELECT created_at FROM managed_files WHERE file_id=?")?
                .query_row([&file], |r| r.get(0))
                .optional()?
                .unwrap_or(0);
            let result = update(&file, control.as_ref(), at);
            if let Err(Error("file_index_seal_required")) = result {
                let c = control.as_ref().ok_or(BAD)?;
                verify = Some(
                    json!({"fileId":file,"revision":c.revision(),"deleted":c.content_deleted,"offset":0,"encoding":"base64"}),
                );
                paused = true;
                break;
            }
            if !result? {
                paused = true;
                break;
            }
            if let Some(c) = control {
                budget = budget.saturating_add(c.size.min(1 << 20));
            }
            if after.is_some() {
                after = Some(path);
            }
            completed.push(file);
            visited += 1;
        }
        if !paused && !catchup {
            after = None;
        }
        if let Some(path) = &after {
            self.put("status", "path", path)?;
        } else {
            self.remove("status", "path")?;
        }
        self.put("status", "progress", &visited.to_string())?;
        owner.check(false)?;
        tx.commit()?;
        for file in completed {
            catalog
                .prepare_cached("DELETE FROM document_changes WHERE scope=? AND file=?")?
                .execute(params![self.scope, file])?;
        }
        if paused || after.is_some() || pending()? {
            let mut page = json!({"items":[],"indexed":visited,"complete":false,"loading":true});
            if let Some(check) = verify {
                page["verifyBlock"] = check;
            }
            return Ok(Some(page));
        }
        let tx = self.db.unchecked_transaction()?;
        self.remove("status", "building")?;
        self.put("status", "source", state)?;
        tx.commit()?;
        Ok(None)
    }
}

impl Session<'_> {
    pub(super) fn model<'a>(&self, s: &'a Stores, kind: &str, shape: &Value) -> Result<Model<'a>> {
        Ok(Model {
            db: &s.db[2],
            scope: format!(
                "file-view/{kind}/{}",
                hash(&(&s.g.state_id, &self.module, shape))?
            ),
        })
    }

    fn index_token(&self, scope: &str, edge: &Edge) -> Result<String> {
        let encoded = URL_SAFE.encode(encode(edge)?);
        let proof = hmac::sign(
            &self.root.cursor_key,
            format!("{scope}/{encoded}").as_bytes(),
        );
        Ok(format!("{encoded}.{}", URL_SAFE.encode(proof)))
    }

    fn position(
        &self,
        scope: &str,
        request: &Value,
        state: &str,
    ) -> Result<(String, Option<Edge>)> {
        let mut query = request.clone();
        let token = query.as_object_mut().ok_or(ARG)?.remove("cursor");
        let stamp = hash(&(scope, state, &self.installation, query))?;
        let Some(cursor) = token else {
            return Ok((stamp, None));
        };
        let (encoded, signature) = cursor
            .as_str()
            .and_then(|token| token.split_once('.'))
            .ok_or(ARG)?;
        hmac::verify(
            &self.root.cursor_key,
            format!("{stamp}/{encoded}").as_bytes(),
            &URL_SAFE.decode(signature).map_err(|_| ARG)?,
        )
        .map_err(|_| CONFLICT)?;
        Ok((
            stamp,
            Some(
                serde_json::from_slice(&URL_SAFE.decode(encoded).map_err(|_| ARG)?)
                    .map_err(|_| ARG)?,
            ),
        ))
    }
}
