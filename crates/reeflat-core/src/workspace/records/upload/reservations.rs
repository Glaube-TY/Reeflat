use super::*;

struct Reservation {
    request: String,
    subject: String,
    dataset: String,
    version: String,
    attachment: String,
    object: String,
    hash: String,
    size: i64,
    stage: String,
    complete: bool,
}

impl Reservation {
    fn matches(&self, manifest: &Manifest) -> bool {
        self.attachment == manifest.attachment_id
            && self.version == manifest.version_id
            && self.object == manifest.object_id
            && self.hash == manifest.sha256
            && self.size == manifest.bytes
    }

    fn resolve(&self, stores: &Stores) -> Result<()> {
        let Some((request, object)) = self.request.split_once('/') else {
            return Ok(());
        };
        let Some(stage) = self
            .stage
            .strip_prefix("files/.platform/attachment-staging/")
        else {
            return Ok(());
        };
        if !valid_digest(stage)
            || !valid_digest(&self.hash)
            || !is_id(request)
            || self.object != object
            || self.size <= 0
        {
            return Ok(());
        }
        let runtime = &stores.db[3];
        let state = &stores.db[1];
        let path = stores
            .path
            .join("files/.platform/attachments")
            .join(&self.hash);
        if !self.complete {
            if present(&stores.path.join(&self.stage))?
                || !present(&path)?
                || recovery::hash_file(&path)? != (self.size as u64, self.hash.clone())
            {
                return Ok(());
            }
            runtime.execute("UPDATE sparse_uploads SET received=bytes,prefix_hash=sha256 WHERE request=? AND stage=?",params![self.request,self.stage])?;
        }
        let envelope: Option<String> = state
            .query_row(
                "SELECT envelope FROM sparse_journal WHERE request=?",
                [request],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(envelope) = envelope {
            let transaction = Envelope::decode(envelope.as_bytes())?.transaction;
            if transaction.request == request
                && transaction.dataset == self.dataset
                && transaction.author == self.subject
                && transaction
                    .operations
                    .iter()
                    .filter_map(|op| op.manifest.as_ref())
                    .any(|m| self.matches(m))
            {
                runtime.execute(
                    "DELETE FROM sparse_uploads WHERE request=? AND stage=?",
                    params![self.request, self.stage],
                )?;
                return Ok(());
            }
        }
        let confirmed:Option<(String,String,String,String)>=state.query_row("SELECT c.owner_domain_key,c.command_json,r.request_fingerprint,r.result_json FROM local_commits c JOIN local_command_receipts r USING(device_id,request_id,owner_domain_key) WHERE c.device_id=? AND c.request_id=? AND c.finished=1",params![stores.g.device_id,request],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).optional()?;
        if let Some((module,command,fingerprint,proof))=confirmed {
            if fingerprint==database::fingerprint(&self.subject,&module,&command)? && self.matches_intent(&module,&command)? {
                let receipt=recovery::receipt(&proof)?;
                if receipt["outcome"]=="confirmed" && let Some(revision)=receipt["revisions"][0].as_i64() {
                    let tx=runtime.unchecked_transaction()?;
                    tx.execute("UPDATE plugin_data_write_intents SET outcome='confirmed',result_revision=? WHERE request_id=? AND installation_id=? AND module_key=? AND body=? AND outcome='unknown'",params![revision,request,self.subject,module,command.as_bytes()])?;
                    tx.execute("DELETE FROM sparse_uploads WHERE request=? AND stage=?",params![self.request,self.stage])?;
                    tx.commit()?;
                }
            }
        } else if let Some((module,command))=runtime.query_row("SELECT module_key,cast(body AS TEXT) FROM plugin_data_write_intents WHERE request_id=? AND installation_id=? AND outcome='unknown'",params![request,self.subject],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).optional()?
            && self.matches_intent(&module,&command)?
            && !state.prepare("SELECT 1 FROM local_commits WHERE device_id=?1 AND request_id=?2 UNION ALL SELECT 1 FROM local_command_receipts WHERE device_id=?1 AND request_id=?2 UNION ALL SELECT 1 FROM sparse_objects WHERE object_id=?3")?.exists(params![stores.g.device_id,request,self.object])?
            && present(&path)? && recovery::hash_file(&path)?==(self.size as u64,self.hash.clone())
        {
            runtime.execute("DELETE FROM plugin_data_write_intents WHERE request_id=? AND outcome='unknown' AND body=?",params![request,command.as_bytes()])?;
        }
        Ok(())
    }

    fn matches_intent(&self, module: &str, command: &str) -> Result<bool> {
        let input: Value = serde_json::from_str(command)?;
        Ok(
            self.dataset == derived(&format!("reeflat/records/source/{module}"))
                && input["typeKey"] == "reeflat-attachments"
                && input["entityId"] == self.attachment
                && serde_json::from_value::<Manifest>(input["values"]["manifest"].clone())
                    .is_ok_and(|m| self.matches(&m)),
        )
    }
}

impl Stores {
    pub(in crate::workspace) fn settle_sparse_uploads(&self) -> Result<()> {
        let stores = self;
        if stores.offline {
            return Ok(());
        }
        let mut after = String::new();
        let mut query=stores.db[3].prepare("SELECT request,subject,dataset,attachment,version_id,object_id,sha256,bytes,stage,received=bytes FROM sparse_uploads WHERE request>? ORDER BY request LIMIT 32")?;
        loop {
            let batch = query
                .query_map([&after], |row| {
                    Ok(Reservation {
                        request: row.get(0)?,
                        subject: row.get(1)?,
                        dataset: row.get(2)?,
                        attachment: row.get(3)?,
                        version: row.get(4)?,
                        object: row.get(5)?,
                        hash: row.get(6)?,
                        size: row.get(7)?,
                        stage: row.get(8)?,
                        complete: row.get(9)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if batch.is_empty() {
                return Ok(());
            }
            for item in batch {
                item.resolve(stores)?;
                after = item.request;
            }
        }
    }
}
