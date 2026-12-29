use super::*;
use crate::workspace::preferences::workbench_state;

pub(super) fn handles(name: &str) -> bool {
    name.starts_with("platform.ui.sidebars.")
        || name.starts_with("platform.ui.mobile.")
        || name.starts_with("platform.search.")
        || name.starts_with("platform.workspaces.")
            && !matches!(
                name.rsplit('.').next(),
                Some("pending" | "outcome" | "forget")
            )
}

impl Host {
    pub(super) fn workbench(&self, ctx: &Context, op: &str, bytes: &[u8]) -> Result<Value> {
        let mut v = if bytes.is_empty() || bytes == b"null" {
            json!({})
        } else {
            argument(bytes)?
        };
        let write = matches!(
            op.rsplit('.').next(),
            Some("preferences" | "select" | "write" | "batch" | "change" | "enable")
        );
        require(!write || !ctx.read_only, DENIED)?;
        let _mutation = write.then(|| self.mutation.lock().unwrap());
        ctx.check_current().map_err(|_| DENIED)?;
        let device = &self.device;
        let lease = ctx
            .view_client
            .as_ref()
            .filter(|_| ctx.browser_desktop)
            .map(|client| digest(format!("{}:{client}", self.device)));
        let selection_device = lease.as_ref().unwrap_or(device);
        let root = &self.root;
        let workspace = string(&v, "workspaceId");
        let panel = string(&v, "panelId");
        if write && op.starts_with("platform.workspaces.") {
            require(v["context"] == self.context, CONFLICT)?;
        }
        match op {
            "platform.workspaces.read" => {
                require(
                    shape(
                        &v,
                        "",
                        "limit cursor orphanCursor restore workspaceId moduleKey viewKey",
                    ) && v.get("restore").is_none_or(|v| v.is_boolean())
                        && v["workspaceId"].as_str().is_none_or(is_id)
                        && v.get("moduleKey").is_some() == v.get("viewKey").is_some()
                        && (v.get("cursor").is_none()
                            || v.get("workspaceId").is_none() && v.get("moduleKey").is_none()),
                    INVALID,
                )?;
                let selection = root.workspace_selection(selection_device, None)?;
                v["reader"] = json!(digest(format!("{}:{selection_device}", self.context)));
                let mut result =
                    root.workbench_page(&v, string(&selection, "activeWorkspaceId"))?;
                require(result["state"] == selection["workbenchState"], CONFLICT)?;
                result["context"] = json!(self.context);
                result["selectionState"] = selection["selectionState"].clone();
                Ok(result)
            }
            "platform.workspaces.panels" => {
                let key = string(&v, "pluginKey");
                let operation = string(&v, "operation");
                require(
                    shape(&v, "pluginKey operation", "cursor")
                        && plugin_key(key)
                        && plugin_key(operation),
                    INVALID,
                )?;

                let binding = self.binding(key).map_err(|_| DENIED)?;
                require(self.external(ctx, &binding, operation), DENIED)?;
                let descriptor = self
                    .api()
                    .discover(ctx)
                    .into_iter()
                    .find(|d| {
                        d.operation_id == format!("{key}/{operation}")
                            && d.provider == key
                            && !d.api_contract_key.is_empty()
                    })
                    .ok_or(UNAVAILABLE)?;
                let schema = argument(descriptor.input_schema.ok_or(INVALID)?.get().as_bytes())?;
                require(schema["properties"].get("panel").is_some(), INVALID)?;
                let (items, next) = {
                    let stores = root.inner.lock().unwrap();
                    stores.check()?;
                    let tx = stores.db[1].unchecked_transaction()?;
                    preferences::panel_directory(&tx)?;
                    let scope = json!([
                        "panel-references",
                        self.context,
                        key,
                        operation,
                        binding.installation,
                        binding.revision,
                        workbench_state(&stores.g, &tx)?
                    ]);
                    let start = root
                        .page_seek(&scope, &v["cursor"])?
                        .map(|(last, _)| last)
                        .unwrap_or_default();
                    let views = encode(
                        &array(&binding.package.manifest, "views")
                            .iter()
                            .map(|view| string(view, "key"))
                            .collect::<Vec<_>>(),
                    )?;
                    let mut q=tx.prepare_cached("SELECT workspace,panel,view FROM panel_directory WHERE module=? AND detached=0 AND panel>? AND view IN (SELECT value FROM json_each(CAST(? AS TEXT))) ORDER BY panel LIMIT 21")?;
                    let mut items=q.query_map(params![key,start,views],|r|Ok(json!({"workspaceId":r.get::<_,String>(0)?,"panelId":r.get::<_,String>(1)?,"viewKey":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                    let next = if items.len() == 21 {
                        items.pop();
                        root.page_ticket(&scope, string(&items[19], "panelId"), false)?
                    } else {
                        Value::Null
                    };
                    (items, next)
                };
                require(
                    binding.current() && self.external(ctx, &binding, operation),
                    DENIED,
                )?;
                Ok(json!({"items":items,"nextCursor":next}))
            }
            "platform.workspaces.select" => {
                require(shape(&v, "context selectionState workspaceId", ""), INVALID)?;
                root.workspace_selection(
                    selection_device,
                    Some((string(&v, "selectionState"), workspace)),
                )
            }
            "platform.workspaces.layout.read" => {
                require(shape(&v, "workspaceId panelId", ""), INVALID)?;
                Ok(json!(root.panel_layout(device, workspace, panel, None)?))
            }
            "platform.workspaces.layout.write" => {
                require(
                    shape(&v, "workspaceId panelId context layoutState layout", ""),
                    INVALID,
                )?;
                let layout = serde_json::from_value(v["layout"].clone()).map_err(|_| INVALID)?;
                Ok(json!(root.panel_layout(
                    device,
                    workspace,
                    panel,
                    Some((string(&v, "layoutState"), &layout))
                )?))
            }
            "platform.workspaces.layout.batch" => {
                require(
                    shape(&v, "workspaceId context updates", "complete"),
                    INVALID,
                )?;
                let updates: Vec<GeometryUpdate> =
                    serde_json::from_value(v["updates"].clone()).map_err(|_| INVALID)?;
                Ok(json!(
                    root.set_geometries(
                        device,
                        workspace,
                        v.get("complete")
                            .map_or(Some(false), Value::as_bool)
                            .ok_or(INVALID)?,
                        &updates
                    )?
                ))
            }
            "platform.workspaces.preferences" => {
                require(
                    bytes.len() <= 4096
                        && shape(&v, "requestId context preferences", "")
                        && service::valid_preferences(&v["preferences"]),
                    INVALID,
                )?;
                self.shared_command(
                    string(&v, "requestId"),
                    "preferences",
                    &v["preferences"],
                    None,
                )
            }
            "platform.workspaces.change" => {
                let fields = v.as_object_mut().ok_or(INVALID)?;
                fields.remove("context");
                let layout_states = fields.remove("layoutStates");
                let request = string(&v, "requestId");
                require(service::valid_change(&v, request), INVALID)?;
                if matches!(
                    string(&v, "action"),
                    "createPanel" | "movePanel" | "reparent"
                ) {
                    require(
                        !ctx.external_agent
                            && ctx.agent_provider.is_none()
                            && ctx.session().is_none()
                            && (ctx.transport.is_empty() || ctx.browser_desktop),
                        CANVAS_REQUIRED,
                    )?;
                    require(!ctx.browser_desktop || layout_states.is_some(), INVALID)?;
                } else {
                    require(layout_states.is_none(), INVALID)?;
                }
                self.shared_command(request, "workspace", &v, layout_states.as_ref())
            }
            "platform.ui.sidebars.read" => {
                require(shape(&v, "", ""), INVALID)?;
                root.sidebar(device, None)
            }
            "platform.ui.sidebars.write" => {
                require(shape(&v, "state key width", ""), INVALID)?;
                root.sidebar(
                    device,
                    Some((
                        string(&v, "state"),
                        string(&v, "key"),
                        v["width"].as_u64().ok_or(INVALID)?,
                    )),
                )
            }
            "platform.ui.mobile.read" | "platform.ui.mobile.write" => {
                self.mobile_navigation(&v, write)
            }
            _ => Err(UNAVAILABLE),
        }
    }

    fn mobile_navigation(&self, v: &Value, write: bool) -> Result<Value> {
        require(
            shape(v, if write { "state value" } else { "" }, ""),
            INVALID,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let scope = format!("device:{}", self.device);
        let tx = stores.db[0].unchecked_transaction()?;
        let mut body:String=tx.query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='mobile-navigation'",[&scope],|r|r.get(0)).optional()?.unwrap_or_default();
        let stamp = |raw: &str| -> Result<String> {
            Ok(digest(canonical(&json!([
                stores.g.core_id,
                self.device,
                "mobile-navigation",
                raw
            ]))?))
        };
        let mut value = if write {
            v["value"].clone()
        } else if body.is_empty() {
            json!({"pinned":[],"slots":6,"selected":null,"shortcut":null})
        } else {
            wire::decode_value(body.as_bytes()).map_err(|_| BAD)?
        };
        if value.get("iconsOnly").is_none() && value.is_object() {
            value["iconsOnly"] = json!(false)
        }
        let mut ids = BTreeSet::new();
        require(
            shape(&value, "pinned selected shortcut slots iconsOnly", "")
                && value["pinned"].is_array()
                && array(&value, "pinned").len() <= 2048
                && array(&value, "pinned")
                    .iter()
                    .all(|p| p.as_str().is_some_and(|s| is_id(s) && ids.insert(s)))
                && value["iconsOnly"].is_boolean()
                && matches!(value["slots"].as_i64(), Some(6 | 7)),
            INVALID,
        )?;
        for key in ["selected", "shortcut"] {
            if !value[key].is_null() {
                let id = value[key].as_str().ok_or(INVALID)?;
                require(is_id(id), INVALID)?;
                ids.insert(id);
            }
        }
        if write {
            require(v["state"] == stamp(&body)?, CONFLICT)?;
            let mut stmt=stores.db[1].prepare("SELECT 1 FROM workspace_panels p JOIN workspaces w USING(workspace_id) JOIN entity_ownerships o ON p.panel_id=o.entity_id WHERE p.panel_id=? AND p.deleted_at IS NULL AND w.deleted_at IS NULL AND o.entity_type_key='workspace-panel' AND o.owner_domain_key='platform' AND o.purged_at IS NULL")?;
            for id in ids {
                require(stmt.exists([id])?, MISSING)?;
            }
            body = canonical(&value)?;
            require(body.len() <= 131072, INVALID)?;
            tx.execute(
                "INSERT OR REPLACE INTO app_settings VALUES(?,'mobile-navigation',?,?)",
                params![scope, body, now()],
            )?;
        }
        let state = stamp(&body)?;
        tx.commit()?;
        if write {
            stores.changed()
        }
        Ok(json!({"value":value,"state":state,"configured":!body.is_empty()}))
    }
}

fn workspace_targets(input: &Value) -> Vec<&str> {
    let workspace = string(input, "workspaceId");
    if input["action"] == "movePanel" {
        return vec![workspace, string(input, "fromWorkspaceId")];
    }
    vec![if workspace.is_empty() { "*" } else { workspace }]
}

fn overlaps_workspace(previous: &Value, next: &Value) -> bool {
    let previous = workspace_targets(previous);
    workspace_targets(next).iter().any(|target| {
        previous
            .iter()
            .any(|prior| prior == target || *prior == "*" || *target == "*")
    })
}

fn check_layout_states(
    stores: &Stores,
    device: &str,
    workspace: &str,
    observed: &Value,
) -> Result<()> {
    let states = observed.as_object().ok_or(INVALID)?;
    require(
        states
            .iter()
            .all(|(panel, state)| is_id(panel) && state.as_str().is_some_and(valid_digest)),
        INVALID,
    )?;
    let mut query = stores.db[1].prepare(&format!("SELECT p.panel_id{PANEL_SCOPE}"))?;
    let mut count = 0;
    for panel in query.query_map([workspace], |row| row.get::<_, String>(0))? {
        let panel = panel?;
        let expected = states.get(&panel).ok_or(CONFLICT)?;
        let current = preferences::layout(&stores.db[0], &stores.g, device, workspace, &panel)?;
        require(
            expected.as_str() == Some(current.layout_state.as_str()),
            CONFLICT,
        )?;
        count += 1;
    }
    require(states.len() == count, CONFLICT)
}

impl Host {
    fn shared_command(
        &self,
        request: &str,
        op: &str,
        input: &Value,
        layout_states: Option<&Value>,
    ) -> Result<Value> {
        require(is_id(request), INVALID)?;
        let body = canonical(input)?;
        require(body.len() <= 32768, INVALID)?;
        let fingerprint = database::fingerprint(&format!("platform/{}", self.device), op, &body)?;
        let binding = matches!(
            string(input, "action"),
            "createPanel" | "movePanel" | "reparent"
        )
        .then(|| self.binding(string(input, "moduleKey")));
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(!stores.offline, DENIED)?;
        let state = &stores.db[1];
        let runtime = &stores.db[3];
        let stamp = now();
        let prior=state.query_row("SELECT owner_domain_key,request_fingerprint,result_json FROM local_command_receipts WHERE device_id=? AND request_id=?",params![self.device,request],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        if let Some((owner, hash, source)) = prior {
            require(owner == "platform" && hash == fingerprint, CONFLICT)?;
            let receipt = recovery::receipt(&source)?;
            if receipt["outcome"] == "rejected" {
                return Err(match string(&receipt, "error") {
                    "invalid_argument" => INVALID,
                    "forbidden" => DENIED,
                    "not_found" => MISSING,
                    "body_too_large" => LARGE,
                    "capability_unavailable" => UNAVAILABLE,
                    _ => CONFLICT,
                });
            }
            return Ok(receipt[op].clone());
        }
        if let Some(hash) = runtime
            .query_row(
                "SELECT request_fingerprint FROM platform_command_intents WHERE request_id=?",
                [request],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            require(hash == fingerprint, CONFLICT)?;
            return Err(UNKNOWN);
        }
        if let Some(states) = layout_states {
            check_layout_states(&stores, &self.device, string(input, "workspaceId"), states)?;
        }
        {
            let mut statement = runtime.prepare(
                "SELECT request_id,input_json,request_fingerprint FROM platform_command_intents WHERE device_key=? AND operation_key=?",
            )?;
            let mut pending = statement.query(params![self.device, op])?;
            while let Some(row) = pending.next()? {
                let input_json: String = row.get(1)?;
                let retained = wire::decode_value(input_json.as_bytes()).map_err(|_| BAD)?;
                if op == "workspace" && !overlaps_workspace(&retained, input) {
                    continue;
                }
                let retained_id: String = row.get(0)?;
                let retained_fingerprint: String = row.get(2)?;
                require(
                    state.prepare("SELECT 1 FROM local_command_receipts WHERE device_id=? AND request_id=? AND owner_domain_key='platform' AND request_fingerprint=?")?
                        .exists(params![self.device, retained_id, retained_fingerprint])?,
                    CONFLICT,
                )?;
            }
        }
        require(
            runtime.query_row("SELECT count(*) FROM platform_command_intents", [], |r| {
                r.get::<_, usize>(0)
            })? < 4096,
            LARGE,
        )?;
        runtime.execute(
            "INSERT INTO platform_command_intents VALUES(?,?,?,?,?,?)",
            params![request, self.device, op, body, fingerprint, stamp],
        )?;
        let mut receipt = json!({"outcome":"confirmed","workspace":null,"preferences":null,"revisions":null,"error":null});
        let record = |db: &Connection, value: &Value| -> Result<()> {
            db.execute(
                "INSERT INTO local_command_receipts VALUES(?,?,'platform',?,?,?)",
                params![self.device, request, fingerprint, canonical(value)?, stamp],
            )?;
            Ok(())
        };
        let tx = state.unchecked_transaction()?;
        local_history::begin(&tx, &stores.g.device_id, request, "platform", input)?;
        let mut changed = Vec::new();
        let result = if op == "preferences" {
            set_preferences(&tx, input, &mut changed)
        } else {
            Self::change_workspace(&tx, &stores, input, &mut changed, binding)
        };
        match &result {
            Ok(value) => {
                receipt[op] = value.clone();
                for row in Stores::workbench_rows(&tx, request, &changed, Some(input))? {
                    local_history::append(
                        &tx,
                        "workbench-values",
                        string(&row, "entityId"),
                        None,
                        &row,
                    )?;
                }
                local_history::finish(&tx)?;
                if changed.iter().any(|(kind, _)| *kind == "workspace") {
                    position::project(&tx)?;
                }
                record(&tx, &receipt)?;
                tx.commit()?;
            }
            Err(error) => {
                tx.rollback()?;
                if matches!(
                    *error,
                    INVALID | DENIED | MISSING | CONFLICT | LARGE | UNAVAILABLE
                ) {
                    receipt["outcome"] = json!("rejected");
                    receipt["error"] = json!(error.0);
                    record(state, &receipt)?;
                }
            }
        }
        stores.changed();
        drop(stores);
        if result.is_ok() {
            self.invalidate("platform")
        }
        result
    }

    fn change_workspace(
        db: &Connection,
        stores: &Stores,
        input: &Value,
        changed: &mut Vec<(&'static str, String)>,
        binding: Option<Result<Arc<Binding>>>,
    ) -> Result<Value> {
        let g = &stores.g;
        let action = string(input, "action");
        let workspace = string(input, "workspaceId");
        let panel = string(input, "panelId");
        let stamp = now();
        if !matches!(action, "create" | "recover" | "discard") {
            require(
                db.prepare("SELECT 1 FROM workspaces WHERE workspace_id=? AND deleted_at IS NULL")?
                    .exists([workspace])?,
                MISSING,
            )?;
        }
        if matches!(action, "createPanel" | "movePanel" | "reparent") {
            require(input["state"] == workbench_state(g, db)?, CONFLICT)?;
        }

        match action {
            "create" => {
                reserve(db, workspace, "workspace")?;
                let position = position::place(db, stores, input)?;
                db.execute(
                    "INSERT INTO workspaces VALUES(?,?,NULL,?,?,?,NULL)",
                    params![workspace, string(input, "name"), position, stamp, stamp],
                )?;
            }
            "rename" => {
                if let Some(observed) = input["observedName"].as_str() {
                    let name: String = db.query_row(
                        "SELECT name FROM workspaces WHERE workspace_id=?",
                        [workspace],
                        |r| r.get(0),
                    )?;
                    if observed != name {
                        require(db.prepare("SELECT 1 FROM workbench_merge_status WHERE entity_kind='workspace' AND entity_id=? AND conflict_count=0")?.exists([workspace])?,CONFLICT)?;
                        changed.push(("workspace", workspace.into()));
                        return Ok(
                            json!({"state":workbench_state(g,db)?,"workspaceId":workspace,"panelId":panel}),
                        );
                    }
                }
                db.execute("UPDATE workspaces SET name=?,updated_at=max(updated_at,?) WHERE workspace_id=?",params![string(input,"name"),stamp,workspace])?;
            }
            "remove" => {
                db.execute("UPDATE workspaces SET deleted_at=max(updated_at,?),updated_at=max(updated_at,?) WHERE workspace_id=?",params![stamp,stamp,workspace])?;
            }
            "reorder" => {
                let position = position::place(db, stores, input)?;
                require(db.execute("UPDATE workspaces SET position=?,updated_at=max(updated_at,?) WHERE workspace_id=? AND deleted_at IS NULL",params![position,stamp,workspace])?==1,CONFLICT)?;
                changed.push(("workspace", workspace.into()));
            }
            "createPanel" | "movePanel" | "reparent" => {
                let module = string(input, "moduleKey");
                let view = string(input, "viewKey");
                let binding = binding.ok_or(DENIED)??;
                require(binding.live(), DENIED)?;
                let manifest = &binding.package.manifest;
                let declaration = array(manifest, "views")
                    .iter()
                    .find(|d| {
                        d["key"] == view && array(d, "hosts").contains(&json!("desktopCanvas"))
                    })
                    .ok_or(DENIED)?;
                let (modules,views):(u64,u64)=db.query_row("SELECT count(*),coalesce(sum(view_key=?),0) FROM workspace_panels WHERE workspace_id=? AND module_key=? AND deleted_at IS NULL",params![view,workspace,module],|r|Ok((r.get(0)?,r.get(1)?)))?;
                require(
                    manifest["maxInstances"]
                        .as_u64()
                        .is_none_or(|n| modules < n)
                        && declaration["maxInstances"]
                            .as_u64()
                            .is_none_or(|n| views < n),
                    CONFLICT,
                )?;
                if action != "createPanel" {
                    let source = input["fromWorkspaceId"].as_str();
                    require(
                        db.execute(
                            "UPDATE workspace_panels SET workspace_id=?1,updated_at=max(updated_at,?2)
                             WHERE panel_id=?3 AND module_key=?4 AND view_key=?5 AND deleted_at IS NULL
                               AND workspace_id IN (
                                   SELECT workspace_id FROM workspaces
                                   WHERE (?6 IS NULL AND deleted_at IS NOT NULL)
                                      OR (workspace_id=?6 AND deleted_at IS NULL)
                               )",
                            params![workspace, stamp, panel, module, view, source],
                        )? == 1,
                        CONFLICT,
                    )?;
                } else {
                    reserve(db, panel, "workspace-panel")?;
                    db.execute(
                        "INSERT INTO workspace_panels VALUES(?,?,?,?,?,?,NULL)",
                        params![panel, workspace, module, view, stamp, stamp],
                    )?;
                }
                changed.push(("workspace-panel", panel.into()));
            }
            "recover" => {
                require(db.execute("UPDATE workspaces SET deleted_at=NULL,updated_at=max(updated_at,?) WHERE workspace_id=? AND deleted_at IS NOT NULL",params![stamp,workspace])?==1,CONFLICT)?;
                changed.push(("workspace", workspace.into()));
            }
            "discard" => {
                require(
                    db.execute(
                        "UPDATE workspace_panels SET updated_at=max(updated_at,?1),deleted_at=max(updated_at,?1)
                         WHERE panel_id=?2 AND deleted_at IS NULL AND workspace_id IN (
                             SELECT workspace_id FROM workspaces WHERE deleted_at IS NOT NULL
                         )",
                        params![stamp, panel],
                    )? == 1,
                    CONFLICT,
                )?;
                changed.push(("workspace-panel", panel.into()));
            }
            "clearPanels" => {
                let members = if input.get("members").is_some() {
                    input["members"].clone()
                } else {
                    let mut query=db.prepare("SELECT panel_id FROM workspace_panels WHERE workspace_id=? AND deleted_at IS NULL ORDER BY panel_id")?;
                    json!(
                        query
                            .query_map([workspace], |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?
                    )
                };
                let clear = json!({"workspaceId":workspace,"members":members,"removed":stamp});
                preferences::clear_panels(db, &clear)?;
                changed.push(("panel-clear", canonical(&clear)?));
            }
            "removePanel" => {
                let mut statement=db.prepare("UPDATE workspace_panels SET deleted_at=max(updated_at,?1),updated_at=max(updated_at,?1) WHERE workspace_id=?2 AND deleted_at IS NULL AND (?3='' OR panel_id=?3) RETURNING panel_id")?;
                for id in statement
                    .query_map(params![stamp, workspace, panel], |r| r.get::<_, String>(0))?
                {
                    changed.push(("workspace-panel", id?));
                }
                require(panel.is_empty() || !changed.is_empty(), MISSING)?;
            }
            _ => return Err(INVALID),
        }
        if matches!(action, "create" | "rename" | "remove") {
            changed.push(("workspace", workspace.into()));
        }
        if !changed.is_empty() {
            db.execute(
                "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform'",
                [],
            )?;
        }
        Ok(json!({"state":workbench_state(g,db)?,"workspaceId":workspace,"panelId":panel}))
    }
}

fn reserve(db: &Connection, key: &str, kind: &str) -> Result<()> {
    require(
        !db.prepare("SELECT 1 FROM entity_ownerships WHERE entity_id=?")?
            .exists([key])?,
        CONFLICT,
    )?;
    database::reserve(db, key, kind)
}

fn set_preferences(
    db: &Connection,
    v: &Value,
    changed: &mut Vec<(&'static str, String)>,
) -> Result<Value> {
    require(!db.prepare("SELECT 1 FROM workbench_merge_status WHERE entity_kind='user-preferences' AND conflict_count>0")?.exists([])?,CONFLICT)?;
    let key = string(v, "id");
    let revision = number(v, "revision");
    let theme = string(v, "globalThemeKey");
    let sidebar = v["workspaceSidebarVisible"] == true;
    let headers = v["panelHeadersVisible"] == true;
    let current=db.query_row("SELECT preference_id,revision,global_theme_key,workspace_sidebar_visible,panel_headers_visible FROM platform_user_preferences WHERE singleton_key='user'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?,r.get::<_,bool>(4)?))).optional()?;
    let stamp = now();
    if let Some((id, n, prior, visible, titles)) = current {
        require(id == key && revision == n, CONFLICT)?;
        if prior == theme && visible == sidebar && titles == headers {
            return Ok(v.clone());
        }
        db.execute("UPDATE platform_user_preferences SET revision=revision+1,global_theme_key=?,workspace_sidebar_visible=?,panel_headers_visible=?,updated_at=max(updated_at,?) WHERE preference_id=?",params![theme,sidebar,headers,stamp,key])?;
    } else {
        require(revision == 0, CONFLICT)?;
        reserve(db, key, "user-preferences")?;
        db.execute(
            "INSERT INTO platform_user_preferences VALUES(1,?,?,NULL,?,'user',?,?,?)",
            params![stamp, stamp, key, theme, sidebar, headers],
        )?;
    }
    changed.push(("user-preferences", key.into()));
    let mut result = v.clone();
    result["revision"] = json!(revision + 1);
    Ok(result)
}
