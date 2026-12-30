use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

const BUDGET: usize = 96 << 20;

#[derive(Default)]
pub(super) struct Assets(Mutex<Option<Connection>>);

impl Assets {
    fn access<T>(
        &self,
        settings: &Path,
        visit: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<T> {
        let mut cache = self.0.lock().unwrap();
        if cache.is_none() {
            let db = Connection::open_with_flags(
                settings.join("market-cache.sqlite"),
                OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            db.busy_timeout(Duration::from_millis(100))?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS blobs(
                    hash TEXT PRIMARY KEY, body BLOB NOT NULL, used INTEGER NOT NULL UNIQUE
                ) WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS budget(id INTEGER PRIMARY KEY CHECK(id=1), size INTEGER NOT NULL);
                INSERT OR IGNORE INTO budget VALUES(1,0);
                CREATE TRIGGER IF NOT EXISTS grow AFTER INSERT ON blobs BEGIN
                    UPDATE budget SET size=size+length(NEW.body)+512;
                END;
                CREATE TRIGGER IF NOT EXISTS shrink AFTER DELETE ON blobs BEGIN
                    UPDATE budget SET size=size-length(OLD.body)-512;
                END;"
            )?;
            *cache = Some(db);
        }
        visit(cache.as_mut().unwrap())
    }

    pub(super) fn read(&self, settings: &Path, hash: &str, size: usize) -> Option<Vec<u8>> {
        self.access(settings,|db|{
            let bytes:Option<Vec<u8>>=db.query_row(
                "UPDATE blobs SET used=(SELECT max(used)+1 FROM blobs) WHERE hash=? AND length(body)=? RETURNING body",
                params![hash,size],|row|row.get(0)
            ).optional()?;
            Ok(bytes.filter(|b| digest(b)==hash))
        }).ok().flatten()
    }

    pub(super) fn save(&self, settings: &Path, hash: &str, bytes: &[u8]) {
        let _ = self.access(settings, |db| Self::insert(db, hash, bytes, BUDGET));
    }

    fn insert(db: &mut Connection, hash: &str, bytes: &[u8], budget: usize) -> Result<()> {
        let tx = db.transaction()?;
        tx.execute("DELETE FROM blobs WHERE hash=?", [hash])?;
        tx.execute(
            "INSERT INTO blobs(hash,body,used) SELECT ?,?,coalesce(max(used),0)+1 FROM blobs",
            params![hash, bytes],
        )?;
        while tx.query_row("SELECT size>? FROM budget WHERE id=1", [budget], |row| {
            row.get::<_, bool>(0)
        })? {
            require(
                tx.execute(
                    "DELETE FROM blobs WHERE used=(SELECT min(used) FROM blobs)",
                    [],
                )? == 1,
                PROOF,
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn marketplace_disk_recency() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let settings = directory.path();
    let cache = Assets::default();
    for bytes in [b"old", b"hot"] {
        cache.save(settings, &digest(bytes), bytes);
    }
    assert_eq!(cache.read(settings, &digest("old"), 3).unwrap(), b"old");
    cache.access(settings, |db| {
        Assets::insert(db, &digest("new"), b"new", 1030)
    })?;
    drop(cache);
    let reopened = Assets::default();
    assert_eq!(reopened.read(settings, &digest("old"), 3).unwrap(), b"old");
    assert!(reopened.read(settings, &digest("hot"), 3).is_none());
    assert!(reopened.read(settings, &digest("new"), 4).is_none());
    assert_eq!(reopened.read(settings, &digest("new"), 3).unwrap(), b"new");
    Ok(())
}
