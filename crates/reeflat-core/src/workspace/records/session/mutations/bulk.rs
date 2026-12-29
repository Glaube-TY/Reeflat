use super::*;

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
struct Batch {
    request: String,
    fingerprint: String,
    next: String,
    count: u64,
}

#[derive(Serialize, Deserialize, Default)]
pub(in crate::workspace::records::session) struct ImportProgress {
    pub(in crate::workspace::records::session) rows: u64,
    pub(in crate::workspace::records::session) batches: u64,
    terminal: Option<String>,
}
impl ImportProgress {
    pub(in crate::workspace::records::session) fn request(&self, scope: &str, key: &str) -> String {
        derived(&format!("{scope}/{key}/batch/{}", self.rows))
    }
    pub(in crate::workspace::records::session) fn advance(
        &mut self,
        count: u64,
        finished: bool,
    ) -> Result<()> {
        require(self.terminal.is_none(), CONFLICT)?;
        self.rows = self.rows.checked_add(count).ok_or(LIMIT)?;
        self.batches = self.batches.checked_add(1).ok_or(LIMIT)?;
        if finished {
            self.terminal = Some("completed".into());
        }
        Ok(())
    }
    pub(in crate::workspace::records::session) fn terminal(&self) -> bool {
        self.terminal.is_some()
    }
}

#[derive(Serialize, Deserialize)]
struct Job {
    collection: String,
    source: String,
    expected: String,
    #[serde(flatten)]
    progress: ImportProgress,
    pending: Option<Batch>,
    release: Option<String>,
    error: Option<String>,
}

fn chunk_hash(chunk: &str, next: &str) -> Result<String> {
    require(next.is_empty() || valid_digest(next), ARG)?;
    require(chunk.len() <= 7168, LIMIT)?;
    Ok(digest(format!("{next}:{chunk}")))
}

