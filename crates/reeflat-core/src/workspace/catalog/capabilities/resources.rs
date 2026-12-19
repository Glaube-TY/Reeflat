use super::*;
fn entry(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 1024
        && name
            .split('/')
            .all(|p| leaf(p) && p.trim() == p && p.encode_utf16().count() <= 255)
}
fn public_binding(grant: &Value) -> Value {
    json!({"bound":grant.is_object(),"displayName":grant["displayName"],"state":grant["authorizationId"],"hideWindowsShortcutFiles":grant["options"]["hideWindowsShortcutFiles"]==true,"launchableOnly":grant["options"]["launchableOnly"]==true})
}
pub(super) struct Panel<'a> {
    pub host: &'a Host,
    pub b: &'a Binding,
    pub identity: &'a Value,
    pub slot: &'a str,
}
impl Panel<'_> {
    fn grant(&self, change: Option<(&Value, &Value)>) -> Result<Value> {
        let panel = string(self.identity, "panelId");
        let workspace = string(self.identity, "workspaceId");
        let key = format!("plugin-resource:{}:{}", self.b.installation, self.slot);
        require(
            self.b.current() && is_id(panel) && is_id(workspace) && plugin_key(self.slot),
            DENIED,
        )?;
        let mut stores = self.host.root.inner.lock().unwrap();
        stores.check()?;
        require(
            stores.db[1]
                .prepare(&format!(
                    "SELECT 1{PANEL_SCOPE} AND p.panel_id=? AND p.module_key=? AND p.view_key=?"
                ))?
                .exists(params![
                    workspace,
                    panel,
                    self.b.key(),
                    string(self.identity, "viewKey")
                ])?,
            DENIED,
        )?;
        let tx = stores.db[0].unchecked_transaction()?;
        let raw:Option<String>=tx.query_row("SELECT value_json FROM device_panel_bindings WHERE device_id=? AND panel_id=? AND binding_key=? AND binding_kind='localDirectory'",params![self.host.device,panel,key],|r|r.get(0)).optional()?;
        let old = raw
            .map(|r| wire::decode_value(r.as_bytes()).map_err(|_| BAD))
            .transpose()?
            .unwrap_or(Value::Null);
        let Some((expected, next)) = change else {
            return Ok(old);
        };
        require(&old == expected && self.b.live(), CONFLICT)?;
        if !old.is_null() {
            tx.execute("DELETE FROM device_panel_bindings WHERE device_id=? AND panel_id=? AND binding_key=?",params![self.host.device,panel,key])?;
        }
        if !next.is_null() {
            let path = Path::new(string(next, "path"));
            require(
                path.is_absolute()
                    && !path.starts_with(&stores.path)
                    && !stores.path.starts_with(path)
                    && is_id(string(next, "authorizationId")),
                DENIED,
            )?;
            ensure_device(&tx, &self.host.device, now())?;
            tx.execute(
                "INSERT INTO device_panel_bindings VALUES(?,?,?,'localDirectory',?,?)",
                params![self.host.device, panel, key, canonical(next)?, now()],
            )?;
        }
        tx.commit().map_err(|_| UNKNOWN)?;
        stores.changed();
        Ok(next.clone())
    }
    fn current(&self, grant: &Value) -> Result<Pin> {
        require(!grant.is_null(), MISSING)?;
        let path = Path::new(string(grant, "path"));
        let pin = Pin::new(path)?;
        require(
            pin.directory_key()? == grant["options"]["identity"] && self.grant(None)? == *grant,
            CHANGED,
        )?;
        Ok(pin)
    }
}
impl Host {
    fn actions(&self, installation: &str) -> Result<(String, Option<Value>, Value)> {
        require(is_id(installation), INVALID)?;
        let registry = self.registry.lock().unwrap();
        let (owner, _) = registry
            .iter()
            .find(|(_, r)| r["installationId"] == installation)
            .ok_or(MISSING)?;
        let key = format!("plugin-system-actions:{installation}");
        let old = self.setting(&key)?;
        let next = old.clone().unwrap_or_else(
            || json!({"format":1,"installationId":installation,"owner":owner,"actions":[]}),
        );
        require(
            next["format"] == 1
                && next["owner"] == *owner
                && next["installationId"] == installation
                && next["actions"].is_array()
                && array(&next, "actions").len() <= 64,
            BAD,
        )?;
        Ok((key, old, next))
    }
    fn observe(&self, installation: &str, ids: &[Value], unknown: bool) -> Result<()> {
        let (key, old, mut next) = self.actions(installation)?;
        require((1..=64).contains(&ids.len()), DENIED)?;
        let mut seen = BTreeSet::new();
        for id in ids {
            require(
                id.as_str().is_some_and(is_id) && seen.insert(id.as_str()),
                DENIED,
            )?;
            let row = next["actions"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|r| r["requestId"] == *id)
                .ok_or(MISSING)?;
            require(unknown || row["state"] != "unknown", UNKNOWN)?;
            row["observed"] = json!(true);
            row["updatedAt"] = json!(elapsed().as_millis() as i64)
        }
        self.save(&key, old.as_ref(), &next)
    }
    pub(super) fn outcome(&self, b: &Binding, op: &str, v: &Value) -> Result<Value> {
        require(
            shape(v, "requestId", "") && is_id(string(v, "requestId")),
            INVALID,
        )?;
        let (_, _, store) = self.actions(&b.installation)?;
        let mut result = json!({"requestId":v["requestId"],"outcome":"unknown"});
        if let Some(row) = array(&store, "actions").iter().find(|r| {
            r["invocationId"] == v["requestId"]
                && (r["method"] == op
                    || op == "system.launch.outcome"
                        && matches!(
                            string(r, "method"),
                            "system.applications.open"
                                | "system.links.open"
                                | "system.programs.open"
                                | "system.desktop.open"
                        ))
        }) {
            result["outcome"] = json!(match string(row, "state") {
                "accepted" => "confirmed",
                "rejected" => "rejected",
                _ => "unknown",
            });
            result["error"] = row["error"].clone();
            if result["outcome"] != "unknown" && row["observed"] != true {
                self.observe(
                    &b.installation,
                    std::slice::from_ref(&row["requestId"]),
                    false,
                )?
            }
        }
        Ok(result)
    }
    pub(super) fn dispatch_once(
        &self,
        ctx: &Context,
        panel: &Panel,
        op: &str,
        v: &Value,
        input: Value,
        dispatch: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        let b = panel.b;
        let installation = &b.installation;
        let identity = panel.identity;
        require(!ctx.read_only, DENIED)?;
        require(
            is_id(string(identity, "workspaceId"))
                && is_id(string(identity, "panelId"))
                && plugin_key(string(identity, "viewKey"))
                && canonical(&input)?.len() <= 16384,
            DENIED,
        )?;
        let explicit = v.get("requestId").is_some();
        let invocation = if explicit {
            require(
                v["state"] == input["authorizationId"] && is_id(string(v, "requestId")),
                DENIED,
            )?;
            string(v, "requestId").to_string()
        } else {
            ctx.system_invocation().map_err(|_| DENIED)?
        };

        let (key, old, mut next) = self.actions(installation)?;
        let rows = next["actions"].as_array_mut().unwrap();
        for row in rows.iter() {
            if explicit && row["invocationId"] == invocation {
                require(
                    row["input"] == input
                        && row["method"] == op
                        && row["digest"] == b.package.digest
                        && row["panelId"] == identity["panelId"],
                    CONFLICT,
                )?;
                return match string(row, "state") {
                    "accepted" => Ok(Value::Null),
                    "rejected" => Err(UNAVAILABLE),
                    _ => Err(UNKNOWN),
                };
            }
            require(
                row["observed"] == true
                    || row["invocationId"] == invocation && row["state"] != "unknown",
                Error("system_action_pending"),
            )?
        }
        if rows.len() == 64 {
            rows.retain(|r| r["observed"] != true || r["state"] == "unknown")
        }
        require(rows.len() < 64, LARGE)?;
        let stamp = elapsed().as_millis() as i64;
        let request = id()?;
        rows.push(json!({"requestId":request,"invocationId":invocation,"digest":b.package.digest,"method":op,"input":input,"workspaceId":identity["workspaceId"],"panelId":identity["panelId"],"viewKey":identity["viewKey"],"createdAt":stamp,"updatedAt":stamp,"state":"unknown","error":"unknown","observed":false}));
        require(b.current(), DENIED)?;
        self.save(&key, old.as_ref(), &next)?;
        ctx.add_system_receipt(broker::SystemReceipt {
            installation_id: installation.clone(),
            request_id: request.clone(),
        });
        ctx.check_system_dispatch().map_err(|_| UNKNOWN)?;
        require(b.current(), UNKNOWN)?;
        let result = dispatch();
        if result == Err(UNKNOWN) {
            return result;
        }
        let mut finished = next.clone();
        let action = finished["actions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        action["updatedAt"] = json!(elapsed().as_millis() as i64);
        action["state"] = json!(if result.is_ok() {
            "accepted"
        } else {
            "rejected"
        });
        action["error"] = json!(result.as_ref().err().map_or("", |e| e.0));
        self.save(&key, Some(&next), &finished)
            .map_err(|_| UNKNOWN)?;
        result.map(|_| Value::Null)
    }
    pub(super) fn resources(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        if op.starts_with("platform.system.") {
            let installation = string(v, "installationId");
            if op.ends_with(".list") {
                require(shape(v, "installationId", ""), INVALID)?;
                return Ok(self.actions(installation)?.2["actions"].take());
            }
            require(
                shape(v, "installationId requestIds", "allowUnknown"),
                INVALID,
            )?;
            self.observe(
                installation,
                array(v, "requestIds"),
                v["allowUnknown"] == true,
            )?;
            return Ok(Value::Null);
        }
        let source = caller(ctx)?;
        let b = &source.binding;
        if op == "system.resources.open-outcome" {
            require(b.builtin && b.key() == "files", DENIED)?;
            return self.outcome(b, "system.resources.open", v);
        }
        let capability = match op {
            "system.resources.select" | "system.resources.options" | "system.resources.clear" => {
                "system.resources.select"
            }
            "system.resources.menu" => "system.resources.context-menu",
            "system.resources.open" => "system.resources.open",
            _ => "system.resources.read",
        };
        require(
            self.options.capabilities.iter().any(|c| c == capability),
            UNAVAILABLE,
        )?;
        let identity = if let Some(explicit) = v.get("panel") {
            require(
                b.builtin
                    && matches!(b.key(), "launcher" | "files")
                    && self.options.frontend != "mobile",
                DENIED,
            )?;
            explicit
        } else {
            source.view.as_ref().ok_or(DENIED)?
        };
        let panel = Panel {
            host: self,
            b,
            identity,
            slot: string(v, "slot"),
        };
        let grant = panel.grant(None)?;
        match op {
            "system.resources.binding" => {
                require(shape(v, "slot", "panel"), INVALID)?;
                return Ok(public_binding(&grant));
            }
            "system.resources.select" => {
                require(shape(v, "slot", "") && !ctx.read_only, DENIED)?;
                ctx.check_system_dispatch().map_err(|_| DENIED)?;
                let native = self
                    .options
                    .platform
                    .as_ref()
                    .filter(|p| p.supports(op))
                    .ok_or(UNAVAILABLE)?;
                let Some(path) = native.select(b.key(), panel.slot)? else {
                    return Ok(json!({"cancelled":true}));
                };
                let pin = Pin::new(&path)?;
                let name = path.file_name().and_then(|v| v.to_str()).ok_or(INVALID)?;
                let next = json!({"authorizationId":id()?,"backend":"filesystem","path":path,"displayName":name,"options":{"identity":pin.directory_key()?,"hideWindowsShortcutFiles":false}});
                ctx.check_current().map_err(|_| DENIED)?;
                panel.grant(Some((&grant, &next)))?;
                return Ok(json!({"cancelled":false}));
            }
            "system.resources.clear" => {
                require(
                    shape(v, "slot", "panel state")
                        && !ctx.read_only
                        && v.get("state")
                            .is_none_or(|s| *s == grant["authorizationId"]),
                    CONFLICT,
                )?;
                return panel.grant(Some((&grant, &Value::Null)));
            }
            "system.resources.options" => {
                require(
                    shape(
                        v,
                        "slot state hideWindowsShortcutFiles",
                        "panel launchableOnly",
                    ) && v["hideWindowsShortcutFiles"].is_boolean()
                        && v.get("launchableOnly").is_none_or(Value::is_boolean),
                    INVALID,
                )?;
                require(
                    !ctx.read_only && !grant.is_null() && v["state"] == grant["authorizationId"],
                    CONFLICT,
                )?;
                let mut next = grant.clone();
                next["options"]["hideWindowsShortcutFiles"] = v["hideWindowsShortcutFiles"].clone();
                next["options"]["launchableOnly"] = json!(v["launchableOnly"] == true);
                if next != grant {
                    next["authorizationId"] = json!(id()?);
                    panel.grant(Some((&grant, &next)))?;
                }
                return Ok(public_binding(&next));
            }
            _ => (),
        }
        let native = self
            .options
            .platform
            .as_ref()
            .filter(|p| p.supports(op))
            .ok_or(UNAVAILABLE)?;
        let pin = panel.current(&grant)?;
        if op == "system.resources.list" {
            let offset = v
                .get("offset")
                .map_or(Some(0), Value::as_u64)
                .filter(|n| *n <= 4096)
                .ok_or(INVALID)?;
            let limit = v
                .get("limit")
                .map_or(Some(5), Value::as_u64)
                .filter(|n| (1..=20).contains(n))
                .ok_or(INVALID)?;
            let parent = string(v, "parentEntryKey");
            require(
                shape(v, "slot", "panel parentEntryKey offset limit")
                    && (parent.is_empty() || entry(parent)),
                INVALID,
            )?;
            let page = native.dispatch(
                &b.installation,
                op,
                &json!({"grant":grant,"parentEntryKey":parent,"offset":offset,"limit":limit}),
            )?;
            require(
                shape(&page, "items nextOffset", "")
                    && page["items"].is_array()
                    && array(&page, "items").len() <= limit as usize
                    && canonical(&page)?.len() <= 6144
                    && array(&page, "items").iter().all(|i| {
                        shape(i, "entryKey displayName kind", "size")
                            && entry(string(i, "entryKey"))
                    }),
                UNAVAILABLE,
            )?;
            pin.verify()?;
            panel.current(&grant)?;
            return Ok(page);
        }
        require(entry(string(v, "entryKey")), INVALID)?;
        if op == "system.resources.icon" {
            let size = v
                .get("pixelSize")
                .map_or(Some(32), Value::as_i64)
                .filter(|s| matches!(s, 16 | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256))
                .ok_or(INVALID)?;
            require(shape(v, "slot entryKey", "panel pixelSize"), INVALID)?;
            let icon = native.dispatch(
                &b.installation,
                op,
                &json!({"grant":grant,"entryKey":v["entryKey"],"pixelSize":size}),
            )?;
            pin.verify()?;
            panel.current(&grant)?;
            if icon.is_null() {
                return Ok(icon);
            }
            return icons::normalize(
                &STANDARD
                    .decode(string(&icon, "pngBase64"))
                    .map_err(|_| INVALID)?,
            );
        }
        require(
            shape(
                v,
                "slot entryKey",
                if op.ends_with("menu") {
                    ""
                } else {
                    "panel state requestId"
                },
            ) && (v.get("requestId").is_none() || v.get("panel").is_some()),
            INVALID,
        )?;
        let evidence = json!({"slot":panel.slot,"entryKey":v["entryKey"],"authorizationId":grant["authorizationId"]});
        self.dispatch_once(ctx, &panel, op, v, evidence, || {
            panel.current(&grant)?;
            pin.verify()?;
            native.dispatch(
                &b.installation,
                op,
                &json!({"grant":grant,"entryKey":v["entryKey"]}),
            )
        })
    }
}
