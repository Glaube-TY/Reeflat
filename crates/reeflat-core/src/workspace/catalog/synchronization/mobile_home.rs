use super::*;

impl Host {
    fn placement(&self, route: &Value, card: Option<(&Value, i64)>) -> Result<()> {
        valid_route(route)?;
        let (module, key) = route
            .as_str()
            .and_then(|r| r.split_once('/'))
            .ok_or(INVALID)?;

        let Ok(binding) = self.binding(module) else {
            return Ok(());
        };
        let Some(view) = array(&binding.package.manifest, "views")
            .iter()
            .find(|v| v["key"] == key)
        else {
            return Ok(());
        };
        if let Some((card, count)) = card {
            let bento = &view["bento"];
            require(
                view["role"] == "secondary"
                    && array(bento, "sizes").contains(&card["size"])
                    && view["maxInstances"].as_i64().is_none_or(|n| n >= count),
                INVALID,
            )?;
            if let Some(options) = card["options"].as_object() {
                for (name, value) in options {
                    require(
                        array(bento, "options").iter().any(|option| {
                            option["key"] == *name
                                && number(option, "maxLength")
                                    >= value.as_str().unwrap_or_default().chars().count() as i64
                        }),
                        INVALID,
                    )?;
                }
            }
            Ok(())
        } else {
            require(
                view["role"] == "primary" && array(view, "hosts").contains(&json!("mobilePage")),
                INVALID,
            )
        }
    }
    pub(super) fn mobile_layout(&self, value: &Value, placement: bool) -> Result<()> {
        Self::validate_mobile_layout(placement.then_some(self), value)
    }
    pub(in crate::workspace) fn validate_mobile_layout(
        host: Option<&Self>,
        value: &Value,
    ) -> Result<()> {
        require(
            shape(value, "schema icons tabs cards", "")
                && value["schema"] == 1
                && canonical(value)?.len() <= 4096,
            INVALID,
        )?;
        for (key, limit) in [("icons", 9), ("tabs", 3)] {
            let entries = value[key].as_array().ok_or(INVALID)?;
            require(entries.len() <= limit, INVALID)?;
            for (index, route) in entries.iter().enumerate() {
                require(!entries[..index].contains(route), INVALID)?;
                if let Some(host) = host {
                    host.placement(route, None)?
                } else {
                    valid_route(route)?
                }
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut counts = BTreeMap::new();
        for card in value["cards"].as_array().ok_or(INVALID)? {
            let id = string(card, "id");
            require(
                shape(card, "id view size", "options")
                    && is_id(id)
                    && id == id.to_ascii_lowercase()
                    && ids.insert(id)
                    && matches!(string(card, "size"), "S" | "W"),
                INVALID,
            )?;
            if let Some(options) = card.get("options") {
                let fields = options.as_object().ok_or(INVALID)?;
                require(
                    fields.len() <= 8
                        && fields.iter().all(|(key, v)| {
                            plugin_key(key)
                                && v.as_str()
                                    .is_some_and(|s| s.chars().count() <= 1024 && !s.contains('\0'))
                        }),
                    INVALID,
                )?;
            }
            let count = counts.entry(string(card, "view")).or_insert(0);
            *count += 1;
            if let Some(host) = host {
                host.placement(&card["view"], Some((card, *count)))?
            } else {
                valid_route(&card["view"])?
            }
        }
        Ok(())
    }
    pub(super) fn mobile_conflict(&self, v: &Value, change: bool) -> Result<Option<Value>> {
        let Some((snapshot, choice)) = self.root.mobile_heads()? else {
            return Ok(None);
        };
        let conflict = &snapshot["conflict"];
        for branch in array(conflict, "branches") {
            self.mobile_layout(&branch["value"], false)?;
        }
        if !change {
            return Ok(Some(snapshot));
        }
        let resolution = &v["resolution"];
        let request = string(v, "requestId");
        require(
            is_id(request) && shape(resolution, "heads fingerprint", ""),
            INVALID,
        )?;
        require(
            v["state"] == snapshot["state"]
                && resolution["heads"] == conflict["heads"]
                && resolution["fingerprint"] == snapshot["state"]
                && !array(conflict, "branches")
                    .iter()
                    .any(|b| b["requestId"] == request),
            CONFLICT,
        )?;
        let bytes = encode(&json!({"value":v["value"],"priorState":v["state"]}))?;
        let blob = sync::Blob {
            sha256: digest(&bytes),
            bytes: Sequence(bytes.len() as i64),
        };
        let mut choice = choice;
        choice["blob"] = json!(blob);
        let (epoch, generation) = self
            .root
            .inner
            .lock()
            .unwrap()
            .publication()?
            .ok_or(DENIED)?;
        self.root.store_sync_object(&blob, &bytes[..])?;
        self.root
            .queue_choice(&epoch, &generation, request, choice)?;
        Err(UNKNOWN)
    }
}
fn valid_route(route: &Value) -> Result<()> {
    require(
        route
            .as_str()
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(module, key)| plugin_key(module) && plugin_key(key)),
        INVALID,
    )
}
