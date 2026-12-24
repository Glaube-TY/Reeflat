use super::*;
#[test]
fn parent_and_child_arrival_preserves_content_and_path() -> Result<()> {
    for delete_first in [true, false] {
        for edit in [true, false] {
            let (_dir, _proof, root) = tests::create()?;
            let workspace = root.read_workbench()?["workspaces"][0]["id"]
                .as_str()
                .unwrap()
                .to_owned();
            let panel = id()?;
            {
                let stores = root.inner.lock().unwrap();
                let db = &stores.db[1];
                let insert = || -> Result<()> {
                    database::reserve(db, &panel, "workspace-panel")?;
                    db.execute(
                        "INSERT INTO workspace_panels VALUES(?,?,'notes','main',1,1,NULL)",
                        params![panel, workspace],
                    )?;
                    Ok(())
                };
                let remove = || {
                    db.execute(
                        "UPDATE workspaces SET deleted_at=updated_at WHERE workspace_id=?",
                        [&workspace],
                    )
                };
                if edit {
                    insert()?;
                }
                if delete_first {
                    remove()?;
                }
                if edit {
                    db.execute(
                        "UPDATE workspace_panels SET updated_at=2 WHERE panel_id=?",
                        [&panel],
                    )?;
                } else {
                    insert()?;
                }
                if !delete_first {
                    remove()?;
                }
            }
            let view = root.read_workbench()?;
            let protected = view["displaced"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["panelId"] == panel)
                .expect("retained child");
            assert_eq!(protected["workspaceId"], workspace);
            assert_eq!(protected["moduleKey"], "notes");
            assert!(protected["parentName"].is_string());
            assert!(
                !view["panels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["panelId"] == panel)
            );
            println!("parent removed first={delete_first}, child edit={edit}, path retained");
        }
    }
    Ok(())
}
#[test]
fn observed_clear_preserves_new_members() -> Result<()> {
    for count in [127, 128, 129, 257] {
        let (_dir, _proof, root) = tests::create()?;
        let stores = root.inner.lock().unwrap();
        let db = stores.db[1].unchecked_transaction()?;
        let workspace: String =
            db.query_row("SELECT workspace_id FROM workspaces LIMIT 1", [], |r| {
                r.get(0)
            })?;
        let mut ids = vec![];
        for _ in 0..=count {
            let panel = id()?;
            database::reserve(&db, &panel, "workspace-panel")?;
            db.execute(
                "INSERT INTO workspace_panels VALUES(?,?,'sample','main',1,1,NULL)",
                params![panel, workspace],
            )?;
            ids.push(panel);
        }
        let new = ids.pop().ok_or(BAD)?;
        let clear = json!({"workspaceId":workspace,"removed":2,"members":ids});
        clear_panels(&db, &clear)?;
        clear_panels(&db, &clear)?;
        assert_eq!(db.query_row("SELECT panel_id FROM workspace_panels WHERE module_key='sample' AND deleted_at IS NULL",[],|r|r.get::<_,String>(0))?,new);
        assert_eq!(
            db.query_row("SELECT count(*) FROM panel_removals", [], |r| r
                .get::<_, usize>(0))?,
            count
        );
    }
    Ok(())
}
pub(super) fn clear_panels(db: &Connection, clear: &Value) -> Result<()> {
    let workspace = clear["workspaceId"].as_str().ok_or(INVALID)?;
    let members = clear["members"].as_array().ok_or(INVALID)?;
    let stamp = clear["removed"].as_i64().ok_or(INVALID)?;
    require(
        is_id(workspace) && members.len() <= 2048 && (0..=253402300799).contains(&stamp),
        INVALID,
    )?;
    for member in members {
        let id = member.as_str().filter(|id| is_id(id)).ok_or(INVALID)?;
        db.execute("INSERT INTO panel_removals VALUES(?,?,?) ON CONFLICT(workspace_id,panel_id) DO UPDATE SET removed_at=max(removed_at,excluded.removed_at)",params![workspace,id,stamp])?;
        db.execute("UPDATE workspace_panels SET deleted_at=max(updated_at,?1),updated_at=max(updated_at,?1) WHERE workspace_id=?2 AND panel_id=?3",params![stamp,workspace,id])?;
    }
    Ok(())
}
use service::device_key;
pub(super) const PANEL_SCOPE: &str = " FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id JOIN entity_ownerships o ON o.entity_id=p.panel_id WHERE p.workspace_id=? AND p.deleted_at IS NULL AND w.deleted_at IS NULL AND o.data_class='platform' AND o.owner_domain_key='platform' AND o.entity_type_key='workspace-panel' AND o.container_entity_id IS NULL AND o.purged_at IS NULL";
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PanelLayout {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub z_index: i64,
    pub locked: bool,
    pub view_config_json: String,
}
impl PanelLayout {
    fn valid(&self) -> bool {
        self.x >= 0.
            && self.y >= 0.
            && self.width >= 0.12
            && self.height >= 0.12
            && self.x + self.width <= 1.
            && self.y + self.height <= 1.
            && (-wire::SAFE..=wire::SAFE).contains(&self.z_index)
            && self.view_config_json.len() <= 32768
            && wire::decode_value(self.view_config_json.as_bytes()).is_ok_and(|v| v.is_object())
    }
}
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSnapshot {
    pub workspace_id: String,
    pub panel_id: String,
    pub layout: Option<PanelLayout>,
    pub layout_state: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeometryUpdate {
    pub panel_id: String,
    pub layout_state: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub initial_z_index: i64,
}
fn layout(
    db: &Connection,
    g: &Generation,
    device: &str,
    workspace: &str,
    panel: &str,
) -> Result<LayoutSnapshot> {
    let row=db.query_row("SELECT x,y,width,height,z_index,locked,view_config_json,updated_at FROM device_workspace_layouts WHERE device_id=? AND workspace_id=? AND panel_id=?",params![device,workspace,panel],|r|Ok((PanelLayout{x:r.get(0)?,y:r.get(1)?,width:r.get(2)?,height:r.get(3)?,z_index:r.get(4)?,locked:r.get(5)?,view_config_json:r.get(6)?},r.get::<_,i64>(7)?,r.get::<_,i64>(5)?))).optional()?;
    let original = if let Some((v, stamp, locked)) = &row {
        require(
            v.valid() && (-253402300799..=253402300799).contains(stamp) && matches!(locked, 0 | 1),
            BAD,
        )?;
        json!({"device_id":device,"workspace_id":workspace,"panel_id":panel,"x":v.x,"y":v.y,"width":v.width,"height":v.height,"z_index":v.z_index,"locked":locked,"view_config_json":v.view_config_json,"updated_at":stamp})
    } else {
        Value::Null
    };
    let layout_state = digest(encode(&json!([
        g.core_id, g.state_id, device, workspace, panel, original
    ]))?);
    Ok(LayoutSnapshot {
        workspace_id: workspace.into(),
        panel_id: panel.into(),
        layout: row.map(|r| r.0),
        layout_state,
    })
}
pub(super) fn validate_layouts(db: &Connection, g: &Generation) -> Result<()> {
    for row in database::rows(
        db,
        "SELECT device_id,workspace_id,panel_id FROM device_workspace_layouts",
    )? {
        let device = row["device_id"].as_str().ok_or(BAD)?;
        let w = row["workspace_id"].as_str().ok_or(BAD)?;
        let p = row["panel_id"].as_str().ok_or(BAD)?;
        require(device_key(device) && is_id(w) && is_id(p), BAD)?;
        layout(db, g, device, w, p)?;
    }
    Ok(())
}
fn checked_device(db: &Connection, device: &str) -> Result<()> {
    require(
        !db.prepare("SELECT 1 FROM devices WHERE device_id=? AND revoked_at IS NOT NULL")?
            .exists([device])?,
        DENIED,
    )
}
fn store(
    db: &Connection,
    g: &Generation,
    device: &str,
    old: LayoutSnapshot,
    next: &PanelLayout,
) -> Result<LayoutSnapshot> {
    require(next.valid(), INVALID)?;
    if old.layout.as_ref() == Some(next) {
        return Ok(old);
    }
    let stamp = now();
    ensure_device(db, device, stamp)?;
    db.execute("INSERT INTO device_workspace_layouts VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(device_id,workspace_id,panel_id) DO UPDATE SET x=excluded.x,y=excluded.y,width=excluded.width,height=excluded.height,z_index=excluded.z_index,locked=excluded.locked,view_config_json=excluded.view_config_json,updated_at=max(updated_at,excluded.updated_at)",params![device,old.workspace_id,old.panel_id,next.x,next.y,next.width,next.height,next.z_index,next.locked,next.view_config_json,stamp])?;
    layout(db, g, device, &old.workspace_id, &old.panel_id)
}
pub(super) fn ensure_device(db: &Connection, device: &str, stamp: i64) -> Result<()> {
    db.execute("INSERT INTO devices VALUES(?,?,?,'isolated','{}',?,?,NULL,NULL) ON CONFLICT(device_id) DO NOTHING",params![device,format!("pending:{device}"),device,stamp,stamp])?;
    Ok(())
}
fn valid_sidebar(key: &str, width: u64) -> bool {
    key.rsplit_once('-').is_some_and(|(name, suffix)| {
        matches!(suffix, "sidebar" | "nav")
            && (1..=41).contains(&name.len())
            && name.as_bytes()[0].is_ascii_lowercase()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) && (48..=960).contains(&width)
}
impl Root {
    pub fn check_panel_capacity(
        &self,
        workspace: &str,
        module: &str,
        view: &str,
        max_module: Option<u64>,
        max_view: Option<u64>,
    ) -> Result<()> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let (modules,views):(u64,u64)=stores.db[1].query_row("SELECT count(*),coalesce(sum(view_key=?),0) FROM workspace_panels WHERE workspace_id=? AND module_key=? AND deleted_at IS NULL",params![view,workspace,module],|r|Ok((r.get(0)?,r.get(1)?)))?;
        require(
            max_module.is_none_or(|n| modules < n) && max_view.is_none_or(|n| views < n),
            CONFLICT,
        )
    }
    pub fn panel_layout(
        &self,
        device: &str,
        workspace: &str,
        panel: &str,
        change: Option<(&str, &PanelLayout)>,
    ) -> Result<LayoutSnapshot> {
        require(
            device_key(device) && is_id(workspace) && is_id(panel),
            INVALID,
        )?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        require(
            stores.db[1]
                .prepare(&format!("SELECT 1{PANEL_SCOPE} AND p.panel_id=?"))?
                .exists(params![workspace, panel])?,
            Error("not_found"),
        )?;
        let tx = stores.db[0].unchecked_transaction()?;
        checked_device(&tx, device)?;
        let old = layout(&tx, &stores.g, device, workspace, panel)?;
        let Some((state, next)) = change else {
            return Ok(old);
        };
        require(valid_digest(state) && next.valid(), INVALID)?;
        require(old.layout_state == state, CONFLICT)?;
        let updated = store(&tx, &stores.g, device, old, next)?;
        tx.commit()?;
        if updated.layout_state != state {
            stores.changed()
        }
        Ok(updated)
    }
    pub fn set_geometries(
        &self,
        device: &str,
        workspace: &str,
        complete: bool,
        updates: &[GeometryUpdate],
    ) -> Result<BTreeMap<String, String>> {
        require(
            device_key(device) && is_id(workspace) && (1..=2048).contains(&updates.len()),
            INVALID,
        )?;
        let mut ids = BTreeSet::new();
        for item in updates {
            require(
                is_id(&item.panel_id)
                    && valid_digest(&item.layout_state)
                    && ids.insert(item.panel_id.clone()),
                INVALID,
            )?
        }
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let active = stores.db[1]
            .prepare(&format!("SELECT p.panel_id{PANEL_SCOPE}"))?
            .query_map([workspace], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        require(
            ids.is_subset(&active) && (!complete || active == ids),
            CONFLICT,
        )?;
        let tx = stores.db[0].unchecked_transaction()?;
        checked_device(&tx, device)?;
        let mut states = BTreeMap::new();
        let mut changed = false;
        for item in updates {
            let old = layout(&tx, &stores.g, device, workspace, &item.panel_id)?;
            require(
                old.layout_state == item.layout_state
                    && old.layout.as_ref().is_none_or(|l| !l.locked),
                CONFLICT,
            )?;
            let next = PanelLayout {
                x: item.x,
                y: item.y,
                width: item.width,
                height: item.height,
                z_index: old
                    .layout
                    .as_ref()
                    .map_or(item.initial_z_index, |l| l.z_index),
                locked: false,
                view_config_json: old
                    .layout
                    .as_ref()
                    .map_or_else(|| "{}".into(), |l| l.view_config_json.clone()),
            };
            let updated = store(&tx, &stores.g, device, old, &next)?;
            changed |= updated.layout_state != item.layout_state;
            states.insert(item.panel_id.clone(), updated.layout_state);
        }
        tx.commit()?;
        if changed {
            stores.changed()
        }
        Ok(states)
    }
    pub fn sidebar(&self, device: &str, change: Option<(&str, &str, u64)>) -> Result<Value> {
        require(device_key(device), INVALID)?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let scope = format!("device:{device}");
        let mut body:String=stores.db[0].query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='sidebar-widths'",[&scope],|r|r.get(0)).optional()?.unwrap_or_default();
        let mut widths: BTreeMap<String, u64> = if body.is_empty() {
            BTreeMap::new()
        } else {
            wire::decode(body.as_bytes()).map_err(|_| BAD)?
        };
        require(
            body.len() <= 4096
                && widths.len() <= 16
                && widths.iter().all(|(k, w)| valid_sidebar(k, *w)),
            BAD,
        )?;
        let state = |body: &str| {
            digest(canonical(&json!([stores.g.core_id, device, "sidebar-widths", body])).unwrap())
        };
        if let Some((expected, k, width)) = change {
            require(valid_digest(expected) && valid_sidebar(k, width), INVALID)?;
            require(expected == state(&body), CONFLICT)?;
            if widths.insert(k.into(), width) != Some(width) {
                require(widths.len() <= 16, INVALID)?;
                body = serde_json::to_string(&widths)?;
                let updated = state(&body);
                stores.db[0].execute(
                    "INSERT OR REPLACE INTO app_settings VALUES(?,'sidebar-widths',?,?)",
                    params![scope, body, now()],
                )?;
                stores.changed();
                return Ok(json!({"widths":widths,"state":updated}));
            }
        }
        Ok(json!({"widths":widths,"state":state(&body)}))
    }
}
pub enum PanelMount<'a> {
    Desktop { workspace: &'a str, panel: &'a str },
    Mobile { card: &'a str },
}
impl Services<'_> {
    pub fn panel_preferences(
        &self,
        ctx: &reeflat_contract::broker::Context,
        plugin: &str,
        view: &str,
        mount: PanelMount<'_>,
        change: Option<(&str, &[u8])>,
    ) -> Result<Value> {
        let binding = self
            .resources
            .and_then(|(_, r)| r.binding(plugin))
            .ok_or(DENIED)?;
        let current = ctx.clone().with_current(binding.current);
        current.check_current().map_err(|_| DENIED)?;
        let installation = binding.installation_id;
        require(
            is_id(&installation)
                && reeflat_contract::schema::plugin_key(view)
                && device_key(self.device),
            DENIED,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let (key, instance) = match mount {
            PanelMount::Desktop { workspace, panel } => {
                require(is_id(workspace)&&is_id(panel)&&stores.db[1].prepare(&format!("SELECT 1{PANEL_SCOPE} AND p.panel_id=? AND p.module_key=? AND p.view_key=?"))?.exists(params![workspace,panel,plugin,view])?,DENIED)?;
                (format!("panel:{installation}:{panel}:{view}"), panel.into())
            }
            PanelMount::Mobile { card } => {
                require(card.is_empty() || is_id(card), DENIED)?;
                let mount = if card.is_empty() {
                    "mobilePrimary"
                } else {
                    "mobileBento"
                };
                let key = format!("{mount}:{installation}:{view}:{card}");
                (key.clone(), key)
            }
        };
        let scope = format!("device:{}", self.device);
        let tx = stores.db[0].unchecked_transaction()?;
        let body: String = tx
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![scope, key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let mut value = if body.is_empty() {
            json!({})
        } else {
            wire::decode_value(body.as_bytes()).map_err(|_| BAD)?
        };
        require(
            body.len() <= 4096
                && value.is_object()
                && (body.is_empty() || canonical(&value)? == body),
            BAD,
        )?;
        let state = |body: &str| -> Result<String> {
            Ok(digest(canonical(&json!([
                stores.g.core_id,
                installation,
                self.device,
                instance,
                view,
                body
            ]))?))
        };
        let mut stamp = state(&body)?;
        if let Some((expected, raw)) = change {
            require(
                !ctx.read_only && valid_digest(expected) && raw.len() <= 4096,
                DENIED,
            )?;
            require(expected == stamp, CONFLICT)?;
            value = wire::decode_value(raw).map_err(|_| BAD)?;
            require(value.is_object(), BAD)?;
            let next = canonical(&value)?;
            require(next.len() <= 4096, Error("body_too_large"))?;
            if next != body {
                stamp = state(&next)?;
                tx.execute(
                    "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
                    params![scope, key, next, now()],
                )?;
                current.check_current().map_err(|_| DENIED)?;
                tx.commit()?;
                stores.changed()
            }
        }
        Ok(json!({"value":value,"state":stamp}))
    }
}
pub(super) fn workbench_state(g: &Generation, state: &Connection) -> Result<String> {
    let (epoch, revision): (String, i64) = state.query_row(
        "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key='platform'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    require(is_id(&epoch) && (0..=wire::SAFE).contains(&revision), BAD)?;
    Ok(digest(canonical(&json!([
        g.core_id, g.state_id, epoch, revision
    ]))?))
}
impl Root {
    pub fn read_workbench(&self) -> Result<Value> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let tx = stores.db[1].unchecked_transaction()?;
        let prefs=tx.query_row("SELECT preference_id,revision,global_theme_key,workspace_sidebar_visible,panel_headers_visible FROM platform_user_preferences WHERE singleton_key='user'",[],|r|Ok(json!({"id":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)?,"globalThemeKey":r.get::<_,String>(2)?,"workspaceSidebarVisible":r.get::<_,bool>(3)?,"panelHeadersVisible":r.get::<_,bool>(4)?}))).optional()?;
        if let Some(v) = &prefs {
            require(service::valid_preferences(v) && v["revision"] != 0, BAD)?
        }
        let preferences=prefs.unwrap_or_else(||json!({"id":null,"revision":0,"globalThemeKey":"reeflat-default","workspaceSidebarVisible":true,"panelHeadersVisible":true}));
        let conflicts=tx.prepare("SELECT type,entity_id FROM sync_entity_clock WHERE domain='platform' AND type IN ('workspace','workspace-panel','user-preferences') AND length(conflicts)>4")?.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
        let mut workspaces = database::rows(
            &tx,
            "SELECT workspace_id AS id,name FROM workspaces WHERE deleted_at IS NULL ORDER BY position,workspace_id LIMIT 129",
        )?;
        let mut panels = database::rows(
            &tx,
            "SELECT p.workspace_id AS workspaceId,p.panel_id AS panelId,p.module_key AS moduleKey,p.view_key AS viewKey FROM workspace_panels p JOIN workspaces w ON w.workspace_id=p.workspace_id WHERE p.deleted_at IS NULL AND w.deleted_at IS NULL ORDER BY p.created_at,p.panel_id LIMIT 2049",
        )?;
        require(
            workspaces.len() <= 128 && panels.len() <= 2048,
            Error("body_too_large"),
        )?;
        for w in &mut workspaces {
            if let Some(rank)=tx.query_row("SELECT (SELECT count(*) FROM workspaces w WHERE w.deleted_at IS NULL AND w.workspace_id<>m.workspace_id AND w.position<m.position) FROM workspace_moves m WHERE workspace_id=? ORDER BY logical_seq DESC,writer_gen DESC,op_id DESC LIMIT 1 OFFSET 1",[w["id"].as_str().ok_or(BAD)?],|row|row.get::<_,usize>(0)).optional()?{
                w["previousIndex"]=json!(rank);
            }
            if conflicts.contains(&("workspace".into(), w["id"].as_str().ok_or(BAD)?.into())) {
                w["conflicted"] = json!(true)
            }
        }
        for p in &mut panels {
            if conflicts.contains(&(
                "workspace-panel".into(),
                p["panelId"].as_str().ok_or(BAD)?.into(),
            )) {
                p["conflicted"] = json!(true)
            }
        }
        let displaced = database::rows(
            &tx,
            "SELECT p.workspace_id AS workspaceId,w.name AS parentName,p.panel_id AS panelId,p.module_key AS moduleKey,p.view_key AS viewKey FROM workspace_panels p JOIN workspaces w USING(workspace_id) WHERE p.deleted_at IS NULL AND w.deleted_at IS NOT NULL ORDER BY p.panel_id",
        )?;
        let mut result = json!({"listGeneration":stores.g.space_id,"displaced":displaced,"preferences":preferences,"state":workbench_state(&stores.g,&tx)?,"workspaces":workspaces,"panels":panels});
        if !conflicts.is_empty() {
            result["conflictCount"] = json!(conflicts.len())
        }
        if conflicts.iter().any(|(kind, _)| kind == "user-preferences") {
            result["preferencesConflicted"] = json!(true)
        }
        tx.commit()?;
        Ok(result)
    }
    pub fn workspace_selection(&self, device: &str, change: Option<(&str, &str)>) -> Result<Value> {
        require(device_key(device), INVALID)?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let scope = format!("device:{device}");
        let mut body:Option<String>=stores.db[0].query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='activeWorkspaceId'",[&scope],|r|r.get(0)).optional()?;
        let mut active = body
            .as_ref()
            .map(|v| serde_json::from_str::<String>(v))
            .transpose()?;
        require(active.as_deref().is_none_or(is_id), BAD)?;
        let core = stores.g.core_id.clone();
        let stamp = |raw: &Option<String>| -> Result<String> {
            Ok(digest(canonical(&json!([core, device, raw]))?))
        };
        let state = workbench_state(&stores.g, &stores.db[1])?;
        if let Some((expected, w)) = change {
            require(valid_digest(expected) && is_id(w), INVALID)?;
            require(
                stores.db[1]
                    .prepare(
                        "SELECT 1 FROM workspaces WHERE workspace_id=? AND deleted_at IS NULL",
                    )?
                    .exists([w])?,
                Error("not_found"),
            )?;
            require(expected == stamp(&body)?, CONFLICT)?;
            if active.as_deref() != Some(w) {
                active = Some(w.into());
                body = Some(serde_json::to_string(w)?);
                stores.db[0].execute(
                    "INSERT OR REPLACE INTO app_settings VALUES(?,'activeWorkspaceId',?,?)",
                    params![scope, body, now()],
                )?;
                stores.changed()
            }
        }
        Ok(
            json!({"activeWorkspaceId":active,"selectionState":stamp(&body)?,"workbenchState":state}),
        )
    }
}
