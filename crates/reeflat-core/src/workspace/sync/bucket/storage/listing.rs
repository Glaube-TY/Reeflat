use super::*;

pub(in crate::workspace::sync::bucket) fn ledger() -> Result<Connection> {
    let db = Connection::open("")?;
    db.execute_batch(
        "PRAGMA cache_size=-2048;
         PRAGMA temp_store=FILE;
         CREATE TABLE names(key TEXT PRIMARY KEY, live TEXT) WITHOUT ROWID;
         CREATE TABLE cursors(token TEXT PRIMARY KEY) WITHOUT ROWID;
         BEGIN",
    )?;
    Ok(db)
}

fn remember(db: &Connection, key: &str) -> Result<()> {
    require(safe(key), OLD)?;
    require(
        db.prepare_cached("INSERT OR IGNORE INTO names(key) VALUES(?)")?
            .execute([key])?
            == 1,
        OLD,
    )
}

fn checkpoint(db: &Connection, token: &str) -> Result<()> {
    require(
        !token.is_empty()
            && token.len() <= 4096
            && db
                .prepare_cached("INSERT OR IGNORE INTO cursors VALUES(?)")?
                .execute([token])?
                == 1,
        OLD,
    )
}

fn list_s3(
    db: &Connection,
    directory: &str,
    first: bool,
    mut fetch: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<bool> {
    let mut token = String::new();
    let mut empty = true;
    loop {
        let bytes = fetch(&token)?;
        let doc = xml(&bytes)?;
        let root = doc.root_element();
        require(root.tag_name().name() == "ListBucketResult", OLD)?;
        let field = |key: &str| -> Result<Option<&str>> {
            let mut matches = root.children().filter(|n| n.tag_name().name() == key);
            let value = matches.next().map(|n| n.text().ok_or(OLD)).transpose()?;
            require(matches.next().is_none(), OLD)?;
            Ok(value)
        };
        require(field("Prefix")? == Some(directory), OLD)?;
        require(
            field("ContinuationToken")?.unwrap_or_default() == token,
            OLD,
        )?;
        let mut count = 0;
        for item in root.children().filter(|n| n.is_element()) {
            require(item.tag_name().name() != "CommonPrefixes", OLD)?;
            if item.tag_name().name() != "Contents" {
                continue;
            }
            count += 1;
            require(count <= 64, OLD)?;
            let mut keys = item
                .children()
                .filter(|child| child.tag_name().name() == "Key");
            let name = keys
                .next()
                .and_then(|key| key.text())
                .and_then(|key| key.strip_prefix(directory))
                .ok_or(OLD)?;
            require(keys.next().is_none(), OLD)?;
            remember(db, name)?;
            empty = false;
        }
        require(
            field("KeyCount")?.and_then(|s| s.parse().ok()) == Some(count),
            OLD,
        )?;
        match (field("IsTruncated")?, field("NextContinuationToken")?) {
            (Some("false"), None) => return Ok(empty),
            (Some("true"), Some(next)) if count > 0 => {
                checkpoint(db, next)?;
                token = next.to_owned();
            }
            _ => return Err(OLD),
        }
        if first && !empty {
            return Ok(false);
        }
    }
}

fn list_dav(
    db: &Connection,
    first: bool,
    mut fetch: impl FnMut(&str) -> Result<Option<Vec<String>>>,
) -> Result<bool> {
    let mut directory = String::new();
    let mut empty = true;
    loop {
        let Some(page) = fetch(&directory)? else {
            require(directory.is_empty(), MISSING)?;
            return Ok(true);
        };
        for name in page {
            let width = match directory.len() {
                0 => 3,
                4 => 2,
                _ => 0,
            };
            if name.starts_with('s')
                && name.len() == width
                && name[1..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                checkpoint(db, &format!("{directory}{name}/"))?;
            } else {
                if collection::valid_key(&name) {
                    require(shard(&name) == directory, OLD)?;
                } else {
                    require(directory.is_empty(), OLD)?;
                }
                remember(db, &name)?;
                empty = false;
                if first {
                    return Ok(false);
                }
            }
        }
        let next: Option<String> = db
            .query_row(
                "SELECT token FROM cursors WHERE token>? ORDER BY token LIMIT 1",
                [&directory],
                |row| row.get(0),
            )
            .optional()?;
        let Some(after) = next else { return Ok(empty) };
        directory = after;
    }
}

impl Endpoint {
    pub(super) fn empty(&self) -> Result<bool> {
        self.listing(&ledger()?, true)
    }
    pub(in crate::workspace::sync::bucket) fn listing(
        &self,
        db: &Connection,
        first: bool,
    ) -> Result<bool> {
        if matches!(self.auth, Auth::Dav(_)) {
            return list_dav(db, first, |directory| {
                self.dav_list(self.path(directory)?, 1)
            });
        }
        let directory = format!("{}/", self.prefix);
        let prefix = transport::escape(&directory, false);
        list_s3(db, &directory, first, |token| {
            let mut url = self.base.clone();
            let page = if token.is_empty() {
                String::new()
            } else {
                format!("continuation-token={}&", transport::escape(token, false))
            };
            url.set_query(Some(&format!(
                "{page}list-type=2&max-keys=64&prefix={prefix}"
            )));
            let reply = self.send("GET", url, BTreeMap::new(), &[], 256 * 1024)?;
            require(reply.status == 200, DOWN)?;
            Ok(reply.body)
        })
    }
    #[cfg(test)]
    pub(in crate::workspace::sync::bucket) fn inventory(
        &self,
        first: bool,
    ) -> Result<BTreeSet<String>> {
        let db = ledger()?;
        self.listing(&db, first)?;
        let mut keys = db.prepare("SELECT key FROM names")?;
        Ok(keys
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn listing(first: usize, total: usize, more: bool) -> Vec<u8> {
        let end = (first + 64).min(total);
        let mut xml = format!(
            "<ListBucketResult><Prefix>p/</Prefix><IsTruncated>{more}</IsTruncated><KeyCount>{}</KeyCount>",
            end - first
        );
        if first != 0 {
            xml.push_str(&format!("<ContinuationToken>{first}</ContinuationToken>"));
        }
        for number in first..end {
            xml.push_str(&format!("<Contents><Key>p/{number:048x}</Key></Contents>"));
        }
        if more {
            xml.push_str(&format!(
                "<NextContinuationToken>{end}</NextContinuationToken>"
            ));
        }
        xml.push_str("</ListBucketResult>");
        xml.into_bytes()
    }

    #[test]
    fn truncated_and_looping_pages_never_complete() -> Result<()> {
        for reply in [
            "<IsTruncated>true</IsTruncated>",
            "<IsTruncated>false</IsTruncated><NextContinuationToken>64</NextContinuationToken>",
            "<IsTruncated>true</IsTruncated><NextContinuationToken>64</NextContinuationToken>",
            "<IsTruncated>false</IsTruncated><IsTruncated>false</IsTruncated>",
        ] {
            let db = ledger()?;
            assert!(list_s3(&db, "p/", false, |after| {
                if after.is_empty() { return Ok(listing(0,64,true)) }
                Ok(format!("<ListBucketResult><Prefix>p/</Prefix><ContinuationToken>64</ContinuationToken><KeyCount>1</KeyCount><Contents><Key>p/next</Key></Contents>{reply}</ListBucketResult>").into_bytes())
            }).is_err());
        }
        let db = ledger()?;
        assert!(
            list_s3(&db, "p/", false, |after| if after.is_empty() {
                Ok(listing(0, 64, true))
            } else {
                Err(DOWN)
            })
            .is_err()
        );
        assert!(
            list_dav(&ledger()?, false, |directory| Ok(directory
                .is_empty()
                .then(|| vec!["s01".into()])))
            .is_err()
        );
        assert!(
            list_dav(&ledger()?, false, |_| Ok(Some(vec![
                HEAD.into(),
                HEAD.into()
            ])))
            .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore]
    fn paged_inventory_above_2048_and_131072() -> Result<()> {
        let total = 131_073;
        let db = ledger()?;
        let mut pages = 0;
        assert!(!list_s3(&db, "p/", false, |after| {
            let first = if after.is_empty() {
                0
            } else {
                after.parse().map_err(|_| OLD)?
            };
            pages += 1;
            Ok(listing(first, total, first + 64 < total))
        })?);
        assert_eq!(pages, 2049);
        assert_eq!(
            db.query_row("SELECT count(*) FROM names", [], |r| r.get::<_, usize>(0))?,
            total
        );
        db.execute_batch(
            "CREATE TABLE dav(parent TEXT,name TEXT,PRIMARY KEY(parent,name)) WITHOUT ROWID",
        )?;
        let mut keys = db.prepare("INSERT OR IGNORE INTO dav VALUES(?,?)")?;
        for number in 0..total {
            let key = format!("{number:048x}");
            let directory = shard(&key);
            keys.execute(["", &directory[..3]])?;
            keys.execute([&directory[..4], &directory[4..6]])?;
            keys.execute([&directory, &key])?;
        }
        let dav_db = ledger()?;
        let mut directories = 0;
        let mut children = db.prepare("SELECT name FROM dav WHERE parent=?")?;
        assert!(!list_dav(&dav_db, false, |directory| {
            directories += 1;
            Ok(Some(
                children
                    .query_map([directory], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        })?);
        assert_eq!(
            dav_db.query_row("SELECT count(*) FROM names", [], |r| r.get::<_, usize>(0))?,
            total
        );
        eprintln!(
            "S11L3 {}",
            json!({"s3Pages":pages,"s3Keys":total,"webdavPages":directories,"webdavKeys":total})
        );
        Ok(())
    }
}
