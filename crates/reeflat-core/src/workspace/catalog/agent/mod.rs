use super::*;
use serde::de::DeserializeOwned;
mod grants;
mod models;
use grants::plugins;
mod protocol;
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
        let body = serde_json::to_string(&json!({"format":1,"value":value}))?;
        require(body.len() <= LIMIT, INVALID)?;
        self.db.execute("INSERT OR REPLACE INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)",params![self.scope,key,body,now()])?;
        Ok(())
    }
    fn list(&self) -> Result<Vec<Saved>> {
        let mut query=self.db.prepare("SELECT CASE WHEN length(CAST(value_json AS BLOB))<=? THEN value_json END FROM app_settings WHERE scope=? AND setting_key>='model:' AND setting_key<'model;' ORDER BY setting_key DESC LIMIT 16")?;
        query
            .query_map(params![LIMIT, self.scope], |r| r.get::<_, String>(0))?
            .map(|row| decode(row?))
            .collect()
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
        tx.execute(
            "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
            params![self.scope, format!("model:{}", change.id)],
        )?;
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
    pub(super) fn invoke(&self, h: &Host, ctx: &Context, op: &str, bytes: &[u8]) -> Result<Value> {
        require(ctx.session().is_none(), DENIED)?;
        require(bytes.len() <= 24000, INVALID)?;
        let input = argument(bytes)?;
        require(input.is_object(), INVALID)?;
        match op {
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
