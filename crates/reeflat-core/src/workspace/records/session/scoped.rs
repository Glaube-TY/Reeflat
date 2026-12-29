use super::*;
struct Scoped {
    request: String,
    path: String,
    scope: String,
    expected: Option<String>,
    total: usize,
    deleting: bool,
    bytes: Vec<u8>,
    revision: i64,
    phase: String,
}
impl Scoped {
    fn progress(&self) -> Value {
        json!({"requestId":self.request,"path":self.path,"scope":self.scope,"revision":self.revision,"receivedBytes":self.bytes.len(),"totalBytes":self.total,"contentHash":digest(&self.bytes),"deleted":self.deleting,"status":if self.phase=="prepared"{"unknown"}else{&self.phase}})
    }
}
impl Session<'_> {
    fn grant_scope(&self) -> String {
        format!("external-files:{}", self.module)
    }
    fn directories(&self, s: &Stores) -> Result<Vec<Value>> {
        self.check(false)?;
        let mut result = vec![];
        let mut query=s.db[0].prepare("SELECT setting_key,value_json FROM app_settings WHERE scope=? ORDER BY setting_key LIMIT 17")?;
        for (offset, row) in query
            .query_map([self.grant_scope()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .enumerate()
        {
            let (key, raw) = row?;
            require(offset < 16 && raw.len() <= 16384, BAD)?;
            let grant = wire::decode_value(raw.as_bytes()).map_err(|_| BAD)?;
            let directory = &grant["directory"];
            let options = &directory["options"];
            let name = string(directory, "displayName");
            let path = string(directory, "path");
            let fingerprint = string(options, "identity");
            require(
                grant.as_object().is_some_and(|fields| fields.len() == 4)
                    && is_id(&key)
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
            if grant["installationId"] == self.installation {
                result.push(grant)
            }
        }
        Ok(result)
    }
    pub fn grant_directory(&self, path: &Path, write: bool) -> Result<Value> {
        self.set_directory(path, write, None)
    }
    pub fn set_directory(&self, path: &Path, write: bool, previous: Option<&str>) -> Result<Value> {
        self.check(true)?;
        self.check(false)?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        self.directories(&s)?;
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
        if let Some(old) = previous {
            require(is_id(old), DENY)?;
            require(s.db[0].execute("UPDATE app_settings SET setting_key=?,value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=? AND json_extract(value_json,'$.write')=?",params![grant,raw,now(),self.grant_scope(),old,self.installation,write])?==1,CONFLICT)?;
            self.grants.lock().unwrap().remove(old);
        } else {
            require(s.db[0].execute("INSERT INTO app_settings SELECT ?1,?2,?3,?4 WHERE (SELECT count(*) FROM app_settings WHERE scope=?1)<16",params![self.grant_scope(),grant,raw,now()])?==1,Error("grant_limit"))?;
        }
        self.grants.lock().unwrap().insert(grant, pin);
        s.changed();
        Ok(value)
    }
    pub fn revoke_directory(&self, grant: &str) -> Result<()> {
        self.check(true)?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        require(is_id(grant), DENY)?;
        s.db[0].execute("DELETE FROM app_settings WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.installationId')=?",params![self.grant_scope(),grant,self.installation])?;
        self.grants.lock().unwrap().remove(grant);
        s.changed();
        Ok(())
    }
    fn scoped_path(
        &self,
        s: &Stores,
        scope: &str,
        name: &str,
        write: bool,
    ) -> Result<Option<PathBuf>> {
        self.check(write)?;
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
            let mut allowed = false;
            for grant in self.directories(s)? {
                let dir = &grant["directory"];
                let base = Path::new(string(dir, "path"));
                if let Ok(rel) = path.strip_prefix(base)
                    && (!write || grant["write"] == true)
                {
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
                    let mut pins = self.grants.lock().unwrap();
                    let key = string(&grant, "id");
                    if !pins.contains_key(key) {
                        pins.insert(key.into(), Pin::new(base)?);
                    }
                    let pin = &pins[key];
                    pin.verify()?;
                    require(dir["options"]["identity"] == pin.directory_key()?, DENY)?;
                    allowed = true;
                    break;
                }
            }
            require(allowed, DENY)?;
            path.to_owned()
        };
        ancestry(&path)?;
        Ok(Some(path))
    }
    fn scoped_input(&self, db: &Connection, request: &str) -> Result<Option<Scoped>> {
        Ok(db.query_row("SELECT request_id,path,scope,expected_hash,total_bytes,deleting,body,revision,phase FROM plugin_scoped_file_requests WHERE request_id=? AND installation_id=? AND module_key=?",params![request,self.installation,self.module],|r|Ok(Scoped{request:r.get(0)?,path:r.get(1)?,scope:r.get(2)?,expected:r.get(3)?,total:r.get(4)?,deleting:r.get(5)?,bytes:r.get(6)?,revision:r.get(7)?,phase:r.get(8)?})).optional()?)
    }
    pub(super) fn scoped(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let runtime = &s.db[3];
        let request = string(v, "requestId");
        let name = string(v, "path");
        let scope = string(v, "scope");
        let expected = v["expectedHash"].as_str();
        let total = number(v, "totalBytes") as usize;
        let deleting = v["delete"] == true;
        match op {
            "files.grants.list" => return Ok(json!(self.directories(s)?)),
            "files.scoped.read" => {
                require(!runtime.prepare("SELECT 1 FROM plugin_scoped_file_requests WHERE installation_id=? AND module_key=? AND path=? AND scope=? AND phase='prepared'")?.exists(params![self.installation,self.module,name,scope])?,UNKNOWN)?;
                let Some(path) = self.scoped_path(s, scope, name, false)? else {
                    return Ok(Value::Null);
                };
                if !present(&path)? {
                    return Ok(Value::Null);
                }
                let bytes = read(&path, 1 << 20)?;
                let hash = digest(&bytes);
                require(expected.is_none_or(|h| hash == h), EXTERNAL)?;
                let mut info =
                    json!({"path":name,"scope":scope,"contentHash":hash,"size":bytes.len()});
                chunk(
                    &mut info,
                    &bytes,
                    std::str::from_utf8(&bytes).ok(),
                    v,
                    true,
                    true,
                )?;
                return Ok(info);
            }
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
                    total <= 1 << 20
                        && (!deleting || total == 0)
                        && expected.is_none_or(valid_digest),
                    ARG,
                )?;
                self.scoped_path(s, scope, name, true)?.ok_or(UNSAFE)?;
                if let Some(r) = self.scoped_input(runtime, request)? {
                    require(
                        r.path == name
                            && r.scope == scope
                            && r.total == total
                            && r.deleting == deleting
                            && r.expected.as_deref() == expected,
                        CONFLICT,
                    )?;
                    return Ok(r.progress());
                }
                require(runtime.query_row("SELECT count(*)<4096 AND coalesce(sum(total_bytes),0)+?<=41943040 AND coalesce(sum(installation_id=?),0)<128 FROM plugin_scoped_file_requests",params![total,self.installation],|row|row.get(0))?,Error("protected_input_quota_exceeded"))?;
                runtime.execute("INSERT INTO plugin_scoped_file_requests VALUES(?,?,?,?,?,?,?,?,x'',0,'uploading',?)",params![request,self.installation,self.module,name,scope,expected,total,deleting,now()]).map_err(|_|UNKNOWN)?;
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
                        && r.bytes.len() == number(v, "offset") as usize
                        && r.bytes.len() + frame.len() <= r.total,
                    CONFLICT,
                )?;
                r.bytes.extend(frame);
                r.revision += 1;
                runtime.execute(
                    "UPDATE plugin_scoped_file_requests SET body=?,revision=? WHERE request_id=?",
                    params![r.bytes, r.revision, request],
                )?;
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
                runtime.execute(
                    "DELETE FROM plugin_scoped_file_requests WHERE request_id=?",
                    [request],
                )?;
                return Ok(Value::Null);
            }
            "files.scoped.commit" | "files.scoped.reconcile" => {
                let path = self
                    .scoped_path(s, &r.scope, &r.path, true)?
                    .ok_or(UNSAFE)?;
                let pin = Pin::new(path.parent().ok_or(ARG)?)?;
                if r.phase == "committed" {
                    return Ok(r.progress());
                }
                let stage = path.with_file_name(format!(".reeflat-write-{request}"));
                let backup = path.with_file_name(format!(".reeflat-backup-{request}"));
                require(path != stage && path != backup, ARG)?;
                let current = file_hash(&path)?;
                let expected = r.expected.as_deref();
                let recovering = op.ends_with("reconcile") && r.phase == "prepared";
                require(r.bytes.len() == r.total, UNKNOWN)?;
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
                        write_new(&stage, &r.bytes)?
                    }
                    runtime.execute("UPDATE plugin_scoped_file_requests SET phase='prepared' WHERE request_id=?",[request]).map_err(|_|UNKNOWN)?;
                    self.checkpoint("prepared")?;
                }
                let saved = file_hash(&backup)?;
                let staged = file_hash(&stage)?;
                let intended = (!r.deleting).then(|| digest(&r.bytes));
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
                r.phase = "committed".into()
            }
            _ => (),
        }
        Ok(r.progress())
    }
}
fn file_hash(path: &Path) -> Result<Option<String>> {
    if present(path)? {
        Ok(Some(digest(read(path, 1 << 20)?)))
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
        tx.commit().map_err(|_| UNKNOWN)?;
        stores.changed();
        Ok(())
    }
}
