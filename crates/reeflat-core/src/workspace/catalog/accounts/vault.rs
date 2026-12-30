use super::*;
use ed25519_dalek::SigningKey;

const INSTALLATION_SCOPE: &str = "reeflat-account-installation";
pub(super) const SESSION: &str = "account-session";
pub(super) const CHECKOUT: &str = "account-checkout";
pub(super) const PROOF: &str = "account-proof";
pub(super) const KEYS: &str = "account-entitlement-keys";
pub(super) struct Vault {
    pub root: Arc<Root>,
    pub header: String,
    pub name: String,
    pub installation: String,
    pub platform: String,
    origin_key: String,
    scope: String,
}
#[derive(Default)]
pub(super) struct Stored {
    pub value: Value,
    pub revision: String,
    serial: i64,
}
fn publish_installation(directory: &Pin, stage: &Path, path: &Path) -> Result<()> {
    directory.verify()?;
    #[cfg(target_os = "android")]
    let published = crate::workspace::rename_noreplace(stage, path);
    #[cfg(not(target_os = "android"))]
    let published = fs::hard_link(stage, path);
    directory.verify()?;
    if cfg!(not(target_os = "android")) || published.is_err() {
        fs::remove_file(stage)?;
    }
    directory.sync()?;
    match published {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}
impl Vault {
    pub fn installation(
        options: &Options,
        protector: &dyn SecretProtector,
    ) -> Result<(String, String, String)> {
        require(options.settings.is_absolute(), UNSAFE)?;
        let directory = Pin::new(&options.settings)?;
        let path = options
            .settings
            .join(if reeflat_contract::account::PREVIEW {
                "preview-installation.key"
            } else {
                "account-installation.key"
            });
        if !present(&path)? {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).map_err(|_| UNAVAILABLE)?;
            let sealed = protector.protect(INSTALLATION_SCOPE, &seed)?;
            require(
                !sealed.windows(32).any(|v| v == seed)
                    && protector.unprotect(INSTALLATION_SCOPE, &sealed)? == seed,
                UNAVAILABLE,
            )?;
            seed.fill(0);
            let stage = options.settings.join(id()?);
            write_new(&stage, &sealed)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&stage, fs::Permissions::from_mode(0o600))?;
            }
            publish_installation(&directory, &stage, &path)?;
        }
        directory.verify()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            require(
                path.symlink_metadata()?.permissions().mode() & 0o077 == 0,
                UNAVAILABLE,
            )?;
        }
        let mut seed = protector.unprotect(INSTALLATION_SCOPE, &read(&path, 65536)?)?;
        require(seed.len() == 32, UNAVAILABLE)?;
        let platform = options.backend.clone();
        require(
            (1..=30).contains(&platform.len())
                && platform
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
            INVALID,
        )?;
        let name = device_name::suggestion(options);
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Installation<'a> {
            key: String,
            display_name: &'a str,
            platform: &'a str,
        }
        let header = B64.encode(encode(&Installation {
            key: B64.encode(&seed),
            display_name: &name,
            platform: &platform,
        })?);
        let installation = B64.encode(Sha256::digest(&seed));
        seed.fill(0);
        Ok((header, installation, name))
    }
    pub fn new(root: &Arc<Root>, options: &Options) -> Result<Self> {
        let stores = root.inner.lock().unwrap();
        stores.check()?;
        let (header, installation, name) = Self::installation(options, stores.secrets.as_ref())?;
        let platform = options.backend.clone();
        let g = &stores.g;
        let origin_key = digest(&*ORIGIN);
        let scope = format!(
            "account-session:{}:{}:{}:{origin_key}:{installation}",
            g.core_id, g.space_id, g.device_id
        );
        Ok(Self {
            root: root.clone(),
            header,
            installation,
            name,
            platform,
            origin_key,
            scope,
        })
    }
    fn address(&self, kind: &str, request: &str) -> (String, &str) {
        let scope = match kind {
            "sync-secret" => format!("{}:sync", self.scope),
            SESSION => self.scope.clone(),
            CHECKOUT => format!("{}:checkout", self.scope),
            PROOF => format!("{}:proof:{request}", self.scope),
            _ => format!("{}:keys", self.scope),
        };
        (scope, &self.origin_key)
    }
    pub fn load(&self, kind: &str, request: &str) -> Result<Stored> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let (scope, origin) = self.address(kind, request);
        let key = if kind == PROOF { request } else { origin };
        let max = if kind == KEYS { 1 << 20 } else { 131072 };
        let raw:Option<String>=s.db[0].query_row("SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?",params![max,format!("{kind}:{}",s.g.device_id),key],|r|r.get(0)).optional()?;
        let Some(raw) = raw else {
            return Ok(Stored::default());
        };
        let row: Value = serde_json::from_str(&raw)?;
        let serial = number(&row, "revision");
        require(
            shape(&row, "format origin revision protector sealed", "")
                && canonical(&row)? == raw
                && row["format"] == 1
                && row["origin"] == *ORIGIN
                && row["protector"] == s.secrets.kind()
                && (1..=9007199254740991).contains(&serial),
            UNAVAILABLE,
        )?;
        let sealed = B64
            .decode(string(&row, "sealed"))
            .map_err(|_| UNAVAILABLE)?;
        require((29..=max / 2).contains(&sealed.len()), UNAVAILABLE)?;
        let mut plain = s
            .secrets
            .unprotect(&scope, &sealed)
            .map_err(|_| UNAVAILABLE)?;
        let decoded = if plain == b"null" {
            Ok(Value::Null)
        } else {
            wire::decode_value(&plain).map_err(|_| UNAVAILABLE)
        };
        plain.fill(0);
        Ok(Stored {
            value: decoded?,
            revision: digest(raw),
            serial,
        })
    }
    pub fn save(
        &self,
        kind: &str,
        request: &str,
        prior: &Stored,
        value: Value,
        session: Option<&str>,
    ) -> Result<Stored> {
        let (scope, origin) = self.address(kind, request);
        let key = if kind == PROOF { request } else { origin };
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        let bucket = format!("{kind}:{}", s.g.device_id);
        let serial = prior.serial + 1;
        let mut plain = canonical(&value)?.into_bytes();
        let limit = if kind == KEYS { 1 << 19 } else { 32768 };
        require(plain.len() <= limit && serial <= 9007199254740991, BAD)?;
        let sealed = s.secrets.protect(&scope, &plain)?;
        require(
            (29..=limit * 2).contains(&sealed.len())
                && !sealed.windows(plain.len()).any(|w| w == plain)
                && s.secrets.unprotect(&scope, &sealed)? == plain,
            UNAVAILABLE,
        )?;
        plain.fill(0);
        let row = canonical(
            &json!({"format":1,"revision":serial,"origin":&*ORIGIN,"protector":s.secrets.kind(),"sealed":B64.encode(sealed)}),
        )?;
        let session_scope = format!("{SESSION}:{}", s.g.device_id);
        let checkout_scope = format!("{CHECKOUT}:{}", s.g.device_id);
        let tx = s.db[0].transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = |name: &str, k: &str| -> Result<String> {
            let raw: Option<String> = tx
                .query_row(
                    "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                    [name, k],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(raw.map(digest).unwrap_or_default())
        };
        require(current(&bucket, key)? == prior.revision, CONFLICT)?;
        if kind == SESSION
            && (value.is_null() || prior.value["account"]["accountId"] != value["account"]["id"])
        {
            tx.execute(
                "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
                params![checkout_scope, origin],
            )?;
        }
        if let Some(expected) = session {
            require(current(&session_scope, origin)? == expected, CONFLICT)?
        }
        if prior.serial == 0 {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM app_settings WHERE scope LIKE ?",
                [format!("{kind}:%")],
                |r| r.get(0),
            )?;
            require(count < if kind == PROOF { 64 } else { 16 }, CONFLICT)?;
        }
        tx.execute("INSERT OR REPLACE INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)",params![bucket,key,row,now()])?;
        tx.commit()?;
        Ok(Stored {
            value,
            revision: digest(row),
            serial,
        })
    }
    pub fn public_key(&self) -> Result<String> {
        self.root.sync_identity_key(false)
    }
}
pub(super) fn store_identity(
    db: &Connection,
    generation: &Generation,
    secrets: &dyn SecretProtector,
    signer: &SigningKey,
) -> Result<()> {
    let scope = format!(
        "sync-signing:{}:{}:{}",
        generation.core_id, generation.space_id, generation.device_id
    );
    let seed = signer.as_bytes();
    let sealed = secrets.protect(&scope, seed)?;
    let unsealed = zeroize::Zeroizing::new(secrets.unprotect(&scope, &sealed)?);
    require(
        (60..=16384).contains(&sealed.len())
            && !sealed.windows(32).any(|window| window == seed)
            && unsealed.as_slice() == seed,
        UNAVAILABLE,
    )?;
    require(db.execute("UPDATE local_device_identity SET signing_public_key=?,signing_protector=?,signing_secret=? WHERE singleton_key='local' AND signing_public_key IS NULL",params![signer.verifying_key().as_bytes().as_slice(),secrets.kind(),sealed])?==1,CONFLICT)
}
impl Root {
    pub fn prepare_sync_identity(&self) -> Result<String> {
        self.sync_identity_key(true)
    }
    fn sync_identity_key(&self, create: bool) -> Result<String> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let scope = format!(
            "sync-signing:{}:{}:{}",
            s.g.core_id, s.g.space_id, s.g.device_id
        );
        let (public,kind,sealed):(Option<Vec<u8>>,Option<String>,Option<Vec<u8>>)=s.db[0].query_row("SELECT signing_public_key,signing_protector,signing_secret FROM local_device_identity WHERE singleton_key='local'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let mut seed = [0u8; 32];
        if let Some(sealed) = sealed {
            require(kind.as_deref() == Some(s.secrets.kind()), UNAVAILABLE)?;
            seed = s
                .secrets
                .unprotect(&scope, &sealed)?
                .try_into()
                .map_err(|_| BAD)?;
        } else {
            require(public.is_none() && kind.is_none(), BAD)?;
            require(create, UNAVAILABLE)?;
            getrandom::fill(&mut seed).map_err(|_| UNAVAILABLE)?;
        }
        let derived = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        if let Some(public) = public {
            require(public == derived, BAD)?
        } else {
            store_identity(
                &s.db[0],
                &s.g,
                s.secrets.as_ref(),
                &SigningKey::from_bytes(&seed),
            )?;
        }
        seed.fill(0);
        Ok(B64.encode(derived))
    }
}
impl Vault {
    pub(super) fn reseal(
        &self,
        db: &Connection,
        g: &Generation,
        kind: &str,
        session: &Value,
        secrets: &dyn SecretProtector,
    ) -> Result<()> {
        let installation = self.scope.rsplit(':').next().ok_or(BAD)?;
        let scope = format!(
            "account-session:{}:{}:{}:{}:{installation}",
            g.core_id, g.space_id, g.device_id, self.origin_key
        );
        let scope = match kind {
            SESSION => scope,
            KEYS => format!("{scope}:keys"),
            _ => return Err(INVALID),
        };
        let mut plain = canonical(session)?.into_bytes();
        let sealed = secrets.protect(&scope, &plain)?;
        require(
            (29..=65536).contains(&sealed.len())
                && !sealed.windows(plain.len()).any(|v| v == plain)
                && secrets.unprotect(&scope, &sealed)? == plain,
            UNAVAILABLE,
        )?;
        plain.fill(0);
        let row = canonical(
            &json!({"format":1,"revision":1,"origin":&*ORIGIN,"protector":secrets.kind(),"sealed":B64.encode(sealed)}),
        )?;
        db.execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![
                format!("{kind}:{}", g.device_id),
                self.origin_key,
                row,
                now()
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod publication {
    use super::*;

    #[test]
    fn existing_installation_survives() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let directory = Pin::new(folder.path())?;
        let target = folder.path().join("key");
        let stage = folder.path().join("stage");
        write_new(&target, b"original")?;
        write_new(&stage, b"replacement")?;
        publish_installation(&directory, &stage, &target)?;
        assert_eq!(fs::read(target)?, b"original");
        assert!(!stage.try_exists()?);
        Ok(())
    }

    #[test]
    fn failed_publication_removes_stage() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let directory = Pin::new(folder.path())?;
        let target = folder.path().join("absent/key");
        let stage = folder.path().join("stage");
        write_new(&stage, b"sealed")?;
        assert!(publish_installation(&directory, &stage, &target).is_err());
        assert!(!stage.try_exists()? && !target.try_exists()?);
        Ok(())
    }

    #[test]
    fn concurrent_publications_keep_one_key() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let directory = Pin::new(folder.path())?;
        let target = folder.path().join("key");
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let publish = |name: &str| {
                let stage = folder.path().join(name);
                write_new(&stage, name.as_bytes()).unwrap();
                ready.wait();
                publish_installation(&directory, &stage, &target).unwrap();
                assert!(!stage.try_exists().unwrap());
                fs::read_to_string(&target).unwrap()
            };
            let first = scope.spawn(move || publish("first"));
            let second = publish("second");
            assert!(matches!(second.as_str(), "first" | "second"));
            assert_eq!(first.join().unwrap(), second);
        });
        Ok(())
    }
}
