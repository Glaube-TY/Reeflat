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
        if c.expected_revision > 0 {
            self.retire(s, &c.file)?
        }
        Ok(())
    }
    fn retire(&self, s: &Stores, file: &str) -> Result<()> {
        let db = &s.db[1];
        let runtime = &s.db[3];
        if s.db[0].prepare("SELECT 1 FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'")?.exists([format!("device:{}",s.g.device_id)])?
 ||db.prepare("SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain='peer:binding' AND type='space' AND entity_id=?")?.exists([&s.g.space_id])?
 ||db.prepare("SELECT 1 FROM sync_entity_clock WHERE domain='platform' AND type='managed-file' AND entity_id=?")?.exists([file])?
 ||self.has_conflict(s,file)?
 ||runtime.prepare("SELECT 1 FROM plugin_file_write_intents WHERE file_id=?1 UNION ALL SELECT 1 FROM plugin_file_uploads WHERE file_id=?1 UNION ALL SELECT 1 FROM plugin_file_projections WHERE file_id=?1 AND phase!='ready'")?.exists([file])?{return Ok(())}
        let tx = db.unchecked_transaction()?;
        let mut stmt=tx.prepare("SELECT v.version_id,v.object_id FROM managed_file_versions v JOIN managed_files f USING(file_id) WHERE f.file_id=? AND f.module_key=? AND v.revision<f.revision")?;
        let obsolete = stmt
            .query_map(params![file, self.module], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (version, object) in obsolete {
            require(is_id(&version) && is_id(&object), BAD)?;
            tx.execute(
                "DELETE FROM managed_file_versions WHERE version_id=?",
                [&version],
            )?;
            tx.execute("UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='managed-file-version' AND purged_at IS NULL",params![now(),version])?;
            let path = format!("{}/.reeflat/versions/{object}", self.module);
            if tx.execute("INSERT INTO managed_object_retirements SELECT object_id,?,content_hash,size FROM file_objects WHERE object_id=? AND relative_path=? AND NOT EXISTS(SELECT 1 FROM managed_file_versions WHERE object_id=?)",params![self.module,object,path,object])?==1{
 tx.execute("DELETE FROM file_objects WHERE object_id=?",[&object])?;
 tx.execute("UPDATE entity_ownerships SET purged_at=? WHERE entity_id=? AND entity_type_key='file-object' AND purged_at IS NULL",params![now(),object])?;
 }
        }
        tx.commit()?;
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
