use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

impl Session<'_> {
    pub fn import_file_page(
        &self,
        page: &[FileImport],
        cancelled: &AtomicBool,
    ) -> Result<Vec<Result<Value>>> {
        self.check(true)?;
        require(
            (1..=64).contains(&page.len())
                && page.iter().all(|item| item.content.len() <= 65536)
                && page.iter().map(|item| item.content.len()).sum::<usize>() <= 1 << 20,
            LIMIT,
        )?;
        let continuing = || {
            self.check(true)?;
            require(!cancelled.load(Ordering::Acquire), Error("cancelled"))
        };
        continuing()?;
        let hashes = page
            .iter()
            .map(|item| digest(&item.content))
            .collect::<Vec<_>>();
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(!stores.offline, DENY)?;
        let tx = stores.db[1].unchecked_transaction()?;
        let mut outcomes = Vec::with_capacity(page.len());
        for (item, hash) in page.iter().zip(hashes) {
            continuing()?;
            tx.execute_batch("SAVEPOINT import_one")?;
            let outcome = self.import_one(&stores, item, hash);
            if let Err(error) = &outcome {
                if !matches!(*error, ARG | CONFLICT | LIMIT) {
                    return Err(*error);
                }
                tx.execute_batch("ROLLBACK TO import_one")?;
            }
            tx.execute_batch("RELEASE import_one")?;
            outcomes.push(outcome);
        }
        continuing()?;
        tx.commit()?;
        stores.changed();
        self.check(true)?;
        Ok(outcomes)
    }

    fn import_one(&self, s: &Stores, item: &FileImport, hash: String) -> Result<Value> {
        require(
            is_id(&item.file_id) && is_id(&item.request_id) && item.path.starts_with("imports/"),
            ARG,
        )?;
        valid_path(&item.path)?;
        require(item.path.split('/').all(|part| !part.starts_with('.')), ARG)?;
        let extension = Path::new(&item.path)
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(saved) = self.committed(s, &item.request_id)? {
            require(
                saved.file == item.file_id
                    && saved.expected_revision == 0
                    && !saved.content_deleted
                    && saved.content_hash == hash
                    && saved.size == item.content.len() as u64
                    && saved.relative_path == item.path
                    && saved.extension == extension
                    && saved.mime.is_none()
                    && saved.expected_state.is_none(),
                CONFLICT,
            )?;
            return Ok(saved.committed());
        }
        let db = &s.db[1];
        require(!db.prepare_cached("SELECT 1 FROM local_command_receipts WHERE device_id=? AND request_id=? UNION ALL SELECT 1 FROM managed_file_versions WHERE request_id=?")?.exists(params![s.g.device_id,item.request_id,item.request_id])?
            && self.fence(s,&item.request_id)?.is_none() && self.draft(s,&item.request_id,true)?.is_none() && self.draft(s,&item.request_id,false)?.is_none(),CONFLICT)?;
        let mut control=self.new_control(s,&json!({"fileId":item.file_id,"requestId":item.request_id,"expectedRevision":0,"fileExtension":extension,"path":item.path,"totalBytes":item.content.len()}))?;
        control.content_hash = hash;
        control.verify()?;
        require(!db.prepare_cached("SELECT 1 FROM managed_files WHERE module_key=? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?.exists(params![self.module,item.path])?,CONFLICT)?;
        self.check_location(s, &item.file_id, &item.path)?;
        self.store_packed(s, &control, None, &item.content)?;
        Ok(control.committed())
    }

    pub(super) fn store_packed(
        &self,
        s: &Stores,
        c: &Control,
        prior: Option<&Control>,
        bytes: &[u8],
    ) -> Result<()> {
        let command = c.value();
        let control = canonical(&command)?;
        let proof = database::fingerprint(&self.installation, &self.module, &control)?;
        let db = &s.db[1];
        local_history::begin(db, &s.g.device_id, &c.request, &self.module, &command)?;
        self.record_version(s, c, prior, &control, &proof, Some(bytes))?;
        local_history::finish(db)
    }
}
