use super::*;
use database::UPLOAD_BLOCK;
use drafts::Draft;
use ring::digest::{Context, SHA256};

impl Session<'_> {
    pub(super) fn insert_upload(
        &self,
        db: &Connection,
        control: &Control,
        revision: i64,
        bytes: &[u8],
    ) -> Result<()> {
        require(db.query_row("SELECT count(*)+(SELECT count(*) FROM document_stages)<4096 AND coalesce(sum(total_bytes),0)+?<=41943040 AND count(*) FILTER(WHERE installation_id=?2 AND module_key=?3)+(SELECT count(*) FROM document_stages WHERE installation_id=?2 AND module_key=?3)<128 FROM plugin_file_uploads",
            params![control.size,self.installation,self.module],|row| row.get(0))?,LIMIT)?;
        require(
            db.execute(
                "INSERT OR IGNORE INTO plugin_file_uploads VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    control.request,
                    self.installation,
                    self.module,
                    control.file,
                    control.version,
                    control.object,
                    control.expected_revision,
                    control.size,
                    revision,
                    bytes.len(),
                    control.content_hash,
                    control.extension,
                    control.relative_path,
                    control.mime,
                    control.expected_state,
                    now()
                ],
            )? == 1,
            CONFLICT,
        )?;
        database::allocate_upload(db, &control.request, control.size as usize, bytes)
    }
}

impl Draft {
    pub(super) fn bytes(&self, stores: &Stores) -> Result<Vec<u8>> {
        let db = &stores.db[3];
        if self.upload {
            database::upload_prefix(
                db,
                &self.control.request,
                self.control.size as usize,
                self.received,
            )
        } else {
            Ok(db.query_row(
                "SELECT body FROM plugin_file_write_intents WHERE request_id=?",
                [&self.control.request],
                |row| row.get(0),
            )?)
        }
    }

    pub(super) fn verified(&self, stores: &Stores) -> Result<Vec<u8>> {
        self.control
            .verify_content(self.bytes(stores)?, self.received as u64, BAD)
    }

    fn prefix(&self, session: &Session<'_>, stores: &Stores) -> Result<Context> {
        let cached = session
            .root
            .file_cache
            .lock()
            .unwrap()
            .prefixes
            .get(&self.control.request)
            .filter(|(owner, _)| owner == &session.installation)
            .map(|(_, hash)| hash.clone());
        if let Some(hash) = cached
            && crate::workspace::attachments::hex_digest(hash.clone()) == self.control.content_hash
        {
            return Ok(hash);
        }
        let mut hash = Context::new(&SHA256);
        if self.received > 0 {
            hash.update(&self.bytes(stores)?);
            #[cfg(test)]
            file_cache::measure(|work| {
                work.prefix_reads += 1;
                work.write_hash_bytes += self.received;
            });
        }
        require(
            crate::workspace::attachments::hex_digest(hash.clone()) == self.control.content_hash,
            BAD,
        )?;
        Ok(hash)
    }

    pub(super) fn append(
        &self,
        session: &Session<'_>,
        stores: &Stores,
        input: &Value,
    ) -> Result<Value> {
        let frame = frame(input)?;
        let control = &self.control;
        let received = self.received + frame.len();
        require(
            number(input, "offset") as usize == self.received
                && received as u64 <= control.size
                && self.revision < 9007199254740991,
            CONFLICT,
        )?;
        let db = stores.db[3].unchecked_transaction()?;
        let mut hash = self.prefix(session, stores)?;
        hash.update(&frame);
        let mut written = 0;
        while written < frame.len() {
            let offset = self.received + written;
            let row: i64 = db.query_row(
                "SELECT rowid FROM plugin_file_buffers WHERE request_id=? AND block_index=?",
                params![control.request, offset / UPLOAD_BLOCK],
                |row| row.get(0),
            )?;
            let mut block =
                db.blob_open(rusqlite::MAIN_DB, "plugin_file_buffers", "body", row, false)?;
            let start = offset % UPLOAD_BLOCK;
            let count = (frame.len() - written).min(UPLOAD_BLOCK - start);
            block.write_at(&frame[written..written + count], start)?;
            block.close()?;
            written += count;
            #[cfg(test)]
            file_cache::measure(|work| work.append_bytes += count);
        }
        #[cfg(test)]
        file_cache::measure(|work| {
            work.append_calls += 1;
            work.write_hash_bytes += frame.len();
        });
        require(db.execute("UPDATE plugin_file_uploads SET received_bytes=?,content_hash=?,revision=revision+1 WHERE request_id=? AND revision=? AND received_bytes=?",
            params![received,crate::workspace::attachments::hex_digest(hash.clone()),control.request,self.revision,self.received])? == 1, CONFLICT)?;
        session.checkpoint("append_persisted")?;
        db.commit().map_err(|_| UNKNOWN)?;
        let mut pool = session.root.file_cache.lock().unwrap();
        pool.forget_upload(&control.request);
        pool.prefixes.insert(
            control.request.clone(),
            (session.installation.clone(), hash),
        );
        drop(pool);
        if !session.authority.current() {
            session
                .root
                .file_cache
                .lock()
                .unwrap()
                .revoke(&session.installation);
        }
        Ok(drafts::progress(control, self.revision + 1, received))
    }
}
