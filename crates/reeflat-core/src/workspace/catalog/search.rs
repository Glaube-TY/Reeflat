use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;

fn bounded(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && !value.contains('\0') && value.encode_utf16().count() <= max
}
impl Host {
    pub(super) fn search_preference(
        &self,
        b: &Binding,
        source: &Value,
        expected: Option<&str>,
        change: Option<bool>,
    ) -> Result<Value> {
        let source_key = string(source, "key");
        require(plugin_key(source_key) && b.current(), DENIED)?;
        let scope = format!("device:{}", self.device);
        let key = format!(
            "search-source:{}",
            digest(format!("{}:{source_key}", b.installation))
        );
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let tx = stores.db[0].unchecked_transaction()?;
        let mut body: String = tx
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![scope, key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let state = |body: &str| {
            digest(format!(
                "{}:{}:{}:{}",
                stores.g.core_id, b.installation, key, body
            ))
        };
        require(expected.is_none_or(|s| state(&body) == s), DENIED)?;
        let default = b.builtin && b.key() == source_key && matches!(source_key, "notes" | "tasks");
        let mut enabled = default;
        if !body.is_empty() {
            require(body.len() <= 512, BAD)?;
            let prior: Value = serde_json::from_str(&body)?;
            require(is_id(string(&prior, "generation")), BAD)?;
            enabled = prior["enabled"].as_bool().ok_or(BAD)?;
        }
        let update = change.is_some_and(|value| value != enabled);
        if update {
            require(expected.is_some() && b.live(), DENIED)?;
            enabled = !enabled;
            body = canonical(&json!({"generation":id()?,"enabled":enabled}))?;
            tx.execute(
                "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
                params![scope, key, body, now()],
            )?;
        }
        let mut result = source.clone();
        result["state"] = json!(state(&body));
        result["enabled"] = json!(enabled);
        result["defaultEnabled"] = json!(default);
        tx.commit()?;
        if update {
            stores.changed()
        }
        Ok(result)
    }

    pub(super) fn search(self: &Arc<Self>, ctx: &Context, op: &str, bytes: &[u8]) -> Result<Value> {
        let client = if ctx.browser_session {
            ctx.view_client
                .as_deref()
                .filter(|id| is_id(id))
                .ok_or(DENIED)?
        } else {
            self.context()
        };
        require(
            !ctx.browser_desktop
                && ctx.session().is_none()
                && (ctx.browser_session
                    || matches!(self.options.frontend.as_str(), "mobile" | "android")),
            DENIED,
        )?;
        require(bytes.len() <= 16384, INVALID)?;
        let v = argument(bytes)?;
        let plugin = string(&v, "pluginKey");
        let key = string(&v, "sourceKey");
        let state = string(&v, "state");
        require(
            plugin_key(plugin) && plugin_key(key) && valid_digest(state),
            INVALID,
        )?;
        let b = self.binding(plugin).map_err(|_| DENIED)?;
        let m = &b.package.manifest;
        let source = array(m, "searchSources")
            .iter()
            .find(|s| s["key"] == key)
            .ok_or(DENIED)?;
        let entity = array(m, "entitySources")
            .iter()
            .find(|s| s["key"] == source["entitySourceKey"])
            .ok_or(DENIED)?;
        let open = &entity["open"];
        let read = string(source, "readOperation");
        let operation = b.package.operations.get(read).ok_or(DENIED)?;
        let target = b
            .package
            .operations
            .get(string(open, "operationKey"))
            .ok_or(DENIED)?;
        let view = array(m, "views")
            .iter()
            .find(|item| {
                item["key"] == open["viewKey"]
                    && array(item, "hosts").contains(&json!("mobilePage"))
            })
            .ok_or(DENIED)?;
        require(
            operation.descriptor.domain_operation_key == "read"
                && operation.collection.is_none()
                && (!target.descriptor.api_contract_key.is_empty()
                    || array(view, "operations").contains(&open["operationKey"]))
                && [m, source, view].iter().all(|item| {
                    self.environment(EnvironmentSupport::decode(&item["environments"]).as_ref())
                }),
            DENIED,
        )?;
        let current = || ctx.check_current().map_err(|_| DENIED);
        current()?;
        if op == "platform.search.enable" {
            require(!ctx.read_only, DENIED)?;
            require(shape(&v, "pluginKey sourceKey state enabled", ""), INVALID)?;
            let _guard = self.mutation.lock().unwrap();
            return self.search_preference(
                &b,
                source,
                Some(state),
                Some(v["enabled"].as_bool().ok_or(INVALID)?),
            );
        }
        let resolve = op == "platform.search.resolve";
        let query = string(&v, "query").trim();
        let locale = v
            .get("locale")
            .map_or(Some("zh"), Value::as_str)
            .ok_or(INVALID)?;
        require(
            bounded(query, 256) && matches!(locale, "zh" | "en"),
            INVALID,
        )?;
        let limit = if resolve {
            require(
                shape(
                    &v,
                    "pluginKey sourceKey state query entityId version",
                    "locale",
                ) && is_id(string(&v, "entityId"))
                    && bounded(string(&v, "version"), 256),
                INVALID,
            )?;
            1
        } else {
            require(
                shape(&v, "pluginKey sourceKey state query limit", "locale cursor")
                    && (1..=20).contains(&number(&v, "limit")),
                INVALID,
            )?;
            number(&v, "limit").min(5)
        };
        let message =
            |cursor: &str| format!("{client}\0{state}\0{query}\0{locale}\0{limit}\0{cursor}");
        let mut input = json!({"query":query,"locale":locale,"limit":limit});
        if resolve {
            input["entityId"] = v["entityId"].clone();
        }
        if let Some(cursor) = v.get("cursor") {
            let cursor = cursor.as_str().ok_or(INVALID)?;
            if !cursor.is_empty() {
                let (signature, raw) = cursor.split_once('.').ok_or(CONFLICT)?;
                require(!raw.is_empty() && raw.len() <= 4096, CONFLICT)?;
                hmac::verify(
                    &self.search_key,
                    message(raw).as_bytes(),
                    &URL_SAFE_NO_PAD.decode(signature).map_err(|_| CONFLICT)?,
                )
                .map_err(|_| CONFLICT)?;
                input["cursor"] = json!(raw);
            }
        }
        let binding = &entity["binding"];
        let scoped = ctx
            .clone()
            .with_search_query(string(binding, "kind"), string(binding, "typeKey"));
        let enabled = || -> Result<()> {
            current()?;
            require(
                self.search_preference(&b, source, Some(state), None)?["enabled"] == true,
                DENIED,
            )
        };
        enabled()?;
        let mut result = unpack(self.operation(&scoped, &b, read, Some(&raw(&input)?))?)?;
        enabled()?;
        let items = result["items"].as_array().ok_or(UNAVAILABLE)?;
        require(
            shape(&result, "items", "nextCursor preparing")
                && items.len() <= limit as usize
                && result.get("preparing").is_none_or(Value::is_boolean),
            UNAVAILABLE,
        )?;
        let session = self
            .root
            .record_session(plugin, &b.installation, true, false, b.as_ref())?;
        let mut seen = BTreeMap::new();
        let mut unique = Vec::new();
        for item in items {
            current()?;
            let id = string(item, "id");
            let version = string(item, "version");
            require(
                shape(item, "id title field version", "snippet")
                    && is_id(id)
                    && bounded(version, 256)
                    && bounded(string(item, "title"), 1024)
                    && item.get("snippet").is_none_or(|s| {
                        s.as_str().is_some_and(|s| s.is_empty() || bounded(s, 512))
                    })
                    && array(source, "fields").contains(&item["field"]),
                UNAVAILABLE,
            )?;
            if let Some(prior) = seen.insert(id, version) {
                require(prior == version, CONFLICT)?;
                continue;
            }
            if binding["kind"] == "files" {
                let file =
                    session.execute("files.index.summaries", &encode(&json!({"fileIds":[id]}))?)?;
                let row = &file[0];
                require(
                    array(binding, "extensions").contains(&row["fileExtension"])
                        && row["versionId"] == version
                        && row["deleted"] != true,
                    CONFLICT,
                )?;
            } else {
                let row = session.execute(
                    "data.get",
                    &encode(
                        &json!({"entityId":id,"typeKey":binding["typeKey"],"includeDeleted":true}),
                    )?,
                )?;
                require(
                    row["deletedAt"].is_null()
                        && row["deleted"] != true
                        && row["revision"]
                            .as_i64()
                            .is_some_and(|n| n.to_string() == version),
                    CONFLICT,
                )?;
            }
            unique.push(item.clone());
        }
        enabled()?;
        if resolve {
            require(
                seen.get(string(&v, "entityId")) == Some(&string(&v, "version")),
                CONFLICT,
            )?;
            return Ok(
                json!({"moduleKey":plugin,"viewKey":open["viewKey"],"focus":open["focus"]==true,"detail":{"operationKey":open["operationKey"],"entityId":v["entityId"]}}),
            );
        }
        result["items"] = json!(unique);
        if let Some(next) = result.get("nextCursor") {
            let cursor = next.as_str().ok_or(UNAVAILABLE)?;
            require(cursor.len() <= 4096 && !cursor.contains('\0'), UNAVAILABLE)?;
            if !cursor.is_empty() {
                let tag = hmac::sign(&self.search_key, message(cursor).as_bytes());
                result["nextCursor"] =
                    json!(format!("{}.{cursor}", URL_SAFE_NO_PAD.encode(tag.as_ref())));
            }
        }
        Ok(result)
    }
}
