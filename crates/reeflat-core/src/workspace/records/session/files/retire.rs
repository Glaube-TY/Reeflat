use super::*;
impl Session<'_> {
    pub(super) fn settle(&self, s: &Stores, c: &Control) -> Result<()> {
        let Some(draft) = self.draft(s, &c.request, false)? else {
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
        require(bytes == draft.bytes, UNKNOWN)?;
        let prior = if c.expected_revision == 0 {
            None
        } else {
            Some(self.file_version(s, &c.file, Some(c.expected_revision))?)
        };
        self.materialize(s, c, prior.as_ref(), &bytes, false)?;
        self.cleanup(s, c)
    }
    pub(super) fn cleanup(&self, s: &Stores, c: &Control) -> Result<()> {
        let cleanup = s.db[3].unchecked_transaction()?;
        for table in ["plugin_file_write_intents", "plugin_file_uploads"] {
            cleanup.execute(
                &format!(
                    "DELETE FROM {table} WHERE request_id=? AND installation_id=? AND module_key=?"
                ),
                params![c.request, self.installation, self.module],
            )?;
        }
        cleanup.commit()?;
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
                fs::remove_file(&path)?;
                pin.sync()?
            }
            db.execute(
                "DELETE FROM managed_object_retirements WHERE object_id=?",
                [object],
            )?;
        }
        Ok(())
    }
}
