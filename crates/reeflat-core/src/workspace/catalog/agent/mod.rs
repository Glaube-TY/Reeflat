use super::*;
use serde::de::DeserializeOwned;
mod approval;
mod codec;
mod execution;
mod external;
mod journal;
mod meter;
mod tools;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use conversations::{Conversation, Message};
use drafts::{Attachment, Draft, Reference};
use execution::{Live, Run};
const WINDOW: Error = Error("agent_context_limit");
const PENDING: Error = Error("agent_approval_pending");
fn clip(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(n.min(s.len()))]
}
fn now_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}
mod conversations;
mod drafts;
mod grants;
mod memory;
mod models;
mod references;
mod shelf;
use grants::plugins;
mod protocol;
mod stream;
#[cfg(test)]
mod tests;
mod transport;
use models::*;
const MODEL: Error = Error("agent_model_unavailable");
const LIMIT: usize = 512 * 1024;
type Windows = BTreeMap<String, u32>;
#[derive(Default)]
pub(super) struct Providers {
    catalogs: Mutex<BTreeMap<String, (i64, Windows)>>,
    preferences: Mutex<()>,
    live: Mutex<Live>,
    decisions: Mutex<BTreeSet<String>>,
    admission: Mutex<()>,
    #[cfg(test)]
    fixed_response: Mutex<Option<&'static str>>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Settings {
    enabled: bool,
    model_id: String,
    state: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<Selection>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    context: String,
    state: Option<i64>,
    enabled: Option<bool>,
    model_id: Option<String>,
    selection: Option<Selection>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    id: String,
    revision: i64,
}
fn parse<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| INVALID)
}
struct Store<'a> {
    db: &'a Connection,
    secrets: &'a dyn SecretProtector,
    path: &'a Path,
    scope: String,
}
fn decode<T: DeserializeOwned>(raw: String) -> Result<T> {
    require(raw.len() <= LIMIT, BAD)?;
    let mut record: Value = serde_json::from_str(&raw)?;
    require(record["format"] == 1, BAD)?;
    Ok(serde_json::from_value(record["value"].take())?)
}
impl Store<'_> {
    fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.db.query_row("SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?",params![LIMIT,self.scope,key],|r|r.get::<_,String>(0)).optional()?.map(decode).transpose()
    }
    fn save(&self, key: &str, value: &impl Serialize) -> Result<()> {
        require(
            !key.is_empty() && key.len() <= 180 && !key.contains(['\0', '\n', '\r']),
            INVALID,
        )?;
        let body = serde_json::to_string(&json!({"format":1,"value":value}))?;
        require(body.len() <= LIMIT, INVALID)?;
        self.db.execute("INSERT OR REPLACE INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)",params![self.scope,key,body,now()])?;
        Ok(())
    }
    fn list(&self) -> Result<Vec<Saved>> {
        self.records("model:", -1)
    }
    fn records<T: DeserializeOwned>(&self, prefix: &str, limit: i64) -> Result<Vec<T>> {
        self.before(prefix, &format!("{prefix}\x7f"), limit)
    }
    fn before<T: DeserializeOwned>(
        &self,
        prefix: &str,
        before: &str,
        limit: i64,
    ) -> Result<Vec<T>> {
        let mut query=self.db.prepare("SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN CASE WHEN ?='session:' THEN json_remove(value_json,'$.value.messages','$.value.credentialDigest') ELSE value_json END END FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<? ORDER BY setting_key DESC LIMIT ?")?;
        query
            .query_map(
                params![LIMIT, prefix, self.scope, prefix, before, limit],
                |r| r.get::<_, String>(0),
            )?
            .map(|row| decode(row?))
            .collect()
    }
    fn remove(&self, key: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
            params![self.scope, key],
        )?;
        Ok(())
    }
    fn model(&self, key: &str) -> Result<Saved> {
        require(is_id(key), INVALID)?;
        let saved: Saved = self.read(&format!("model:{key}"))?.ok_or(MISSING)?;
        require(saved.model.id == key, BAD)?;
        Ok(saved)
    }
    fn revision(&self, change: &Revision) -> Result<Saved> {
        let saved = self.model(&change.id)?;
        require(saved.model.revision == change.revision, CONFLICT)?;
        Ok(saved)
    }
    fn settings(&self) -> Result<Settings> {
        Ok(self.read("settings")?.unwrap_or_default())
    }
    fn delete(&self, change: Revision) -> Result<Value> {
        self.revision(&change)?;
        let mut settings = self.settings()?;
        let tx = self.db.unchecked_transaction()?;
        if settings.model_id == change.id {
            settings.model_id.clear();
            settings.selection = None;
            settings.state = settings.state.checked_add(1).ok_or(BAD)?;
            self.save("settings", &settings)?;
        }
        self.remove(&format!("model:{}", change.id))?;
        tx.commit()?;
        Ok(Value::Bool(true))
    }
}
impl Providers {
    fn access<T>(
        &self,
        h: &Host,
        ctx: &Context,
        run: impl FnOnce(&Store<'_>) -> Result<T>,
    ) -> Result<T> {
        ctx.check_current().map_err(|_| DENIED)?;
        let stores = h.root.inner.lock().unwrap();
        stores.check()?;
        require(!h.closed.load(Ordering::Acquire), DENIED)?;
        run(&Store {
            db: &stores.db[0],
            secrets: stores.secrets.as_ref(),
            path: &stores.path,
            scope: format!("agent:{}:{}", stores.g.core_id, h.device),
        })
    }
    fn windows(&self, provider: &Provider) -> Windows {
        self.catalogs
            .lock()
            .unwrap()
            .get(&provider.id)
            .filter(|(rev, _)| *rev == provider.revision)
            .map(|(_, windows)| windows.clone())
            .unwrap_or_default()
    }
    fn settings(&self, h: &Host, ctx: &Context, change: Option<Change>) -> Result<Value> {
        let settings = self.access(h, ctx, |store| {
            let mut current = store.settings()?;
            if let Some(change) = change {
                require(
                    change.context == h.context && change.state == Some(current.state),
                    CONFLICT,
                )?;
                if let Some(enabled) = change.enabled {
                    current.enabled = enabled;
                }
                if let Some(selection) = change.selection {
                    require(
                        change.model_id.is_none() && !selection.model_id.is_empty(),
                        INVALID,
                    )?;
                    let saved = store.model(&selection.provider_id)?;
                    current.model_id = selection.provider_id.clone();
                    current.selection = Some(saved.model.choose(selection)?);
                } else if let Some(provider) = change.model_id {
                    if !provider.is_empty() {
                        store.model(&provider)?;
                    }
                    current.model_id = provider;
                    current.selection = None;
                }
                current.state = current.state.checked_add(1).ok_or(BAD)?;
                store.save("settings", &current)?;
            }
            Ok(current)
        })?;
        let mut result = serde_json::to_value(settings)?;
        result["context"] = json!(h.context);
        result["plugins"] = plugins(h)?;
        Ok(result)
    }
    pub(super) fn invoke(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        op: &str,
        bytes: &[u8],
    ) -> Result<Value> {
        require(ctx.session().is_none(), DENIED)?;
        if op == "external.call" {
            require(bytes.len() <= 65536, INVALID)?;
            return self.external(h, ctx, parse(argument(bytes)?)?);
        }
        let request_budget = if matches!(
            op,
            "draft.attach"
                | "draft.save"
                | "memory.save"
                | "run.start"
                | "context.read"
                | "context.compact"
        ) {
            192 << 10
        } else {
            24000
        };
        require(bytes.len() <= request_budget, INVALID)?;
        let input = argument(bytes)?;
        require(input.is_object(), INVALID)?;
        if op == "sessions.approval"
            || ["run.", "context.", "confirmations."]
                .iter()
                .any(|p| op.starts_with(p))
        {
            let name = format!("platform.agent.{op}");
            let d = h
                .api()
                .discover(ctx)
                .into_iter()
                .find(|d| d.operation_id == name)
                .ok_or(DENIED)?;
            let mut schema: Value =
                serde_json::from_str(d.input_schema.as_ref().ok_or(BAD)?.get())?;
            if schema.get("required").is_none() {
                schema["required"] = json!([])
            }
            let fields = &mut schema["properties"];
            if op == "run.start" {
                fields["regenerate"]["properties"]["position"]
                    .as_object_mut()
                    .ok_or(BAD)?
                    .remove("description");
                fields["resumeRunId"]
                    .as_object_mut()
                    .ok_or(BAD)?
                    .remove("format");
                if input.get("resumeRunId").is_some() {
                    require(is_id(string(&input, "resumeRunId")), INVALID)?
                }
            }
            require(
                OperationSchema::decode(&schema)
                    .map_err(|_| BAD)?
                    .accepts(&input),
                INVALID,
            )?
        }
        let _preferences = (op.starts_with("memory.")
            || matches!(op, "models.save" | "models.delete"))
        .then(|| self.preferences.lock().unwrap());
        match op {
            "external.issue" | "external.revoke" => {
                self.access(h, ctx, |s| s.credential(op, &input))
            }
            "sessions.approval" | "run.start" | "run.events" | "run.cancel" => {
                self.execution(h, ctx, op, input)
            }
            "context.read" | "context.compact" => {
                self.context_usage(h, ctx, input, op == "context.compact")
            }
            _ if op.starts_with("confirmations.") => self.confirmations(h, ctx, op, &input),
            "references.search" => references::search(h, ctx, parse(input)?),
            "sessions.export" => self.export_session(h, ctx, &input),
            "sessions.part" => self.access(h, ctx, |s| s.message_part(&input)),
            "draft.attach" if input.get("ticket").is_some() => self.attach_selection(h, ctx, input),
            _ if op.starts_with("memory.") => self.memory(h, ctx, op, input),
            _ if op.starts_with("sessions.")
                || op.starts_with("groups.")
                || op.starts_with("draft.") =>
            {
                self.access(h, ctx, |store| {
                    let tx = store.db.unchecked_transaction()?;
                    if matches!(op, "sessions.delete" | "sessions.change") {
                        let key = string(&input, "id");
                        require(!self.active(&store.session(key)?.run_id), BUSY)?;
                    }
                    let reply = if op.starts_with("draft.") {
                        store.draft(op, input)?
                    } else if op == "sessions.fork" {
                        store.fork(input, |run_id| self.active(run_id))?
                    } else {
                        store.conversation(op, input)?
                    };
                    tx.commit().map_err(|_| UNKNOWN)?;
                    Ok(reply)
                })
            }
            "settings.read" if input == json!({}) => self.settings(h, ctx, None),
            "settings.write" => self.settings(h, ctx, Some(parse(input)?)),
            "models.list" if input == json!({}) => self.access(h, ctx, |store| {
                Ok(json!(
                    store
                        .list()?
                        .into_iter()
                        .map(|saved| {
                            let windows = self.windows(&saved.model);
                            saved.model.public(&windows)
                        })
                        .collect::<Vec<_>>()
                ))
            }),
            "models.save" => self.access(h, ctx, |store| self.save(store, parse(input)?)),
            "models.delete" => self.access(h, ctx, |store| {
                let change: Revision = parse(input)?;
                let key = change.id.clone();
                let result = store.delete(change)?;
                self.catalogs.lock().unwrap().remove(&key);
                Ok(result)
            }),
            "models.refresh" => {
                let change: Revision = parse(input)?;
                let (mut model, secret) =
                    self.access(h, ctx, |store| store.revision(&change)?.open(store))?;
                let reply = transport::request(h, ctx, &model, &secret, None)?;
                let (options, windows) = model.catalog(reply, &secret)?;
                self.access(h, ctx, |store| {
                    store.revision(&change)?;
                    self.catalogs
                        .lock()
                        .unwrap()
                        .insert(change.id, (change.revision, windows));
                    model.models = options;
                    Ok(json!(model))
                })
            }
            "models.test" => {
                let test: TestSelection = parse(input)?;
                let (model, secret) =
                    self.access(h, ctx, |store| store.model(&test.id)?.open(store))?;
                let selection = model.choose(Selection {
                    provider_id: test.id,
                    model_id: test.model_id,
                    reasoning_effort: test.reasoning_effort,
                })?;
                let request = protocol::probe(&model, &selection);
                transport::request(h, ctx, &model, &secret, Some(request))?;
                Ok(Value::Bool(true))
            }
            _ => Err(INVALID),
        }
    }
}
