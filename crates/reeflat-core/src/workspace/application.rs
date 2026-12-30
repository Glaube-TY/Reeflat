use super::*;
struct ApplicationDatabase {
    db: Connection,
    pin: Pin,
    path: PathBuf,
    identity: Identity,
}
impl ApplicationDatabase {
    fn open(dir: &Path, name: &str, app: i32, schema: &str) -> Result<Self> {
        backup::ensure_dir(dir)?;
        let pin = Pin::new(dir)?;
        let path = dir.join(name);
        let create = !present(&path)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let file = dir.join(format!("{name}{suffix}"));
            if present(&file)? {
                open_file(&file)?;
            }
        }
        if create {
            write_new(&path, b"")?
        }
        let identity = file_id(&path)?;
        let db = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA busy_timeout=5000; PRAGMA synchronous=FULL;")?;
        if create {
            db.execute_batch(&format!("BEGIN IMMEDIATE; PRAGMA application_id={app}; PRAGMA user_version=1; {schema};COMMIT"))?
        }
        require(
            db.query_row("PRAGMA application_id", [], |r| r.get::<_, i32>(0))? == app
                && db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 1
                && db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok",
            BAD,
        )?;
        Ok(Self {
            db,
            pin,
            path,
            identity,
        })
    }
    fn checked(&self) -> Result<&Connection> {
        self.pin.verify()?;
        require(file_id(&self.path)? == self.identity, CHANGED)?;
        Ok(&self.db)
    }
}
pub struct WorkspaceIndex(ApplicationDatabase);
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub path: PathBuf,
    pub space_id: String,
    pub opened_at: i64,
    pub saved_at: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recovery: bool,
}
fn key(path: &Path) -> Result<String> {
    let clean = path.components().collect::<PathBuf>();
    let s = clean.to_str().ok_or(INVALID)?;
    Ok(if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into()
    })
}
impl WorkspaceIndex {
    pub fn open(directory: &Path) -> Result<Self> {
        let index = Self(ApplicationDatabase::open(
            directory,
            "workspaces.sqlite",
            1380338008,
            "CREATE TABLE workspaces(path_key TEXT PRIMARY KEY,path TEXT NOT NULL,space_id TEXT NOT NULL,opened_at INTEGER NOT NULL,saved_at INTEGER NOT NULL DEFAULT 0)",
        )?);
        index.list()?;
        Ok(index)
    }
    pub fn list(&self) -> Result<Vec<Location>> {
        let mut stmt=self.0.checked()?.prepare("SELECT path,space_id,opened_at,saved_at FROM workspaces ORDER BY CASE WHEN saved_at>0 THEN 1 ELSE 0 END DESC,saved_at DESC,opened_at DESC,path_key LIMIT 512")?;
        let mut items = vec![];
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path = PathBuf::from(r.get::<_, String>(0)?);
            let space_id: String = r.get(1)?;
            let opened_at = r.get(2)?;
            let saved: i64 = r.get(3)?;
            require(
                path.is_absolute() && is_id(&space_id) && opened_at >= 0 && saved >= 0,
                BAD,
            )?;
            items.push(Location {
                path,
                space_id,
                opened_at,
                saved_at: saved.to_string(),
                recovery: false,
            })
        }
        Ok(items)
    }
    pub fn expected_id(&self, path: &Path) -> Result<Option<String>> {
        let value: Option<String> = self
            .0
            .checked()?
            .query_row(
                "SELECT space_id FROM workspaces WHERE path_key=?",
                [key(path)?],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| LOST)?;
        require(value.as_deref().is_none_or(is_id), LOST)?;
        Ok(value)
    }
    pub fn remember(&self, path: &Path, space: &str) -> Result<()> {
        require(
            path.is_absolute() && is_id(space) && path.as_os_str().len() <= 8192,
            INVALID,
        )?;
        self.0.checked()?.execute("INSERT INTO workspaces(path_key,path,space_id,opened_at,saved_at) VALUES(?,?,?,?,0) ON CONFLICT(path_key) DO UPDATE SET path=excluded.path,space_id=excluded.space_id,opened_at=excluded.opened_at,saved_at=CASE WHEN workspaces.space_id=excluded.space_id THEN workspaces.saved_at ELSE 0 END",params![key(path)?,path.components().collect::<PathBuf>().to_str(),space,elapsed().as_millis() as i64])?;
        Ok(())
    }
    pub fn saved(&self, path: &Path, space: &str, stamp: &str) -> Result<()> {
        let n = stamp.parse::<i64>().map_err(|_| INVALID)?;
        require(
            is_id(space) && n > 0 && (n as u128) <= elapsed().as_nanos() + 60_000_000_000,
            INVALID,
        )?;
        self.0.checked()?.execute(
            "UPDATE workspaces SET saved_at=max(saved_at,?) WHERE path_key=? AND space_id=?",
            params![n, key(path)?, space],
        )?;
        Ok(())
    }
    pub fn forget(&self, path: &Path) -> Result<()> {
        require(path.is_absolute(), INVALID)?;
        self.0
            .checked()?
            .execute("DELETE FROM workspaces WHERE path_key=?", [key(path)?])?;
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Updates {
    format: u8,
    channel: String,
    frequency: String,
    skipped_version: String,
    last_checked_at: BTreeMap<String, i64>,
    backoff_until: BTreeMap<String, i64>,
}
impl Updates {
    fn valid(&self) -> bool {
        self.format == 1
            && matches!(self.channel.as_str(), "stable" | "preview")
            && matches!(
                self.frequency.as_str(),
                "manual" | "startup" | "daily" | "weekly"
            )
            && (self.skipped_version.is_empty() || backup::release(&self.skipped_version).is_ok())
            && [&self.last_checked_at, &self.backoff_until]
                .iter()
                .all(|map| {
                    map.len() == 2
                        && ["stable", "preview"].iter().all(|&k| {
                            map.get(k)
                                .is_some_and(|n| (0..=253402300799999).contains(n))
                        })
                })
    }
}
pub fn installation_updates(directory: &Path, action: &str, raw: &[u8]) -> Result<Value> {
    require(
        raw.len() <= 1024 && (action != "read" || raw == b"{}"),
        INVALID,
    )?;
    let settings = ApplicationSettings::open(directory)?.0;
    let tx = settings.checked()?.unchecked_transaction()?;
    let body: String = tx
        .query_row(
            "SELECT value_json FROM application_settings WHERE setting_key='update-preferences'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let stamps = BTreeMap::from([("stable".into(), 0), ("preview".into(), 0)]);
    let mut prefs: Updates = if body.is_empty() {
        Updates {
            format: 1,
            channel: "stable".into(),
            frequency: "daily".into(),
            skipped_version: String::new(),
            last_checked_at: stamps.clone(),
            backoff_until: stamps,
        }
    } else {
        wire::decode(body.as_bytes()).map_err(|_| BAD)?
    };
    require(body.len() <= 1024 && prefs.valid(), BAD)?;
    let mut state = digest(&body);
    match action {
        "read" => {}
        "configure" => {
            let v = service::object(raw, &["state", "channel", "frequency", "skippedVersion"])?;
            prefs.channel = service::field(&v, "channel")?.into();
            prefs.frequency = service::field(&v, "frequency")?.into();
            prefs.skipped_version = service::field(&v, "skippedVersion")?.into();
            require(
                prefs.valid() && valid_digest(service::field(&v, "state")?),
                INVALID,
            )?;
            require(v["state"] == state, CONFLICT)?
        }
        "record" => {
            let v = service::object(raw, &["channel", "failures"])?;
            let channel = service::field(&v, "channel")?;
            require(prefs.last_checked_at.contains_key(channel), INVALID)?;
            let failures = v["failures"].as_u64().filter(|v| *v <= 4).ok_or(INVALID)?;
            let stamp = elapsed().as_millis() as i64;
            let until = if failures == 0 {
                prefs.last_checked_at.insert(channel.into(), stamp);
                0
            } else {
                stamp + [0, 30, 120, 360, 1440][failures as usize] * 60000
            };
            prefs.backoff_until.insert(channel.into(), until);
        }
        _ => return Err(INVALID),
    }
    if action != "read" {
        let next = String::from_utf8(encode(&prefs)?).map_err(|_| BAD)?;
        state = digest(&next);
        tx.execute(
            "INSERT OR REPLACE INTO application_settings VALUES('update-preferences',?)",
            [next],
        )?;
    }
    tx.commit()?;
    let mut result = json!(prefs);
    result["state"] = json!(state);
    Ok(result)
}
pub struct ApplicationSettings(ApplicationDatabase);
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Window {
    format: u8,
    minimize_to_tray: bool,
    #[serde(default = "default_startup")]
    startup_behavior: String,
}
fn default_startup() -> String {
    "restore-last".into()
}
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Rectangle {
    pub x: i32,
    pub y: i32,
    pub width: i64,
    pub height: i64,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowGeometry {
    pub format: u8,
    pub bounds: Rectangle,
    pub work_area: Rectangle,
    pub maximized: bool,
}
impl WindowGeometry {
    fn valid(&self) -> bool {
        self.format == 1
            && (360..=16384).contains(&self.bounds.width)
            && (480..=16384).contains(&self.bounds.height)
            && [self.bounds, self.work_area].iter().all(|r| {
                (-32768..=32768).contains(&r.x)
                    && (-32768..=32768).contains(&r.y)
                    && (1..=wire::SAFE).contains(&r.width)
                    && (1..=wire::SAFE).contains(&r.height)
            })
    }
}
impl ApplicationSettings {
    pub fn open(dir: &Path) -> Result<Self> {
        Ok(Self(ApplicationDatabase::open(
            dir,
            "application-settings.sqlite",
            1380338003,
            "CREATE TABLE IF NOT EXISTS application_settings(setting_key TEXT PRIMARY KEY,value_json TEXT NOT NULL)",
        )?))
    }
    pub(super) fn notification_settings(&self) -> Result<&Connection> {
        self.0.checked()
    }
    pub(crate) fn change<T>(
        &self,
        key: &str,
        max: usize,
        apply: impl FnOnce(&[u8]) -> Result<(T, Option<Vec<u8>>)>,
    ) -> Result<T> {
        let tx = self.0.checked()?.unchecked_transaction()?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT value_json FROM application_settings WHERE setting_key=?",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        require(
            stored.as_ref().is_none_or(|s| (1..=max).contains(&s.len())),
            BAD,
        )?;
        let (result, next) = apply(stored.unwrap_or_default().as_bytes())?;
        if let Some(bytes) = next {
            require(bytes.len() <= max, INVALID)?;
            tx.execute(
                "INSERT OR REPLACE INTO application_settings VALUES(?,?)",
                params![key, String::from_utf8(bytes).map_err(|_| BAD)?],
            )?;
        }
        tx.commit()?;
        Ok(result)
    }
    pub fn ui_zoom(&self, update: Option<(&str, u16)>) -> Result<Value> {
        self.change("ui-zoom", 128, |raw| {
            let mut value: u16 = if raw.is_empty() {
                100
            } else {
                serde_json::from_slice(raw).map_err(|_| BAD)?
            };
            let valid = |zoom| matches!(zoom, 80 | 90 | 100 | 110 | 125 | 150);
            require(valid(value), BAD)?;
            let mut state = digest(raw);
            let mut next = None;
            if let Some((expected, zoom)) = update {
                require(expected == state, CONFLICT)?;
                require(valid(zoom), INVALID)?;
                if zoom != value {
                    value = zoom;
                    let bytes = encode(&value)?;
                    state = digest(&bytes);
                    next = Some(bytes);
                }
            }
            Ok((json!({"value":value,"state":state}), next))
        })
    }
    pub fn network_proxy(&self, update: Option<&str>) -> Result<String> {
        self.change("network-proxy", 128, |raw| {
            let current: String = if raw.is_empty() {
                "auto".into()
            } else {
                serde_json::from_slice(raw).map_err(|_| BAD)?
            };
            let mode = update.unwrap_or(&current);
            require(matches!(mode, "auto" | "direct"), INVALID)?;
            let next = if current == mode {
                None
            } else {
                Some(encode(&mode)?)
            };
            Ok((mode.to_string(), next))
        })
    }
    pub fn window(&self, update: Option<(&str, bool, &str)>) -> Result<Value> {
        self.change("window",512,|raw|{
 let valid=|s:&str|matches!(s,"restore-last"|"choose-space");
 let mut v=if raw.is_empty(){Window{format:1,minimize_to_tray:false,startup_behavior:default_startup()}}else{wire::decode(raw).map_err(|_|BAD)?};
 require(v.format==1&&valid(&v.startup_behavior),BAD)?;
 let mut state=digest(raw);let mut next=None;
 if let Some((expected,tray,behavior))=update{
 require(valid(behavior),INVALID)?;require(expected==state,CONFLICT)?;
 if v.minimize_to_tray!=tray||v.startup_behavior!=behavior{v.minimize_to_tray=tray;v.startup_behavior=behavior.into();let body=encode(&v)?;state=digest(&body);next=Some(body)}
 }
 Ok((json!({"minimizeToTray":v.minimize_to_tray,"startupBehavior":v.startup_behavior,"state":state}),next))
 })
    }
    pub fn geometry(&self, next: Option<WindowGeometry>) -> Result<Option<WindowGeometry>> {
        self.change("window-geometry", 1024, |raw| {
            if let Some(v) = next {
                require(v.valid(), INVALID)?;
                return Ok((next, Some(encode(&v)?)));
            }
            if raw.is_empty() {
                return Ok((None, None));
            }
            let v: WindowGeometry = wire::decode(raw).map_err(|_| BAD)?;
            require(v.valid(), BAD)?;
            Ok((Some(v), None))
        })
    }
    pub fn appearance_mode(&self, next: Option<&str>) -> Result<String> {
        self.change("reeflat.appearanceMode", 64, |raw| {
            let valid = |mode: &str| matches!(mode, "system" | "light" | "dark");
            let current: String = if raw.is_empty() {
                "system".into()
            } else {
                serde_json::from_slice(raw)?
            };
            require(valid(&current), BAD)?;
            if let Some(mode) = next {
                require(valid(mode), INVALID)?;
                if mode != current {
                    return Ok((mode.into(), Some(encode(&mode)?)));
                }
            }
            Ok((current, None))
        })
    }
    pub fn language(&self, next: Option<(&str, bool)>) -> Result<String> {
        self.change("language", 512, |raw| {
            let valid = |s: &str| matches!(s, "system" | "zh" | "en");
            let current: String = if raw.is_empty() {
                "system".into()
            } else {
                serde_json::from_slice(raw)?
            };
            require(valid(&current), BAD)?;
            if let Some((language, import)) = next {
                require(valid(language), INVALID)?;
                if raw.is_empty() || !import && current != language {
                    return Ok((language.into(), Some(encode(&language)?)));
                }
            }
            Ok((current, None))
        })
    }
}
impl ApplicationSettings {
    pub fn installation(&self) -> Result<String> {
        self.change("installation", 128, |raw| {
            if raw.is_empty() {
                let value = id()?;
                let encoded = encode(&value)?;
                return Ok((value, Some(encoded)));
            }
            let value: String = serde_json::from_slice(raw).map_err(|_| BAD)?;
            require(is_id(&value), BAD)?;
            Ok((value, None))
        })
    }
}
