use super::*;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use reeflat_contract::{
    broker::{CallEffect, Context, Current, Directory, Session},
    schema::plugin_key,
};
pub(super) fn object(raw: &[u8], keys: &[&str]) -> Result<Value> {
    let v = wire::decode_value(raw).map_err(|_| INVALID)?;
    require(
        v.as_object()
            .is_some_and(|map| map.keys().all(|s| keys.contains(&s.as_str()))),
        INVALID,
    )?;
    Ok(v)
}
pub(super) fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key).map_or(Ok(""), |s| s.as_str().ok_or(INVALID))
}
pub(super) fn device_key(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
pub(super) fn valid_change(v: &Value, request: &str) -> bool {
    let string = |key: &str| v[key].as_str().unwrap_or("");
    let workspace = string("workspaceId");
    let name = string("name");
    let panel = string("panelId");
    let module = string("moduleKey");
    let view = string("viewKey");
    let plain = module.is_empty() && view.is_empty();
    let action = string("action");
    if string("requestId") != request
        || !valid_digest(string("state"))
        || !v.as_object().is_some_and(|o| {
            o.iter().all(|(k, s)| match k.as_str() {
                "requestId" | "state" | "workspaceId" | "action" => s.is_string(),
                "fromWorkspaceId" => action == "movePanel" && s.is_string(),
                "panelId" | "moduleKey" | "viewKey" | "name" => {
                    s.as_str().is_some_and(|x| !x.is_empty())
                }
                "leftId" | "rightId" | "listGeneration" => action == "reorder" && s.is_string(),
                "observedName" => action == "rename" && s.as_str().is_some_and(|v| v.len() <= 4096),
                "members" => {
                    action == "clearPanels"
                        && s.as_array().is_some_and(|a| {
                            a.len() <= 2048 && a.iter().all(|v| v.as_str().is_some_and(is_id))
                        })
                }
                _ => false,
            })
        })
    {
        return false;
    }
    if action == "reorder" {
        return is_id(workspace)
            && plain
            && name.is_empty()
            && panel.is_empty()
            && is_id(string("listGeneration"))
            && ["leftId", "rightId"].iter().all(|key| {
                v[*key]
                    .as_str()
                    .is_some_and(|s| s.is_empty() || is_id(s) && s != workspace)
            });
    }
    is_id(workspace)
        && match action {
            "create" | "rename" => {
                plain && panel.is_empty() && !name.trim().is_empty() && name.len() <= 4096
            }
            "recover" | "remove" | "clearPanels" => plain && panel.is_empty() && name.is_empty(),
            "createPanel" | "movePanel" | "reparent" => {
                is_id(panel)
                    && plugin_key(module)
                    && plugin_key(view)
                    && name.is_empty()
                    && (action != "movePanel"
                        || is_id(string("fromWorkspaceId"))
                            && string("fromWorkspaceId") != workspace)
            }
            "discard" | "removePanel" => is_id(panel) && plain && name.is_empty(),
            _ => false,
        }
}
pub(super) fn valid_preferences(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.len() == 5)
        && v["id"].as_str().is_some_and(is_id)
        && v["revision"].as_u64().is_some_and(|n| n < 9007199254740991)
        && v["workspaceSidebarVisible"].is_boolean()
        && v["panelHeadersVisible"].is_boolean()
        && v["globalThemeKey"]
            .as_str()
            .is_some_and(|k| k.len() <= 64 && device_key(k) && k == k.to_lowercase())
}
pub(super) fn validate_intents(db: &Connection) -> Result<()> {
    let mut owners = BTreeMap::new();
    let mut bytes = 0;
    let mut stmt=db.prepare("SELECT device_key,request_id,operation_key,input_json,request_fingerprint FROM platform_command_intents LIMIT 4097")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while let Some(r) = rows.next()? {
        let device: String = r.get(0)?;
        let request: String = r.get(1)?;
        let op: String = r.get(2)?;
        let body: String = r.get(3)?;
        let input = wire::decode_value(body.as_bytes()).map_err(|_| BAD)?;
        require(
            device_key(&device)
                && is_id(&request)
                && body == canonical(&input)?
                && r.get::<_, String>(4)?
                    == database::fingerprint(&format!("platform/{device}"), &op, &body)?
                && match op.as_str() {
                    "workspace" => valid_change(&input, &request),
                    "preferences" => valid_preferences(&input),
                    _ => false,
                },
            BAD,
        )?;
        count += 1;
        let n = owners.entry(device).or_insert(0);
        *n += 1;
        bytes += body.len();
        require(*n <= 128 && count <= 4096 && bytes <= 40 << 20, BAD)?
    }
    Ok(())
}
impl Stores {
    fn pending(&mut self, device: &str, op: &str, request: &str) -> Result<Value> {
        validate_intents(&self.db[3])?;
        let mut result = vec![];
        let mut query=self.db[3].prepare("SELECT request_id,operation_key,input_json,request_fingerprint,created_at FROM platform_command_intents WHERE device_key=? ORDER BY created_at,request_id")?;
        let mut rows = query.query([device])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            if !request.is_empty() && request != key {
                continue;
            }
            let operation: String = row.get(1)?;
            let body: String = row.get(2)?;
            let fingerprint: String = row.get(3)?;
            let receipt:Option<(String,String,String)>=self.db[1].query_row("SELECT owner_domain_key,request_fingerprint,result_json FROM local_command_receipts WHERE device_id=? AND request_id=?",params![self.g.device_id,key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let receipt = if let Some((owner, hash, source)) = receipt {
                require(owner == "platform" && hash == fingerprint, CONFLICT)?;
                let value = recovery::receipt(&source)?;
                require(
                    value["outcome"] == "rejected"
                        || value["outcome"] == "confirmed" && value[&operation].is_object(),
                    BAD,
                )?;
                value
            } else {
                json!({"outcome":"unknown"})
            };
            let mut summary = json!({"requestId":key,"operation":operation,"createdAt":row.get::<_,i64>(4)?,"outcome":receipt["outcome"]});
            if request.is_empty() {
                result.push(summary);
                continue;
            }
            if op == "forget" {
                require(receipt["outcome"] != "unknown", CONFLICT)?;
                drop(rows);
                drop(query);
                require(self.db[3].execute("DELETE FROM platform_command_intents WHERE request_id=? AND device_key=? AND request_fingerprint=? AND input_json=?",params![key,device,fingerprint,body])?==1,CONFLICT)?;
                self.changed();
                return Ok(Value::Null);
            }
            summary["input"] = serde_json::from_str(&body)?;
            summary["result"] = receipt[&operation].clone();
            summary["error"] = receipt["error"].clone();
            return Ok(summary);
        }
        match op {
            "pending" => Ok(json!(result)),
            "outcome" => Ok(Value::Null),
            _ => Err(Error("not_found")),
        }
    }
    fn local(&mut self, device: &str, request: Option<Configure>) -> Result<Value> {
        use std::fmt::Write;
        let scope = format!("device:{device}");
        let purpose = format!("reeflat-local-api:{}:{device}", self.g.core_id);
        let body: String = self.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='local-api'",
                [&scope],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let mut value = Envelope {
            port: 53880,
            ..Default::default()
        };
        let mut token = String::new();
        if !body.is_empty() {
            value = wire::decode(body.as_bytes()).map_err(|_| BAD)?;
            require(
                value.format == 1
                    && value.port >= 1024
                    && !value.protector.is_empty()
                    && !value.sealed.is_empty(),
                BAD,
            )?;
            require(value.protector == self.secrets.kind(), DENIED)?;
            let mut raw = self.secrets.unprotect(
                &purpose,
                &STANDARD_NO_PAD.decode(&value.sealed).map_err(|_| BAD)?,
            )?;
            require(raw.len() == 32, BAD)?;
            for byte in &raw {
                write!(token, "{byte:02x}").unwrap()
            }
            raw.fill(0)
        }
        let state = digest(&body);
        if let Some(c) = request {
            require(c.port == 0 || (1024..=65535).contains(&c.port), DENIED)?;
            require(state == c.state, CONFLICT)?;
            let port = if c.port == 0 { 53880 } else { c.port as u16 };
            let remote = c.remote_enabled.unwrap_or(value.remote_enabled);
            if body.is_empty()
                || c.rotate
                || c.enabled != value.enabled
                || port != value.port
                || remote != value.remote_enabled
            {
                if c.rotate || body.is_empty() {
                    let mut secret = [0u8; 32];
                    getrandom::fill(&mut secret).map_err(|_| UNKNOWN)?;
                    let sealed = self.secrets.protect(&purpose, &secret);
                    secret.fill(0);
                    value.sealed = STANDARD_NO_PAD.encode(sealed?);
                    value.protector = self.secrets.kind().into();
                    value.format = 1
                }
                value.enabled = c.enabled;
                value.remote_enabled = remote;
                value.port = port;
                self.db[0].execute("INSERT INTO app_settings VALUES(?,'local-api',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at",params![scope,String::from_utf8(encode(&value)?).map_err(|_|BAD)?,now()])?;
                self.changed();
                return self.local(device, None);
            }
        }
        Ok(
            json!({"port":value.port,"remoteEnabled":value.remote_enabled,"enabled":value.enabled,"token":token,"state":state}),
        )
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    format: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    remote_enabled: bool,
    enabled: bool,
    port: u16,
    protector: String,
    sealed: String,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Configure {
    state: String,
    enabled: bool,
    port: i64,
    rotate: bool,
    remote_enabled: Option<bool>,
}
pub struct StorageBinding {
    pub installation_id: String,
    pub revision: i64,
    pub session: Arc<dyn Session>,
    pub current: Current,
}
pub trait Resources {
    fn binding(&self, plugin: &str) -> Option<StorageBinding>;
    fn select(&self, ctx: &Context, plugin: &str, purpose: &str) -> Result<Option<PathBuf>>;
    fn grant(
        &self,
        binding: &StorageBinding,
        path: &Path,
        export: bool,
        replace: &str,
    ) -> Result<Value>;
    fn revoke(&self, binding: &StorageBinding, key: &str) -> Result<()>;
}
pub struct Services<'a> {
    pub root: &'a Root,
    pub device: &'a str,
    pub catalog_context: &'a str,
    pub backend: &'a str,
    pub frontend: &'a str,
    pub capabilities: &'a [&'a str],
    pub agent_request: &'a str,
    pub external_transport: bool,
    pub resources: Option<(&'a Directory, &'a dyn Resources)>,
}
fn policy() -> Value {
    json!({"format":1,"selection":"shared-codec-and-referenced-objects","shared":["state:registered-shared-records","files/<pluginKey>:managed-files","files/<pluginKey>/.reeflat/versions:referenced-versions","plugins/themes:verified-packages-and-shared-selection"],"deviceLocal":["database:physical-database-files","core:device-settings-and-secrets","index:rebuildable-indexes","runtime:protected-inputs-and-runtime","files/.platform","files/<pluginKey>/.local","external:authorized-folders"],"marker":".nosync","snapshots":"comparison-snapshots-are-local; remote-recovery-baselines-remain-protocol-objects"})
}
impl Services<'_> {
    pub fn call(&self, ctx: &Context, operation: &str, raw: &[u8]) -> Result<CallEffect> {
        ctx.check_current().map_err(|_| DENIED)?;
        require(device_key(self.device), DENIED)?;
        let root = self.root;
        let path = {
            let stores = root.inner.lock().unwrap();
            stores.check()?;
            stores.path.clone()
        };
        let (prefix, op) = operation.rsplit_once('.').ok_or(INVALID)?;
        if matches!(
            operation,
            "platform.storage.choose"
                | "platform.storage.revoke"
                | "platform.backup.recover"
                | "platform.backup.maintenance"
                | "platform.backup.restore"
                | "platform.backup.create"
                | "platform.workspaces.forget"
                | "platform.local-api.configure"
        ) {
            require(!ctx.read_only, DENIED)?
        }
        if matches!(
            operation,
            "platform.storage.describe"
                | "system.status"
                | "system.environment"
                | "platform.local-api.read"
        ) {
            require(raw == b"{}", INVALID)?
        }
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "amd64",
            "x86" => "386",
            other => other,
        };
        let os = std::env::consts::OS;
        let value = match operation {
            "platform.storage.describe" => {
                let g = root.generation();
                json!({"spaceId":g.space_id,"deviceId":g.device_id,"storage":"sqlite","formatVersion":2,"syncPolicy":policy()})
            }
            "system.status" => {
                json!({"platform":os,"architecture":arch,"workspaceReady":true,"storage":"sqlite","timeUTC":time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).map_err(|_|BAD)?})
            }
            "system.environment" => {
                json!({"backend":self.backend,"frontend":self.frontend,"os":os,"architecture":arch,"capabilities":self.capabilities})
            }
            "platform.local-api.read" | "platform.local-api.configure" => {
                let request = if op == "read" {
                    None
                } else {
                    require(raw.len() <= 4096, INVALID)?;
                    Some(wire::decode(raw).map_err(|_| INVALID)?)
                };
                root.inner.lock().unwrap().local(self.device, request)?
            }
            "platform.workspaces.pending"
            | "platform.workspaces.outcome"
            | "platform.workspaces.forget" => {
                require(raw.len() <= 1024, INVALID)?;
                let v = object(raw, &["context", "requestId"])?;
                let key = field(&v, "requestId")?;
                require(
                    if op == "pending" {
                        key.is_empty()
                    } else {
                        is_id(key)
                    },
                    INVALID,
                )?;
                require(field(&v, "context")? == self.catalog_context, CONFLICT)?;
                root.inner.lock().unwrap().pending(self.device, op, key)?
            }
            _ if prefix == "platform.backup" => self.backup(ctx, op, raw, &path)?,
            _ if prefix == "platform.storage" => return self.storage(ctx, op, raw),
            _ => return Err(INVALID),
        };
        Ok(CallEffect::result(&value))
    }
    fn storage(&self, ctx: &Context, op: &str, raw: &[u8]) -> Result<CallEffect> {
        let v = match op {
            "discover" | "invoke" => {
                require(raw.len() <= 2097152, INVALID)?;
                let v = object(raw, &["pluginKey", "operationId", "input"])?;
                require(plugin_key(field(&v, "pluginKey")?), INVALID)?;
                field(&v, "operationId")?;
                v
            }
            "choose" => {
                let v = object(
                    raw,
                    &[
                        "pluginKey",
                        "installationId",
                        "revision",
                        "purpose",
                        "replace",
                    ],
                )?;
                let replace = field(&v, "replace")?;
                require(
                    matches!(field(&v, "purpose")?, "import" | "export")
                        && (replace.is_empty() || is_id(replace)),
                    INVALID,
                )?;
                v
            }
            "revoke" => object(raw, &["pluginKey", "id"])?,
            _ => return Err(INVALID),
        };
        let plugin = field(&v, "pluginKey")?;
        let (directory, resources) = self.resources.ok_or(DENIED)?;
        let binding = resources.binding(plugin).ok_or(DENIED)?;
        let current = ctx.clone().with_current(binding.current.clone());
        current.check_current().map_err(|_| DENIED)?;
        if op == "revoke" || op == "choose" {
            require(ctx.transport.is_empty(), DENIED)?;
            if op == "revoke" {
                resources.revoke(&binding, field(&v, "id")?)?;
                return Ok(CallEffect::default());
            }
            require(
                field(&v, "installationId")? == binding.installation_id
                    && v["revision"].as_i64() == Some(binding.revision),
                DENIED,
            )?;
            require(
                self.capabilities.contains(&"system.resources.select"),
                Error("capability_unavailable"),
            )?;
            let purpose = field(&v, "purpose")?;
            let Some(path) = resources.select(&current, plugin, purpose)? else {
                return Ok(CallEffect::default());
            };
            current.check_current().map_err(|_| DENIED)?;
            return Ok(CallEffect::result(&resources.grant(
                &binding,
                &path,
                purpose == "export",
                field(&v, "replace")?,
            )?));
        }
        let api = directory.bind(
            Some(binding.session),
            Some(Arc::new(|d| {
                d.provider.is_empty()
                    && ["files.", "config.", "data."]
                        .iter()
                        .any(|p| d.operation_id.starts_with(p))
            })),
        );
        let list = api.discover(&current);
        if op == "discover" {
            return Ok(CallEffect::result(&list));
        }
        let fields: BTreeMap<String, Box<serde_json::value::RawValue>> =
            serde_json::from_slice(raw)?;
        let input = fields.get("input").ok_or(INVALID)?;
        let operation = field(&v, "operationId")?;
        let descriptor = list
            .iter()
            .find(|d| d.operation_id == operation)
            .ok_or(DENIED)?;
        let mut result = api.invoke(&current, operation, Some(input));
        result.current = Some(binding.current);
        result.may_write = descriptor.domain_operation_key == "write";
        Ok(result)
    }
    fn backup(&self, ctx: &Context, op: &str, raw: &[u8], path: &Path) -> Result<Value> {
        let dir = path.join("backups");
        let agent = self.agent_request;
        match op {
            "snapshots" | "recover" | "maintenance" => {
                require(
                    agent.is_empty()
                        && !self.external_transport
                        && (ctx.transport.is_empty()
                            || ctx.transport == "http"
                                && self.backend == "docker"
                                && matches!(self.frontend, "browser-desktop" | "browser-mobile")),
                    DENIED,
                )?;
                if op == "maintenance" {
                    let v = object(raw, &["context", "reclaim"])?;
                    require(
                        v["context"] == self.catalog_context && !self.root.offline(),
                        DENIED,
                    )?;
                    return Ok(self
                        .root
                        .maintenance(v["reclaim"].as_bool().ok_or(INVALID)?));
                }
                if op == "recover" {
                    let v = object(raw, &["context", "id", "createdAt"])?;
                    let key = field(&v, "id")?;
                    let created = v["createdAt"].as_i64().ok_or(INVALID)?;
                    require(created > 0 && is_id(key), INVALID)?;
                    require(v["context"] == self.catalog_context, DENIED)?;
                    return Ok(json!({"targetDir":self.root.restore_snapshot(key,created)?}));
                }
                let v = object(raw, &["context"]).map_err(|_| DENIED)?;
                require(v["context"] == self.catalog_context, DENIED)?;
                let (list, last, pin) = self.root.snapshots()?;
                let items = list
                    .iter()
                    .map(|s| {
                        let mut item = json!({"id":s.id,"kind":s.kind,"createdAt":s.created_at});
                        if s.id == pin {
                            item["pinnedForUpdate"] = json!(true)
                        }
                        item
                    })
                    .collect::<Vec<_>>();
                Ok(
                    json!({"formatVersion":2,"snapshotsSupported":true,"offline":self.root.offline(),"lastFailure":last,"items":items}),
                )
            }
            "list" => {
                let mut items = vec![];
                if present(&dir)? {
                    for item in entries(&dir)? {
                        let name = item.file_name().and_then(|n| n.to_str()).ok_or(UNSAFE)?;
                        if (name.ends_with(".zip") || name.ends_with(".tar.gz"))
                            && item.symlink_metadata()?.is_file()
                        {
                            let info = open_file(&item)?.metadata()?;
                            items.push(json!({"name":name,"path":item,"sizeBytes":info.len(),"modTime":info.modified()?.duration_since(UNIX_EPOCH).map_err(|_|BAD)?.as_secs()}))
                        }
                    }
                }
                Ok(json!({"items":items}))
            }
            "create" => {
                let v = if raw.is_empty() || raw == b"null" {
                    json!({})
                } else {
                    object(raw, &["destination", "requestId"])?
                };
                let dest = field(&v, "destination")?;
                let request = field(&v, "requestId")?;
                require(agent.is_empty() || dest.is_empty(), DENIED)?;
                let output = if dest.is_empty() {
                    let key = if !agent.is_empty() {
                        agent.into()
                    } else if request.is_empty() {
                        id()?
                    } else {
                        request.into()
                    };
                    require(is_id(&key), INVALID)?;
                    dir.join(format!("backup-{key}.zip"))
                } else {
                    PathBuf::from(dest)
                };
                let m = self.root.create_backup(&output)?;
                Ok(
                    json!({"backupId":m.backup_id,"dataSpaceId":m.data_space_id,"createdAt":m.created_at,"filesCount":m.files_count,"destination":output}),
                )
            }
            "restore" => {
                let v = object(
                    raw,
                    &["backupName", "requestId", "sourceBackup", "targetDir"],
                )?;
                let name = field(&v, "backupName")?;
                let src = field(&v, "sourceBackup")?;
                let dst = field(&v, "targetDir")?;
                let mut request = field(&v, "requestId")?;
                if !agent.is_empty() {
                    require(src.is_empty() && dst.is_empty(), DENIED)?;
                    request = agent
                }
                let (source, target) = if name.is_empty() {
                    require(
                        !src.is_empty() && !dst.is_empty() && request.is_empty(),
                        INVALID,
                    )?;
                    (PathBuf::from(src), PathBuf::from(dst))
                } else {
                    require(src.is_empty() && dst.is_empty() && is_id(request), INVALID)?;
                    require(leaf(name) && name.ends_with(".zip"), UNSAFE)?;
                    (
                        dir.join(name),
                        path.parent()
                            .ok_or(UNSAFE)?
                            .join(format!("reeflat-restored-{request}")),
                    )
                };
                let m = self.root.prepare_restore(&source, &target)?;
                Ok(json!({"restored":true,"dataSpaceId":m.data_space_id,"targetDir":target}))
            }
            _ => Err(INVALID),
        }
    }
}
