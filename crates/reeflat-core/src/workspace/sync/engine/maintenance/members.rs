use super::*;

const PAGE: usize = 32;
const MEMBERSHIP: Error = Error("membership_required");

fn domain(epoch: &str) -> Result<Sha256> {
    let mut hash = Sha256::new();
    hash.update(encode(&(MEMBER_PAGES, epoch))?);
    Ok(hash)
}

fn commitment(db: &Connection, epoch: &str) -> Result<(i64, String)> {
    let mut hash = domain(epoch)?;
    let mut statement = db.prepare(
        "SELECT setting_key,value_json FROM app_settings WHERE scope=? ORDER BY setting_key",
    )?;
    let mut rows = statement.query([format!("sync-v1-members:{epoch}")])?;
    let mut count = 0i64;
    while let Some(row) = rows.next()? {
        hash.update(encode(&(
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
        ))?);
        count = count.checked_add(1).ok_or(LIMIT)?;
    }
    Ok((count, hex(&hash.finalize())))
}

fn page(db: &Connection, epoch: &str, after: &str, hash: &str) -> Result<Value> {
    let mut statement = db.prepare(
        "SELECT setting_key,value_json FROM app_settings WHERE scope=? AND setting_key>? ORDER BY setting_key LIMIT ?",
    )?;
    let mut rows = statement.query(params![format!("sync-v1-members:{epoch}"), after, PAGE + 1])?;
    let mut members = Vec::new();
    while let Some(row) = rows.next()? {
        members
            .push(json!({"device":row.get::<_,String>(0)?,"membership":row.get::<_,String>(1)?}));
    }
    let more = members.len() > PAGE;
    members.truncate(PAGE);
    if !more && !after.is_empty() {
        require(commitment(db, epoch)?.1 == hash, CONFLICT)?;
    }
    Ok(json!({"format":MEMBER_PAGES,"hash":hash,"more":more,"peers":members}))
}

pub(in crate::workspace::sync::engine) fn first(db: &Connection, epoch: &str) -> Result<Value> {
    let (count, hash) = commitment(db, epoch)?;
    let mut first = page(db, epoch, "", &hash)?;
    first["count"] = json!(Sequence(count));
    Ok(first)
}

pub(in crate::workspace::sync::engine) fn next(
    db: &Connection,
    epoch: &str,
    cursor: &Value,
) -> Result<Value> {
    let after = text(cursor, "after");
    let hash = text(cursor, "hash");
    require(
        cursor["format"] == MEMBER_PAGES && is_id(after) && hash_valid(hash),
        INVALID,
    )?;
    page(db, epoch, after, hash)
}

pub(super) fn receive(
    epoch: &str,
    seal: &Value,
    mut fetch: impl FnMut(&Value) -> Result<Value>,
) -> Result<Connection> {
    let mut page = seal["directory"].clone();
    require(page["format"] == MEMBER_PAGES, VERSION)?;
    let expected = text(&page, "hash").to_owned();
    let count: Sequence = serde_json::from_value(page["count"].clone())?;
    require(hash_valid(&expected) && count.0 > 0, MEMBERSHIP)?;
    let db = Connection::open("")?;
    db.execute_batch(
        "PRAGMA cache_size=-512;
         PRAGMA temp_store=FILE;
         CREATE TABLE members(device TEXT PRIMARY KEY, membership TEXT NOT NULL) WITHOUT ROWID;
         BEGIN",
    )?;
    let mut hash = domain(epoch)?;
    let mut after = String::new();
    let mut left = count.0;
    loop {
        let peers = page["peers"].as_array().ok_or(MEMBERSHIP)?;
        require(
            page["format"] == MEMBER_PAGES
                && page["hash"] == expected
                && peers.len() as i64 == left.min(PAGE as i64)
                && page["more"] == (left > PAGE as i64),
            MEMBERSHIP,
        )?;
        for peer in peers {
            let device = text(peer, "device");
            let raw = text(peer, "membership");
            let member: hub::Member = serde_json::from_str(raw)?;
            require(
                device > after.as_str()
                    && is_id(device)
                    && is_id(&member.generation)
                    && B64.decode(&member.public_key).is_ok_and(|k| k.len() == 32),
                MEMBERSHIP,
            )?;
            hash.update(encode(&(device, raw))?);
            db.prepare_cached("INSERT INTO members VALUES(?,?)")?
                .execute([device, raw])?;
            after = device.to_owned();
            left -= 1;
        }
        if left == 0 {
            break;
        }
        page = fetch(&json!({"format":MEMBER_PAGES,"hash":expected,"after":after}))?;
    }
    require(hex(&hash.finalize()) == expected, INTEGRITY)?;
    db.execute_batch("COMMIT")?;
    Ok(db)
}

