use super::*;

impl Host {
    pub(in crate::workspace::catalog) fn launch_scope(
        &self,
        ctx: &Context,
        actor: &Caller,
        input: &Value,
    ) -> Result<Value> {
        let mut panel = input["panel"].clone();
        require(
            self.options.backend == "windows"
                && self.options.frontend == "desktop"
                && self.options.platform.is_some()
                && ctx.view_client.is_none()
                && !ctx.read_only
                && same_panel(actor, &panel),
            DENIED,
        )?;
        require(
            shape(&panel, "workspaceId panelId viewKey", "")
                && panel["viewKey"] == "main"
                && is_id(string(input, "requestId")),
            INVALID,
        )?;
        resources::Panel {
            host: self,
            b: &actor.binding,
            identity: &panel,
            slot: "root",
        }
        .grant(None)?;
        panel["nativeRequest"] = input["requestId"].clone();
        Ok(panel)
    }

    pub(in crate::workspace::catalog) fn save_programs(
        &self,
        ctx: &Context,
        b: &Binding,
        selected: &Value,
    ) -> Result<Value> {
        if selected["cancelled"] == true {
            return Ok(json!({"cancelled":true}));
        }
        let picks = array(selected, "programs");
        require(
            (1..=20).contains(&picks.len()) && selected["cancelled"] == false,
            INVALID,
        )?;
        let mut items = vec![];
        let mut seen = std::collections::HashSet::new();
        ctx.check_current().map_err(|_| DENIED)?;
        require(b.current(), DENIED)?;
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let tx = stores.db[0].unchecked_transaction()?;
        ensure_device(&tx, &self.device, now())?;
        for record in picks {
            let name = string(record, "path");
            let path = Path::new(name);
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or(INVALID)?
                .trim();
            require(
                shape(record, "path parent target", "")
                    && !string(record, "parent").is_empty()
                    && !string(record, "target").is_empty()
                    && path.is_absolute()
                    && path
                        .components()
                        .all(|c| !matches!(c, std::path::Component::ParentDir))
                    && resources::separate(path, &stores.path)
                    && resources::separate(path, &self.options.settings)
                    && (1..=128).contains(&title.encode_utf16().count())
                    && !name.chars().any(char::is_control)
                    && seen.insert(name.to_lowercase())
                    && matches!(
                        path.extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase()
                            .as_str(),
                        "exe" | "com" | "lnk" | "appref-ms" | "cmd" | "bat"
                    ),
                INVALID,
            )?;
            let target = id()?;
            tx.execute(
                "INSERT INTO app_settings VALUES(?,?,?,?)",
                params![
                    format!("device:{}", self.device),
                    format!("program:{}:{target}", b.installation),
                    canonical(record)?,
                    now()
                ],
            )?;
            items.push(json!({"displayName":title,"targetId":target}));
        }
        require(b.live(), DENIED)?;
        tx.commit().map_err(|_| UNKNOWN)?;
        stores.changed();
        Ok(json!({"cancelled":false,"items":items}))
    }
}
