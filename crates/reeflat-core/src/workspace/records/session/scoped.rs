use super::*;
mod ranges;
mod stage;
#[cfg(test)]
mod tests;
use ranges::quantity;
use stage::Transfer;
pub(super) fn transfer(raw: &[u8], deleting: bool, phase: &str) -> Result<bool> {
    Ok(!Transfer::decode(raw, deleting, phase)?.grant.is_empty())
}
struct Scoped {
    request: String,
    path: String,
    scope: String,
    expected: Option<String>,
    deleting: bool,
    transfer: Transfer,
    revision: i64,
    phase: String,
}
impl Scoped {
    fn progress(&self) -> Value {
        json!({"requestId":self.request,"path":self.path,"scope":self.scope,"revision":self.revision,"receivedBytes":quantity(self.transfer.received),"totalBytes":quantity(self.transfer.total),"contentHash":self.transfer.hash,"deleted":self.deleting,"status":if self.phase=="prepared"{"unknown"}else{&self.phase}})
    }
}
impl Session<'_> {
    fn grant_scope(&self) -> String {
        format!("external-files:{}", self.module)
    }
    fn grant_index(&self) -> String {
        format!("external-index:{}:{}", self.module, self.installation)
    }
    fn grant_key(path: &Path, write: bool) -> Result<String> {
        let normalized = path.components().collect::<PathBuf>();
        Ok(format!(
            "{}/{}",
            digest(normalized.to_str().ok_or(ARG)?),
            u8::from(write)
        ))
    }
    fn load_directory(&self, key: &str, raw: &str) -> Result<Value> {
        require(raw.len() <= 16384, BAD)?;
        let grant = wire::decode_value(raw.as_bytes()).map_err(|_| BAD)?;
        let directory = &grant["directory"];
        let options = &directory["options"];
        let name = string(directory, "displayName");
        let path = string(directory, "path");
        let fingerprint = string(options, "identity");
        require(
            grant.as_object().is_some_and(|fields| fields.len() == 4)
                && is_id(key)
                && grant["id"] == key
                && grant["write"].is_boolean()
                && is_id(string(&grant, "installationId"))
                && directory
                    .as_object()
                    .is_some_and(|fields| fields.len() == 5)
                && directory["authorizationId"] == key
                && directory["backend"] == "filesystem"
                && !name.is_empty()
                && name.encode_utf16().count() <= 512
                && !name.contains('\0')
                && path.encode_utf16().count() <= 8192
                && !path.contains('\0')
                && Path::new(path).is_absolute()
                && Path::new(path)
                    .components()
                    .collect::<PathBuf>()
                    .as_os_str()
                    == path
                && !Path::new(path)
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                && options.as_object().is_some_and(|fields| {
                    fields.iter().all(|(k, v)| match k.as_str() {
                        "hideWindowsShortcutFiles" | "launchableOnly" => v.is_boolean(),
                        "identity" => true,
                        _ => false,
                    })
                })
                && fingerprint.len() == 66
                && fingerprint.bytes().enumerate().all(|(i, b)| {
                    if i == 16 || i == 49 {
                        b == b':'
                    } else {
                        b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                    }
                }),
            BAD,
        )?;
        require(grant["installationId"] == self.installation, DENY)?;
        Ok(grant)
    }
    fn directories(&self, s: &Stores, v: &Value) -> Result<Value> {
        use base64::engine::general_purpose::URL_SAFE;
        self.check(false)?;
        let paged = v.get("limit").is_some() || v.get("cursor").is_some();
        let limit = v["limit"].as_u64().unwrap_or(128);
        require((1..=128).contains(&limit), ARG)?;
        let revision: Option<String> = s.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='revision'",
                [self.grant_index()],
                |r| r.get(0),
            )
            .optional()?;
        let signature = |last: &str| {
            encode(&(
                &s.g,
                self.grant_index(),
                self.authority.reader(),
                &revision,
                limit,
                last,
            ))
        };
        let (start, reverse) = if let Some(cursor) = v["cursor"].as_str() {
            let (anchor, mac) = cursor.split_once('.').ok_or(ARG)?;
            let (direction, key) = anchor.split_once(':').ok_or(ARG)?;
            require(
                matches!(direction, "before" | "after") && is_id(key) && mac.len() == 44,
                ARG,
            )?;
            ring::hmac::verify(
                &self.root.cursor_key,
                &signature(anchor)?,
                &URL_SAFE.decode(mac).map_err(|_| ARG)?,
            )
            .map_err(|_| CONFLICT)?;
            (key, direction == "before")
        } else {
            ("", false)
        };
        let mut result = Vec::new();
        let mut bytes = 320;
        let mut more = false;
        let mut query = s.db[0].prepare_cached(if reverse {
            "SELECT setting_key,value_json FROM app_settings
             WHERE scope=? AND setting_key<? AND json_extract(value_json,'$.installationId')=?
             ORDER BY setting_key DESC LIMIT ?"
        } else {
            "SELECT setting_key,value_json FROM app_settings
             WHERE scope=? AND setting_key>? AND json_extract(value_json,'$.installationId')=?
             ORDER BY setting_key LIMIT ?"
        })?;
        let mut entries = query.query(params![
            self.grant_scope(),
            start,
            self.installation,
            limit + 1
        ])?;
        while let Some(row) = entries.next()? {
            let key: String = row.get(0)?;
            let raw: String = row.get(1)?;
            let grant = self.load_directory(&key, &raw)?;
            bytes += encode(&grant)?.len() + 1;
            if result.len() == limit as usize || bytes > 15360 {
                require(paged && !result.is_empty(), LIMIT)?;
                more = true;
                break;
            }
            result.push(grant);
        }
        if !paged {
            return Ok(Value::Array(result));
        }
        require(start.is_empty() || !result.is_empty(), CONFLICT)?;
        if reverse {
            result.reverse();
        }
        let cursor = |item: &Value, direction: &str| -> Result<Value> {
            let anchor = format!("{direction}:{}", string(item, "id"));
            Ok(json!(format!(
                "{anchor}.{}",
                URL_SAFE.encode(ring::hmac::sign(
                    &self.root.cursor_key,
                    &signature(&anchor)?
                ))
            )))
        };
        let previous = if reverse && more || !reverse && !start.is_empty() {
            cursor(result.first().ok_or(BAD)?, "before")?
        } else {
            Value::Null
        };
        let next = if reverse || more {
            cursor(result.last().ok_or(BAD)?, "after")?
        } else {
            Value::Null
        };
        Ok(json!({"items":result,"nextCursor":next,"previousCursor":previous}))
    }
    fn remove_grant_index(&self, db: &Connection, grant: &str) -> Result<()> {
        let raw: Option<String> = db.query_row(
            "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=?",
            params![self.grant_scope(), grant, self.installation], |r| r.get(0)
        ).optional()?;
        if let Some(raw) = raw {
            let old = self.load_directory(grant, &raw)?;
            let base = Path::new(string(&old["directory"], "path"));
            let index = Self::grant_key(base, old["write"] == true)?;
            db.execute(
                "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
                params![self.grant_index(), format!("{index}/{grant}")],
            )?;
        }
        Ok(())
    }
    fn revise_grants(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,'revision',?,?)",
            params![self.grant_index(), body(&id()?)?, now()],
        )?;
        Ok(())
    }
    fn pin_directory(&self, key: &str, pin: Pin) {
        let mut pins = self.grants.lock().unwrap();
        if pins.len() >= 16 && !pins.contains_key(key) {
            pins.pop_first();
        }
        pins.insert(key.to_owned(), pin);
    }
    pub fn grant_directory(&self, path: &Path, write: bool) -> Result<Value> {
        self.set_directory(path, write, None)
    }
    pub fn set_directory(&self, path: &Path, write: bool, previous: Option<&str>) -> Result<Value> {
        self.check(true)?;
        self.check(false)?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        destination(&path.join("entry")).map_err(|_| DENY)?;
        let pin = Pin::new(path)?;
        let path = fs::canonicalize(path)?;
        let root = fs::canonicalize(&s.path)?;
        require(!path.starts_with(&root) && !root.starts_with(&path), DENY)?;
        let grant = id()?;
        let name = path.file_name().and_then(|n| n.to_str()).ok_or(ARG)?;
        let display = path.to_str().ok_or(ARG)?.trim_start_matches(r"\\?\");
        let value = json!({"id":grant,"installationId":self.installation,"write":write,"directory":{"authorizationId":grant,"backend":"filesystem","path":display,"displayName":name,"options":{"hideWindowsShortcutFiles":false,"identity":pin.directory_key()?}}});
        pin.verify()?;
        self.check(true)?;
        let raw = body(&value)?;
        require(
            name.encode_utf16().count() <= 512
                && display.encode_utf16().count() <= 8192
                && raw.len() <= 16384,
            ARG,
        )?;
        let transaction = s.db[0].unchecked_transaction()?;
        if let Some(old) = previous {
            require(is_id(old), DENY)?;
            self.remove_grant_index(&transaction, old)?;
            require(transaction.execute("UPDATE app_settings SET setting_key=?,value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=? AND json_extract(value_json,'$.write')=?",params![grant,raw,now(),self.grant_scope(),old,self.installation,write])?==1,CONFLICT)?;
            self.grants.lock().unwrap().remove(old);
        } else {
            transaction.execute(
                "INSERT INTO app_settings VALUES(?,?,?,?)",
                params![self.grant_scope(), grant, raw, now()],
            )?;
        }
        let index = Self::grant_key(Path::new(display), write)?;
        transaction.execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![
                self.grant_index(),
                format!("{index}/{grant}"),
                body(&grant)?,
                now()
            ],
        )?;
        self.revise_grants(&transaction)?;
        transaction.commit()?;
        self.pin_directory(&grant, pin);
        s.changed();
        if let Some(old) = previous {
            self.root
                .retire_uploads(&s, &self.module, &self.installation, Some(old))?;
        }
        Ok(value)
    }
    pub fn revoke_directory(&self, grant: &str) -> Result<()> {
        self.check(true)?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        require(is_id(grant), DENY)?;
        let transaction = s.db[0].unchecked_transaction()?;
        self.remove_grant_index(&transaction, grant)?;
        if transaction.execute("DELETE FROM app_settings WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=?",params![self.grant_scope(),grant,self.installation])? != 0 {
            self.revise_grants(&transaction)?;
        }
        transaction.commit()?;
        self.grants.lock().unwrap().remove(grant);
        s.changed();
        self.root
            .retire_uploads(&s, &self.module, &self.installation, Some(grant))
    }
    fn scoped_path(
        &self,
        s: &Stores,
        scope: &str,
        name: &str,
        write: bool,
    ) -> Result<Option<(PathBuf, String)>> {
        self.check(write)?;
        let mut authorization = String::new();
        let path = if scope == "device" {
            valid_path(name)?;
            let base = s.path.join("files").join(&self.module).join(".local");
            let path = base.join(name);
            if !write && !device_parents_present(&s.path, &path)? {
                return Ok(None);
            }
            if write {
                backup::ensure_dir(path.parent().ok_or(ARG)?)?;
                let marker = base.join(".nosync");
                if !present(&marker)? {
                    write_new(&marker, &[])?
                }
            }
            path
        } else {
            let path = Path::new(name);
            require(scope == "external" && path.is_absolute(), ARG)?;
            let mut found = None;
            let mut lookup = s.db[0].prepare_cached(
                "SELECT g.setting_key,g.value_json FROM app_settings i
                 CROSS JOIN app_settings g ON g.scope=?1 AND g.setting_key=json_extract(i.value_json,'$')
                 WHERE i.scope=?2 AND i.setting_key>=?3 AND i.setting_key<?4 ORDER BY i.setting_key LIMIT 1"
            )?;
            for base in path.ancestors().skip(1) {
                let prefix = Self::grant_key(base, write)?;
                let end = Self::grant_key(base, true)?;
                let row: Option<(String, String)> = lookup
                    .query_row(
                        params![
                            self.grant_scope(),
                            self.grant_index(),
                            format!("{prefix}/"),
                            format!("{end}0")
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                if let Some((key, raw)) = row {
                    found = Some(self.load_directory(&key, &raw)?);
                    break;
                }
            }
            let grant = found.ok_or(DENY)?;
            let dir = &grant["directory"];
            let base = Path::new(string(dir, "path"));
            let rel = path.strip_prefix(base).map_err(|_| DENY)?;
            require(!write || grant["write"] == true, DENY)?;
            let key_path = rel.to_str().ok_or(ARG)?;
            require(
                !key_path.is_empty()
                    && key_path.encode_utf16().count() <= 1024
                    && rel.iter().all(|p| {
                        p.to_str().is_some_and(|name| {
                            leaf(name) && name.trim() == name && !name.contains('\x7f')
                        })
                    }),
                DENY,
            )?;
            destination(path).map_err(|_| DENY)?;
            authorization = string(&grant, "id").to_owned();
            if !self.grants.lock().unwrap().contains_key(&authorization) {
                self.pin_directory(&authorization, Pin::new(base)?);
            }
            let pins = self.grants.lock().unwrap();
            let pin = pins.get(&authorization).ok_or(DENY)?;
            pin.verify()?;
            require(dir["options"]["identity"] == pin.directory_key()?, DENY)?;
            path.to_owned()
        };
        ancestry(&path)?;
        Ok(Some((path, authorization)))
    }
    fn scoped_input(&self, db: &Connection, request: &str) -> Result<Option<Scoped>> {
        let mut query = db.prepare_cached(
            "SELECT request_id,path,scope,expected_hash,deleting,body,revision,phase FROM plugin_scoped_file_requests WHERE request_id=? AND installation_id=? AND module_key=?",
        )?;
        let mut matches = query.query(params![request, self.installation, self.module])?;
        let Some(row) = matches.next()? else {
            return Ok(None);
        };
        let phase: String = row.get(7)?;
        let deleting = row.get(4)?;
        Ok(Some(Scoped {
            request: row.get(0)?,
            path: row.get(1)?,
            scope: row.get(2)?,
            expected: row.get(3)?,
            deleting,
            transfer: Transfer::decode(&row.get::<_, Vec<u8>>(5)?, deleting, &phase)?,
            revision: row.get(6)?,
            phase,
        }))
    }
    pub(super) fn scoped(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let runtime = &s.db[3];
        let request = string(v, "requestId");
        let name = string(v, "path");
        let scope = string(v, "scope");
        let expected = v["expectedHash"].as_str();
        let total = number(v, "totalBytes") as u64;
        let deleting = v["delete"] == true;
        match op {
            "files.grants.list" => return self.directories(s, v),
            "files.scoped.pending" => {
                let mut results = vec![];
                for key in ids(
                    runtime,
                    "SELECT request_id FROM plugin_scoped_file_requests WHERE installation_id=? AND module_key=? ORDER BY created_at,request_id LIMIT 128",
                    params![self.installation, self.module],
                )? {
                    results.push(self.scoped_input(runtime, &key)?.ok_or(BAD)?.progress())
                }
                return Ok(Value::Array(results));
            }
            "files.scoped.begin" => {
                require(
                    (!deleting || total == 0) && expected.is_none_or(valid_digest),
                    ARG,
                )?;
                let (path, grant) = self.scoped_path(s, scope, name, true)?.ok_or(UNSAFE)?;
                if let Some(r) = self.scoped_input(runtime, request)? {
                    require(
                        r.path == name
                            && r.scope == scope
                            && r.transfer.total == total
                            && r.transfer.grant == grant
                            && r.deleting == deleting
                            && r.expected.as_deref() == expected,
                        CONFLICT,
                    )?;
                    return Ok(r.progress());
                }
                require(runtime.query_row("SELECT count(*)<4096 AND coalesce(sum(installation_id=?),0)<128 FROM plugin_scoped_file_requests",[&self.installation],|row|row.get(0))?,Error("protected_input_quota_exceeded"))?;
                let part = Transfer::begin(&s.path, &path, grant, total)?;
                let raw = serde_json::to_vec(&part)?;
                if runtime.execute("INSERT INTO plugin_scoped_file_requests VALUES(?1,?2,?3,?4,?5,?6,length(?8),?7,?8,0,'uploading',?9)",params![request,self.installation,self.module,name,scope,expected,deleting,raw,now()]).is_err() {
                    part.discard(self.root,&s.path)?;
                    return Err(UNKNOWN);
                }
            }
            _ => (),
        }
        let mut r = self.scoped_input(runtime, request)?.ok_or(MISS)?;
        match op {
            "files.scoped.append" => {
                let frame = frame(v).map_err(|_| ARG)?;
                require(!frame.is_empty(), ARG)?;
                require(
                    r.phase == "uploading"
                        && r.revision == number(v, "revision")
                        && r.transfer.received == number(v, "offset") as u64
                        && r.transfer.received + frame.len() as u64 <= r.transfer.total,
                    CONFLICT,
                )?;
                r.append(self, s, &frame)?;
            }
            "files.scoped.forget" | "files.scoped.cancel" => {
                require(
                    if op.ends_with("forget") {
                        r.phase == "committed"
                    } else {
                        r.phase == "uploading"
                    },
                    UNKNOWN,
                )?;
                r.transfer.discard(self.root, &s.path)?;
                runtime.execute(
                    "DELETE FROM plugin_scoped_file_requests WHERE request_id=?",
                    [request],
                )?;
                return Ok(Value::Null);
            }
            "files.scoped.commit" | "files.scoped.reconcile" => {
                let (path, pin) = r.target(self, s)?;
                if r.phase == "committed" {
                    return Ok(r.progress());
                }
                let stage = path.with_file_name(format!(".reeflat-write-{request}"));
                let backup = path.with_file_name(format!(".reeflat-backup-{request}"));
                require(path != stage && path != backup, ARG)?;
                let current = file_hash(&path)?;
                let expected = r.expected.as_deref();
                let recovering = op.ends_with("reconcile") && r.phase == "prepared";
                require(r.transfer.received == r.transfer.total, UNKNOWN)?;
                if !recovering {
                    let revision = if op.ends_with("reconcile") {
                        0
                    } else {
                        number(v, "revision")
                    };
                    require(r.phase == "uploading" && r.revision == revision, UNKNOWN)?;
                    require(
                        current == r.expected && (!r.deleting || current.is_some()),
                        if current.is_some() {
                            EXTERNAL
                        } else {
                            CONFLICT
                        },
                    )?;
                    require(!present(&backup)?, EXTERNAL)?;
                    if !r.deleting {
                        r.prepare(self, s, &pin, &stage)?;
                    }
                    runtime.execute("UPDATE plugin_scoped_file_requests SET phase='prepared' WHERE request_id=?",[request]).map_err(|_|UNKNOWN)?;
                    self.checkpoint("prepared")?;
                }
                let saved = file_hash(&backup)?;
                let staged = file_hash(&stage)?;
                let intended = (!r.deleting).then(|| r.transfer.hash.clone());
                require(
                    (saved.is_none() || saved == r.expected)
                        && (staged.is_none() || staged == intended),
                    EXTERNAL,
                )?;
                let published =
                    current == intended && staged.is_none() && (!r.deleting || saved.is_some());
                pin.verify()?;
                if !published {
                    require(
                        staged == intended && (current.is_some() || saved == r.expected),
                        UNKNOWN,
                    )?;
                    if let Some(old) = current {
                        require(saved.is_none() && expected == Some(&old), EXTERNAL)?;
                        move_verified(&pin, &path, &backup, &old)?;
                        self.checkpoint("backed-up")?;
                    } else {
                        require(!r.deleting || saved.is_some(), UNKNOWN)?
                    }
                    if let Some(hash) = &intended {
                        move_verified(&pin, &stage, &path, hash)?
                    }
                } else {
                    require(r.expected == saved, UNKNOWN)?
                }
                pin.sync().map_err(|_| UNKNOWN)?;
                self.checkpoint("published")?;
                require(
                    file_hash(&path)? == intended && file_hash(&backup)? == r.expected,
                    EXTERNAL,
                )?;
                require(runtime.execute("UPDATE plugin_scoped_file_requests SET phase='committed' WHERE request_id=? AND phase='prepared'",[request]).map_err(|_|UNKNOWN)?==1,UNKNOWN)?;
                if !r.deleting
                    && expected.is_some()
                    && pin.verify().is_ok()
                    && file_hash(&backup).ok() == Some(r.expected.clone())
                {
                    let _ = fs::remove_file(&backup);
                }
                r.transfer.discard(self.root, &s.path)?;
                r.phase = "committed".into()
            }
            _ => (),
        }
        Ok(r.progress())
    }
}
fn file_hash(path: &Path) -> Result<Option<String>> {
    if present(path)? {
        Ok(Some(recovery::hash_file(path)?.1))
    } else {
        Ok(None)
    }
}
pub(super) fn move_verified(pin: &Pin, from: &Path, to: &Path, expected: &str) -> Result<()> {
    pin.verify()?;
    let source = file_id(from)?;
    require(
        file_hash(from)?.as_deref() == Some(expected) && !present(to)? && file_id(from)? == source,
        EXTERNAL,
    )?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        unsafe extern "system" {
            fn MoveFileW(existing: *const u16, destination: *const u16) -> i32;
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let existing = wide(from);
        let destination = wide(to);
        require(
            unsafe { MoveFileW(existing.as_ptr(), destination.as_ptr()) } != 0,
            UNKNOWN,
        )?;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    crate::workspace::rename_noreplace(from, to).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            ARG
        } else {
            UNKNOWN
        }
    })?;
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    {
        fs::hard_link(from, to).map_err(|_| UNKNOWN)?;
        fs::remove_file(from).map_err(|_| UNKNOWN)?;
    }
    pin.verify()?;
    require(
        file_id(to)? == source && file_hash(to)?.as_deref() == Some(expected),
        UNKNOWN,
    )
}
impl Root {
    fn retire_uploads(
        &self,
        stores: &Stores,
        module: &str,
        installation: &str,
        grant: Option<&str>,
    ) -> Result<()> {
        let runtime = &stores.db[3];
        let mut query = runtime.prepare_cached(
            "SELECT body,deleting FROM plugin_scoped_file_requests
             WHERE module_key=? AND installation_id=? AND phase='uploading'",
        )?;
        let mut rows = query.query(params![module, installation])?;
        while let Some(row) = rows.next()? {
            let stage = Transfer::decode(&row.get::<_, Vec<u8>>(0)?, row.get(1)?, "uploading")?;
            if grant.is_none_or(|key| stage.grant == key) {
                stage.discard(self, &stores.path)?;
            }
        }
        if grant.is_none() {
            runtime.execute(
                "DELETE FROM plugin_scoped_file_requests WHERE module_key=? AND installation_id=? AND phase='uploading'",
                params![module,installation],
            )?;
        }
        Ok(())
    }
    pub fn detach_file_bindings(&self, module: &str, installation: &str) -> Result<()> {
        require(
            reeflat_contract::schema::plugin_key(module) && is_id(installation),
            ARG,
        )?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let tx = stores.db[0].unchecked_transaction()?;
        tx.execute(
            "DELETE FROM device_panel_bindings WHERE device_id=? AND binding_key GLOB ?",
            params![
                stores.g.device_id,
                format!("plugin-resource:{installation}:*")
            ],
        )?;
        tx.execute(
            "DELETE FROM app_settings WHERE scope=? AND setting_key GLOB ?",
            params![
                format!("device:{}", stores.g.device_id),
                format!("program:{installation}:*")
            ],
        )?;
        tx.execute("DELETE FROM app_settings WHERE scope=? AND json_extract(value_json,'$.installationId')=?",params![format!("external-files:{module}"),installation])?;
        tx.execute(
            "DELETE FROM app_settings WHERE scope=?",
            [format!("external-index:{module}:{installation}")],
        )?;
        tx.commit().map_err(|_| UNKNOWN)?;
        stores.changed();
        self.retire_uploads(&stores, module, installation, None)
    }
}