impl Job {
    fn status(&self, key: &str) -> Value {
        let state = self
            .progress
            .terminal
            .as_deref()
            .unwrap_or(if self.pending.is_some() {
                "paused"
            } else {
                "ready"
            });
        json!({"jobId":key,"typeKey":self.collection,"sourceHash":self.source,"expectedHash":self.expected,"offset":self.progress.rows,"batches":self.progress.batches,"state":state,"error":self.error})
    }
    fn persist(&self, s: &Stores, scope: &str, key: &str) -> Result<()> {
        if self.progress.terminal() {
            let archive = s.db[0].unchecked_transaction()?;
            archive.execute(
                "INSERT INTO app_settings VALUES(?1||':receipt',?2,?3,?4)",
                params![scope, key, body(self)?, now()],
            )?;
            archive.execute(
                "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
                params![scope, key],
            )?;
            archive.commit()?;
            return Ok(());
        }
        s.db[0].execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
            params![scope, key, body(self)?, now()],
        )?;
        Ok(())
    }
    fn settle(
        &mut self,
        s: &Stores,
        session: &Session<'_>,
        scope: &str,
        key: &str,
    ) -> Result<bool> {
        let Some(batch) = &self.pending else {
            return Ok(false);
        };
        let Some(proof) = receipt(
            &s.db[1],
            &s.g.device_id,
            &batch.request,
            &session.module,
            &batch.fingerprint,
        )?
        else {
            return Ok(false);
        };
        match string(&proof, "outcome") {
            "confirmed" => {
                require(
                    proof["revisions"]
                        .as_array()
                        .is_some_and(|r| r.len() as u64 == batch.count && r.iter().all(|v| v == 1)),
                    BAD,
                )?;
                self.progress.advance(batch.count, batch.next.is_empty())?;
                self.expected.clone_from(&batch.next);
                self.error = None;
            }
            "rejected" => {
                self.error = Some(string(&proof, "error").to_owned());
                self.progress.terminal = Some("failed".into());
            }
            _ => return Err(BAD),
        }
        self.release = Some(batch.request.clone());
        self.pending = None;
        self.persist(s, scope, key)?;
        session.checkpoint("advanced")?;
        self.forget(s, session)?;
        Ok(true)
    }
    fn forget(&mut self, s: &Stores, session: &Session<'_>) -> Result<()> {
        if let Some(request) = self.release.take() {
            match session.report(s, &request, true, None) {
                Ok(_) | Err(MISS) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn discard_uncommitted(&self, s: &Stores, session: &Session<'_>) -> Result<()> {
        if let Some(batch) = &self.pending {
            let runtime = &s.db[3];
            let raw:Option<Vec<u8>>=runtime.query_row("SELECT body FROM plugin_data_write_intents WHERE request_id=? AND installation_id=? AND module_key=? AND outcome='unknown'",params![batch.request,session.installation,session.module],|r|r.get(0)).optional()?;
            if let Some(raw) = raw {
                let candidate = database::fingerprint(
                    &session.installation,
                    &session.module,
                    std::str::from_utf8(&raw).map_err(|_| BAD)?,
                )?;
                require(candidate == batch.fingerprint, CONFLICT)?;
                runtime.execute(
                    "DELETE FROM plugin_data_write_intents WHERE request_id=?",
                    [&batch.request],
                )?;
            }
        }
        Ok(())
    }
}

impl Session<'_> {
    pub(super) fn import_records(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let chunk = string(v, "chunk");
        let next = string(v, "nextHash");
        if op == "data.import.hash" {
            return Ok(json!(chunk_hash(chunk, next)?));
        }
        let scope = format!("record-import:{}:{}", self.installation, self.module);
        let key = string(v, "jobId");
        let db = &s.db[0];
        let saved: Option<String> = db
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope IN (?1,?1||':receipt') AND setting_key=?2",
                params![scope, key],
                |r| r.get(0),
            )
            .optional()?;
        let mut job: Job = if let Some(raw) = saved {
            serde_json::from_str(&raw)?
        } else {
            require(op == "data.import.start", MISS)?;
            let collection = string(v, "typeKey");
            let source = string(v, "sourceHash");
            validate_key(collection)?;
            require(collection != ASSETS && valid_digest(source), ARG)?;
            require(
                db.query_row(
                    "SELECT count(*)<16 FROM app_settings WHERE scope=?",
                    [&scope],
                    |r| r.get(0),
                )?,
                LIMIT,
            )?;
            let job = Job {
                collection: collection.into(),
                source: source.into(),
                expected: source.into(),
                progress: Default::default(),
                pending: None,
                release: None,
                error: None,
            };
            job.persist(s, &scope, key)?;
            job
        };
        if op == "data.import.status" {
            return Ok(job.status(key));
        }
        job.forget(s, self)?;
        match op {
            "data.import.resume" => {
                job.settle(s, self, &scope, key)?;
            }
            "data.import.start" => require(
                v["sourceHash"] == job.source && v["typeKey"] == job.collection,
                CONFLICT,
            )?,
            "data.import.clear" => {
                require(job.progress.terminal(), CONFLICT)?;
                db.execute(
                    "DELETE FROM app_settings WHERE scope=?1||':receipt' AND setting_key=?2",
                    params![scope, key],
                )?;
                return Ok(Value::Null);
            }
            "data.import.cancel" => {
                if job.progress.terminal.is_none() {
                    if !job.settle(s, self, &scope, key)? {
                        job.discard_uncommitted(s, self)?
                    }
                    if job.progress.terminal.is_none() {
                        job.pending = None;
                        job.progress.terminal = Some("cancelled".into());
                        job.persist(s, &scope, key)?;
                    }
                }
            }
            "data.import.advance" => {
                require(
                    job.progress.terminal.is_none() && v["offset"] == job.progress.rows,
                    CONFLICT,
                )?;
                require(chunk_hash(chunk, next)? == job.expected, CHANGED)?;
                if job.settle(s, self, &scope, key)? {
                    return Ok(job.status(key));
                }
                let frame = wire::decode_value(format!(r#"{{"rows":{chunk}}}"#).as_bytes())
                    .map_err(|_| ARG)?;
                require(frame.as_object().is_some_and(|o| o.len() == 1), ARG)?;
                let rows = frame["rows"].as_array().ok_or(ARG)?;
                require((1..=32).contains(&rows.len()), ARG)?;
                let request = job.progress.request(&scope, key);
                let mut commands = Vec::with_capacity(rows.len());
                for (i, values) in rows.iter().enumerate() {
                    let entity = derived(&format!(
                        "{scope}/{key}/row/{}",
                        job.progress.rows + i as u64
                    ));
                    let mut command = json!({"operation":"create","entityId":entity,"typeKey":job.collection,"expectedRevision":0,"values":values});
                    self.validate_mutation(&mut command, true, false)?;
                    commands.push(command)
                }
                let input = json!({"operation":"commit","mutations":commands});
                let raw = canonical(&input)?;
                require(raw.len() <= 7168, LIMIT)?;
                let fingerprint = database::fingerprint(&self.installation, &self.module, &raw)?;
                if let Some(pending) = &job.pending {
                    require(
                        pending.request == request && pending.fingerprint == fingerprint,
                        CONFLICT,
                    )?;
                    job.discard_uncommitted(s, self)?;
                } else {
                    require(
                        receipt(
                            &s.db[1],
                            &s.g.device_id,
                            &request,
                            &self.module,
                            &fingerprint,
                        )?
                        .is_none(),
                        CONFLICT,
                    )?;
                    job.pending = Some(Batch {
                        request: request.clone(),
                        fingerprint,
                        next: next.into(),
                        count: rows.len() as u64,
                    });
                    job.persist(s, &scope, key)?;
                }
                self.checkpoint("prepared")?;
                let result = self.commit_records(s, &request, input, false);
                if let Err(e) = result {
                    if e == UNKNOWN {
                        return Err(e);
                    }
                    if !job.settle(s, self, &scope, key)? {
                        job.error = Some(e.0.into());
                        job.persist(s, &scope, key)?;
                    }
                } else {
                    require(job.settle(s, self, &scope, key)?, UNKNOWN)?;
                }
            }
            _ => return Err(ARG),
        }
        Ok(job.status(key))
    }
}