pub(super) fn install(
    stores: &Stores,
    db: &Connection,
    epoch: &str,
    seal: &Value,
    peers: &Connection,
) -> Result<()> {
    let scope = format!("sync-v1-members:{epoch}");
    let mut statement = peers.prepare("SELECT device,membership FROM members ORDER BY device")?;
    let mut rows = statement.query([])?;
    let mut present = false;
    while let Some(row) = rows.next()? {
        let device: String = row.get(0)?;
        let raw: String = row.get(1)?;
        let member: hub::Member = serde_json::from_str(&raw)?;
        if device == stores.g.device_id {
            require(
                !member.revoked
                    && !member.retired
                    && member.generation == seal["memberGeneration"]
                    && member.public_key
                        == B64.encode(stores.sync_key()?.verifying_key().as_bytes()),
                DENIED,
            )?;
            present = true;
        }
        if let Some(old) = hub::member(db, epoch, &device)? {
            require(
                (!old.revoked || member.revoked)
                    && (!old.retired || member.retired)
                    && old.public_key == member.public_key
                    && old.generation == member.generation,
                MEMBERSHIP,
            )?;
        }
        db.prepare_cached("INSERT INTO app_settings VALUES(?,?,?,?) ON CONFLICT(scope,setting_key)
            DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at WHERE value_json<>excluded.value_json")?
            .execute(params![scope,device,raw,now()])?;
    }
    require(present, MEMBERSHIP)?;
    let mut known = db.prepare("SELECT setting_key FROM app_settings WHERE scope=? AND json_extract(value_json,'$.revoked')=0 AND coalesce(json_extract(value_json,'$.retired'),0)=0")?;
    let mut included = peers.prepare("SELECT 1 FROM members WHERE device=?")?;
    for row in known.query_map([scope], |row| row.get::<_, String>(0))? {
        require(included.exists([row?])?, MEMBERSHIP)?;
    }
    Ok(())
}

impl HubClient {
    pub(in crate::workspace) fn accept_welcome(
        &self,
        root: &Root,
        epoch: &str,
        welcome: &Value,
        position: &Value,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let seal = &welcome["maintenance"];
        let peers = receive(epoch, seal, |cursor| {
            current()?;
            self.request(
                "/api/sync/members",
                text(welcome, "lease"),
                Some(&encode(cursor)?),
            )
        })?;
        root.accept_seal_checked(
            epoch,
            &self.server_key,
            seal,
            position,
            Some(&peers),
            current,
        )
    }
}

#[cfg(test)]
impl Root {
    pub(in crate::workspace) fn fixture_directory(&self, epoch: &str) -> Result<Value> {
        first(&self.inner.lock().unwrap().db[0], epoch)
    }

    pub(in crate::workspace) fn accept_fixture_seal(
        &self,
        epoch: &str,
        generation: &str,
    ) -> Result<()> {
        let identity = self.prepare_sync_identity()?;
        {
            let s = self.inner.lock().unwrap();
            s.db[0].execute("INSERT INTO app_settings VALUES(?,?,?,?)",params![
                format!("sync-v1-members:{epoch}"),s.g.device_id,
                canonical(&json!({"generation":generation,"publicKey":identity,"revoked":false,"retired":false}))?,now()
            ])?;
        }
        let seal = json!({"stage":"active","memberGeneration":generation,"decisionId":id()?,"sealHash":digest("seal"),"sealSeq":"0","directory":self.fixture_directory(epoch)?});
        self.accept_seal(epoch, &digest("server"), &seal, &Value::Null, false)
    }
}

#[test]
fn complete_membership_pages_reject_stale_and_resurrected_rows() -> Result<()> {
    let (_dir, _protector, root) = crate::workspace::tests::create()?;
    let identity = root.prepare_sync_identity()?;
    let epoch = id()?;
    let scope = format!("sync-v1-members:{epoch}");
    let local = root.generation().device_id;
    let generation = id()?;
    let remote = Connection::open("")?;
    remote.execute_batch("CREATE TABLE app_settings(scope TEXT,setting_key TEXT,value_json TEXT,PRIMARY KEY(scope,setting_key)); BEGIN")?;
    let mut revoked = String::new();
    for n in 0..161 {
        let device = if n == 0 { local.clone() } else { id()? };
        let key = if n == 0 {
            identity.clone()
        } else {
            B64.encode([n as u8; 32])
        };
        let tag = if n == 0 { generation.clone() } else { id()? };
        if n == 1 {
            revoked = device.clone();
        }
        remote.execute(
            "INSERT INTO app_settings VALUES(?,?,?)",
            params![
                scope,
                device,
                canonical(
                    &json!({"generation":tag,"publicKey":key,"revoked":n==1,"retired":n==2})
                )?
            ],
        )?;
    }
    let mut seal = json!({"directory":first(&remote,&epoch)?,"memberGeneration":generation});
    let mut pages = 1;
    let staged = receive(&epoch, &seal, |cursor| {
        pages += 1;
        next(&remote, &epoch, cursor)
    })?;
    assert_eq!(pages, 6);
    let stores = root.inner.lock().unwrap();
    let controls = stores.db[0].unchecked_transaction()?;
    install(&stores, &controls, &epoch, &seal, &staged)?;
    assert!(
        hub::member(&controls, &epoch, &revoked)?
            .ok_or(BAD)?
            .revoked
    );
    controls.commit()?;
    assert!(receive(&epoch, &seal, |_| Err(MISSING)).is_err());
    assert!(receive(&epoch, &seal, |_| Ok(seal["directory"].clone())).is_err());
    let mut truncated = seal.clone();
    truncated["directory"]["more"] = json!(false);
    assert!(receive(&epoch, &truncated, |cursor| next(&remote, &epoch, cursor)).is_err());
    remote.execute("UPDATE app_settings SET value_json=json_set(value_json,'$.revoked',json('false')) WHERE setting_key=?", [&revoked])?;
    assert!(receive(&epoch, &seal, |cursor| next(&remote, &epoch, cursor)).is_err());
    seal["directory"] = first(&remote, &epoch)?;
    let replay = receive(&epoch, &seal, |cursor| next(&remote, &epoch, cursor))?;
    let controls = stores.db[0].unchecked_transaction()?;
    assert_eq!(
        install(&stores, &controls, &epoch, &seal, &replay),
        Err(MEMBERSHIP)
    );
    controls.rollback()?;
    assert!(
        hub::member(&stores.db[0], &epoch, &revoked)?
            .ok_or(BAD)?
            .revoked
    );
    eprintln!(
        "S11L3 {}",
        json!({"witnesses":161,"pages":pages,"rejected":["missing","repeat","truncated","stale","resurrected"]})
    );
    Ok(())
}
