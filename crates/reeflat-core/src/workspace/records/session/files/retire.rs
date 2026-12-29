use super::*;
impl Session<'_> {
    pub(super) fn settle(&self, s: &Stores, c: &Control) -> Result<()> {
        let Some(draft) = self.draft(s, &c.request, false)? else {
            if let Some(upload) = self.draft(s, &c.request, true)? {
                require(
                    upload.control.value() == c.value() && upload.received as u64 == c.size,
                    UNKNOWN,
                )?;
                c.bytes(s)?;
                return self.cleanup(s, c, false);
            }
            return Ok(());
        };
        require(
            c.value() == draft.control.value()
                && self
                    .current_file(s, &c.file)?
                    .is_some_and(|head| head.version == c.version),
            UNKNOWN,
        )?;
        let bytes = c.bytes(s)?;
        require(bytes == draft.verified(s)?, UNKNOWN)?;
        if c.expected_revision == 0 {
            let (phase, raw, hash, size): (String, String, String, usize) = s.db[3].query_row(
                "SELECT phase, descriptor, descriptor_hash, byte_count FROM plugin_file_projections WHERE module_key=? AND file_id=? AND installation_id=?",
                params![self.module, c.file, self.installation],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            require(raw.len() == size && digest(&raw) == hash, UNKNOWN)?;
            let descriptor: Value = serde_json::from_str(&raw)?;
            if !descriptor["stagingId"].is_null() {
                let key = descriptor["stagingId"].as_str().ok_or(UNKNOWN)?;
                let name = descriptor["location"].as_str().ok_or(UNKNOWN)?;
                require(
                    (phase == "preparing" && key == "pending"
                        || phase == "published" && key != "pending")
                        && descriptor["target"] == c.value()
                        && descriptor["baseline"].is_null()
                        && descriptor["nextLocation"] == ""
                        && !c.content_deleted,
                    UNKNOWN,
                )?;
                self.install_first(s, c, &bytes, name, Some(key))?;
                return self.cleanup(s, c, true);
            }
        }
        let prior = if c.expected_revision == 0 {
            None
        } else {
            Some(self.file_version(s, &c.file, Some(c.expected_revision))?)
        };
        self.materialize_bytes(s, c, prior.as_ref(), &bytes, false)?;
        self.cleanup(s, c, true)
    }
    pub(super) fn cleanup(&self, s: &Stores, c: &Control, ready: bool) -> Result<()> {
        self.check(true)?;
        let cleanup = s.db[3].unchecked_transaction()?;
        if ready {
            projection(&cleanup, &self.installation, c, "ready", None, None)?;
        }
        for table in [
            "plugin_file_write_intents",
            "plugin_file_uploads",
            "document_stages",
        ] {
            cleanup.execute(
                &format!(
                    "DELETE FROM {table} WHERE request_id=? AND installation_id=? AND module_key=?"
                ),
                params![c.request, self.installation, self.module],
            )?;
        }
        self.checkpoint("ready")?;
        cleanup.commit()?;
        self.root
            .file_cache
            .lock()
            .unwrap()
            .forget_upload(&c.request);
        self.flush_retired(s)
    }
    fn flush_retired(&self, s: &Stores) -> Result<()> {
        let db = &s.db[1];
        let runtime = &s.db[3];
        let mut stmt = db.prepare(
            "SELECT object_id,content_hash,size FROM managed_object_retirements WHERE module_key=?",
        )?;
        let objects = stmt
            .query_map([&self.module], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (object, hash, size) in objects {
            require(is_id(&object) && valid_digest(&hash), BAD)?;
            if runtime.prepare("SELECT 1 FROM plugin_file_write_intents WHERE object_id=?1 UNION ALL SELECT 1 FROM plugin_file_uploads WHERE object_id=?1 UNION ALL SELECT 1 FROM plugin_file_projections WHERE json_extract(descriptor,'$.baseline.objectId')=?1 OR json_extract(descriptor,'$.target.objectId')=?1")?.exists([&object])?{continue}
            let path = self.base(s).join(".reeflat/versions").join(&object);
            if !db
                .prepare("SELECT 1 FROM file_objects WHERE object_id=?")?
                .exists([&object])?
                && present(&path)?
            {
                let pin = Pin::new(path.parent().ok_or(UNSAFE)?)?;
                require(recovery::hash_file(&path)? == (size, hash), EXTERNAL)?;
                self.check(true)?;
                pin.verify()?
            }
            db.execute(
                "DELETE FROM managed_object_retirements WHERE object_id=?",
                [object],
            )?;
        }
        Ok(())
    }
}
