use super::*;

pub(in crate::workspace) struct Members {
    db: Connection,
    _scratch: Staging,
    pub(super) bytes: u64,
    pub(super) index_bytes: u64,
    pub(super) count: usize,
    pub(super) database_bytes: u64,
    parent: String,
}

pub(super) fn stamp(file: &File) -> Result<String> {
    let info = file.metadata()?;
    Ok(format!(
        "{:?}:{}:{:?}",
        identity(file)?,
        info.len(),
        info.modified()?
    ))
}

impl Members {
    pub(super) fn new(parent: &Path) -> Result<Self> {
        let folder = if cfg!(target_os = "android") {
            parent.to_owned()
        } else {
            std::env::temp_dir()
        };
        let scratch = Staging::new(&folder)?;
        let db = Connection::open_with_flags(
            scratch.path.join("inventory.sqlite"),
            rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA temp_store=FILE;PRAGMA journal_mode=OFF;PRAGMA synchronous=OFF;PRAGMA cache_size=-2048;PRAGMA mmap_size=0;
            CREATE TABLE inventory(folded TEXT UNIQUE NOT NULL, path TEXT NOT NULL, bytes INTEGER NOT NULL, proof TEXT NOT NULL);
            BEGIN")?;
        Ok(Self {
            db,
            _scratch: scratch,
            bytes: 0,
            index_bytes: 0,
            count: 0,
            database_bytes: 0,
            parent: String::new(),
        })
    }
    pub(in crate::workspace) fn scan(root: &Path) -> Result<Self> {
        let mut list = Self::new(root)?;
        if present(&root.join("database/manifest.json"))? {
            list.observe(root, "database/manifest.json")?;
        }
        for name in [FLOOR, "reeflat.json"] {
            list.observe(root, name)?;
        }
        for dir in ["files", "plugins", "themes", "icons"] {
            if dir == "files" || present(&root.join(dir))? {
                walk(root, dir, &mut list)?;
            }
        }
        Ok(list)
    }
    pub(super) fn observe(&mut self, root: &Path, name: &str) -> Result<()> {
        let file = open_file(&root.join(name))?;
        self.insert(name, file.metadata()?.len(), &stamp(&file)?)
    }
    pub(super) fn insert(&mut self, name: &str, size: u64, proof: &str) -> Result<()> {
        require(valid(name), UNSAFE)?;
        if name.starts_with(OBJECTS) || name.starts_with(INCOMING) {
            require(name.rsplit('/').next().is_some_and(valid_digest), BAD)?;
        }
        if let Some((parent, _)) = name.rsplit_once('/')
            && parent != self.parent
        {
            let mut reserve=self.db.prepare_cached("INSERT INTO inventory VALUES(?1,?2,-1,'') ON CONFLICT(folded) DO UPDATE SET path=excluded.path WHERE path=excluded.path AND bytes=-1")?;
            for (i, _) in name.match_indices('/') {
                let prefix = &name[..i];
                require(
                    reserve.execute(params![prefix.to_lowercase(), prefix])? == 1,
                    UNSAFE,
                )?;
            }
            self.parent = parent.to_owned();
        }
        let folded = name.to_lowercase();
        require(
            self.db
                .prepare_cached("INSERT OR IGNORE INTO inventory VALUES(?1,?2,?3,?4)")?
                .execute(params![folded, name, size, proof])?
                == 1,
            UNSAFE,
        )?;
        self.bytes = self.bytes.checked_add(size).ok_or(SPACE)?;
        self.count = self.count.checked_add(1).ok_or(SPACE)?;
        let line = encode(&Member {
            path: name.into(),
            bytes: size,
            sha256: "0".repeat(64),
        })?;
        self.index_bytes = self
            .index_bytes
            .checked_add(line.len() as u64 + 1)
            .ok_or(SPACE)?;
        if name.starts_with("database/generations/") {
            self.database_bytes = self.database_bytes.checked_add(size).ok_or(SPACE)?;
        }
        Ok(())
    }
    pub(in crate::workspace) fn verify(&self, root: &Path) -> Result<()> {
        self.visit(false, |name, _, proof| {
            require(stamp(&open_file(&root.join(name))?)? == proof, CHANGED)
        })
    }
    pub(in crate::workspace) fn checked_each(
        &self,
        root: &Path,
        mut consume: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        self.visit(false, |name, _, proof| {
            let path = root.join(name);
            require(stamp(&open_file(&path)?)? == proof, CHANGED)?;
            consume(name)?;
            require(stamp(&open_file(&path)?)? == proof, CHANGED)
        })
    }
    pub(in crate::workspace) fn visit(
        &self,
        sorted: bool,
        mut consume: impl FnMut(&str, u64, &str) -> Result<()>,
    ) -> Result<()> {
        let order = if sorted { "folded" } else { "rowid" };
        let mut statement = self.db.prepare(&format!(
            "SELECT path,bytes,proof FROM inventory WHERE bytes>=0 ORDER BY {order}"
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            consume(
                row.get_ref(0)?.as_str().map_err(|_| BAD)?,
                row.get(1)?,
                row.get_ref(2)?.as_str().map_err(|_| BAD)?,
            )?;
        }
        Ok(())
    }
}
