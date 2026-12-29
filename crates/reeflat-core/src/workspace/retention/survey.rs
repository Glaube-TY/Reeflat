use super::*;

pub(super) fn open(folder: &Path) -> Result<Connection> {
    let survey = Connection::open_with_flags(
        folder.join("scan.sqlite"),
        rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    survey.execute_batch(
        "PRAGMA synchronous=OFF;
         PRAGMA journal_mode=OFF;
         PRAGMA cache_size=-2048;
         PRAGMA temp_store=FILE;
         CREATE TABLE roots(token BLOB PRIMARY KEY) WITHOUT ROWID;
         CREATE TABLE candidates(fingerprint BLOB PRIMARY KEY,relative TEXT NOT NULL,
             stamp TEXT NOT NULL,hash TEXT NOT NULL,bytes INTEGER NOT NULL) WITHOUT ROWID;
         CREATE TABLE prior(fingerprint BLOB PRIMARY KEY,age INTEGER NOT NULL) WITHOUT ROWID;
         BEGIN",
    )?;
    Ok(survey)
}

impl Cut {
    pub(super) fn collect_roots(&self) -> Result<()> {
        let mut insert = self
            .survey
            .prepare("INSERT OR IGNORE INTO roots VALUES(?)")?;
        for (db, _, _, _) in &self.readers {
            require(
                db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok",
                BAD,
            )?;
            let mut tables = db.prepare(
                "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )?;
            for table in tables.query_map([], |r| r.get::<_, String>(0))? {
                let name = table?;
                if name == "document_seals" {
                    continue;
                }
                let name = name.replace('"', "\"\"");
                let selection = if name == "file_payloads" {
                    "object_id"
                } else {
                    "*"
                };
                let mut stmt = db.prepare(&format!("SELECT {selection} FROM \"{name}\""))?;
                let columns = stmt.column_count();
                let mut rows = stmt.query([])?;
                let mut count = 0_u64;
                while let Some(row) = rows.next()? {
                    count += 1;
                    if count % 128 == 0 {
                        std::thread::yield_now()
                    }
                    for i in 0..columns {
                        use rusqlite::types::ValueRef;
                        if let ValueRef::Text(bytes) | ValueRef::Blob(bytes) = row.get_ref(i)? {
                            for key in bytes.split(|b| !b.is_ascii_hexdigit() && *b != b'-') {
                                if matches!(key.len(), 36 | 64) {
                                    insert.execute([key])?;
                                }
                            }
                        }
                    }
                }
            }
        }
        let transfers = self.base.join("files/.platform/transfers");
        if present(&transfers)? {
            let parent = Pin::new(&transfers)?;
            for entry in fs::read_dir(&transfers)? {
                let entry = entry?;
                let name = entry.file_name();
                let key = name.to_str().ok_or(UNSAFE)?;
                require(
                    !key.starts_with("space-join") && !entry.file_type()?.is_dir(),
                    IN_USE,
                )?;
                if let Some(hash) = key.strip_suffix(".ref") {
                    let relative =
                        String::from_utf8(read(&entry.path(), 512)?).map_err(|_| UNSAFE)?;
                    let target = referenced(&self.base, hash, &relative)?;
                    require(present(&target)? || present(&transfers.join(hash))?, BAD)?;
                    insert.execute([hash.as_bytes()])?;
                    insert.execute([relative.rsplit('/').next().ok_or(UNSAFE)?.as_bytes()])?;
                } else if let Some((digest, _)) = key.split_once('.') {
                    insert.execute([digest.as_bytes()])?;
                }
            }
            parent.verify()?;
        }
        Ok(())
    }

    pub(super) fn candidates(&self, protect: impl Fn(&str) -> Result<bool>) -> Result<u64> {
        let files = self.base.join("files");
        let mut skipped = 0_u64;
        let mut inspected = 0_u64;
        let mut roots = self.survey.prepare("SELECT 1 FROM roots WHERE token=?")?;
        let mut insert = self
            .survey
            .prepare("INSERT INTO candidates VALUES(?,?,?,?,?)")?;
        let mut visit = |location: &str| -> Result<()> {
            let folder = files.join(location);
            if !present(&folder)? {
                return Ok(());
            }
            let pin = Pin::new(&folder)?;
            for entry in fs::read_dir(&folder)? {
                inspected += 1;
                if inspected % 128 == 0 {
                    std::thread::yield_now()
                }
                let entry = entry?;
                let name = entry.file_name();
                let key = name.to_str().ok_or(UNSAFE)?;
                let relative = format!("{location}/{key}");
                if !valid_name(&relative) || roots.exists([key.as_bytes()])? {
                    if key.ends_with(".ref") {
                        skipped += 1;
                    }
                    continue;
                }
                let path = entry.path();
                let stamp = pin.placement_key(&path)?;
                let stage = location == ".platform/attachment-staging";
                let (bytes, hash) = recovery::hash_file(&path)?;
                require(
                    stamp == pin.placement_key(&path)?
                        && (stage || !valid_digest(key) || key == hash),
                    CHANGED,
                )?;
                if roots.exists([hash.as_bytes()])? || protect(key)? || protect(&hash)? {
                    skipped += 1;
                    continue;
                }
                let fingerprint = ring::digest::digest(
                    &ring::digest::SHA256,
                    format!("{relative}\0{stamp}\0{hash}").as_bytes(),
                );
                insert.execute(params![fingerprint.as_ref(), relative, stamp, hash, bytes])?;
            }
            pin.verify()
        };
        visit(".platform/attachments")?;
        visit(".platform/attachment-staging")?;
        visit(".platform/transfers")?;
        for entry in fs::read_dir(&files)? {
            let owner = entry?.file_name();
            let name = owner.to_str().ok_or(UNSAFE)?;
            if leaf(name) && reeflat_contract::schema::plugin_key(name) {
                visit(&format!("{name}/.reeflat/versions"))?;
            }
        }
        Ok(skipped)
    }
}
