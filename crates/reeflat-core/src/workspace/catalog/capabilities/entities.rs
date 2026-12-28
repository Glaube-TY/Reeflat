use super::*;
pub(in crate::workspace::catalog) fn admits(
    consumer: &Binding,
    source: &Value,
    intent: &str,
) -> bool {
    [
        ("intents", "entitySourceIntents"),
        ("semanticIntents", "semanticIntents"),
    ]
    .iter()
    .any(|(offers, needs)| {
        array(source, offers).iter().any(|i| {
            (intent.is_empty() || i == intent)
                && array(&consumer.package.manifest, needs).contains(i)
        })
    })
}
fn summary(value: &Value, revision: &Value, rich: bool) -> Result<Value> {
    require(
        shape(
            value,
            "title revision",
            "subtitle statusBadge timestamp iconKey",
        ) && value["revision"] == *revision,
        UNAVAILABLE,
    )?;
    let mut result = json!({});
    for (name, max) in [
        ("title", 512),
        ("subtitle", 256),
        ("statusBadge", 32),
        ("timestamp", 40),
        ("iconKey", 64),
    ] {
        if value.get(name).is_none() {
            continue;
        }
        let text = string(value, name);
        require(
            !text.trim().is_empty()
                && text.encode_utf16().count() <= max
                && !text.chars().any(char::is_control)
                && match name {
                    "timestamp" => wire::parse_utc_time(text).is_ok(),
                    "iconKey" => matches!(
                        text,
                        "file"
                            | "note"
                            | "calendar"
                            | "task"
                            | "folder"
                            | "link"
                            | "star"
                            | "bookmark"
                    ),
                    _ => true,
                },
            UNAVAILABLE,
        )?;
        if rich || name == "title" {
            result[name] = json!(text)
        }
    }
    Ok(result)
}
impl Host {
    pub(in crate::workspace::catalog) fn calendar_source(&self, provider: &Binding) -> bool {
        provider
            .package
            .operations
            .get(string(&provider.package.manifest, "calendarSource"))
            .is_some_and(|o| {
                o.descriptor.domain_operation_key == "read"
                    && self.environment(o.descriptor.environments.as_ref())
            })
    }
    pub(in crate::workspace::catalog) fn source_allowed(
        &self,
        consumer: &Binding,
        provider: &Binding,
        calendar: bool,
        datasets: bool,
    ) -> bool {
        let m = &provider.package.manifest;
        consumer.key() != provider.key()
            && provider.live()
            && (calendar && self.calendar_source(provider)
                || datasets && !array(m, "datasets").is_empty()
                || array(m, "entitySources")
                    .iter()
                    .any(|s| admits(consumer, s, ""))
                || provider.package.operations.values().any(|op| {
                    op.descriptor.domain_operation_key == "read"
                        && consumer.grant(&op.descriptor)
                        && self.environment(op.descriptor.environments.as_ref())
                }))
    }
    pub(in crate::workspace::catalog) fn check_entity(
        &self,
        p: &Binding,
        source: &Value,
        entity: &str,
    ) -> Result<()> {
        require(
            p.current() && is_id(entity) && !source["open"].is_null(),
            MISSING,
        )?;
        require(
            self.entity_row(p, source, entity)?.1 == "available",
            MISSING,
        )
    }
    fn entity_row(
        &self,
        p: &Binding,
        source: &Value,
        entity: &str,
    ) -> Result<(Value, &'static str)> {
        let file = source["binding"]["kind"] == "files";
        let kind = if file {
            "managed-file"
        } else {
            string(&source["binding"], "typeKey")
        };
        let session = self
            .root
            .record_session(p.key(), &p.installation, true, false, p)?;
        let row = if file {
            session.execute(
                "files.index.summaries",
                &encode(&json!({"fileIds":[entity]}))?,
            )?[0]
                .clone()
        } else {
            session.execute(
                "data.get",
                &encode(&json!({"entityId":entity,"typeKey":kind,"includeDeleted":true}))?,
            )?
        };
        if file && !row.is_null() {
            require(
                array(&source["binding"], "extensions").contains(&row["fileExtension"]),
                DENIED,
            )?
        }
        let status = if row.is_null() {
            "missing"
        } else if !row["deletedAt"].is_null() || row["deleted"] == true {
            "deleted"
        } else {
            "available"
        };
        Ok((row, status))
    }
    pub(in crate::workspace::catalog) fn reference(
        &self,
        b: &Binding,
        intent: &str,
        fields: &Value,
    ) -> bool {
        self.bindings
            .lock()
            .unwrap()
            .get(string(fields, "sourceProvider"))
            .is_some_and(|target| {
                target.live()
                    && array(&target.package.manifest, "entitySources")
                        .iter()
                        .any(|s| {
                            let binding = &s["binding"];
                            s["key"] == fields["sourceKey"]
                                && admits(b, s, intent)
                                && if binding["kind"] == "files" {
                                    fields["sourceDomainKey"] == "platform"
                                        && fields["sourceEntityTypeKey"] == "managed-file"
                                        && array(binding, "extensions")
                                            .contains(&fields["fileExtension"])
                                } else {
                                    fields["sourceDomainKey"] == target.key()
                                        && fields["sourceEntityTypeKey"] == binding["typeKey"]
                                }
                        })
            })
    }
    pub(in crate::workspace::catalog) fn entities(
        self: &Arc<Self>,
        ctx: &Context,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let actor = caller(ctx)?;
        let b = &actor.binding;
        require(canonical(v)?.len() <= 15872, LARGE)?;
        let bindings = self.bindings.lock().unwrap().clone();
        let mut read = ctx.clone();
        read.read_only = true;
        if op.starts_with("api.calendar.") {
            let mut providers = bindings
                .values()
                .filter(|p| p.key() != b.key() && p.current() && self.calendar_source(p));
            if op.ends_with("items") {
                require(
                    shape(v, "provider input", "") && canonical(v)?.len() <= 8192,
                    INVALID,
                )?;
                let p = providers
                    .find(|p| p.key() == v["provider"])
                    .ok_or(UNAVAILABLE)?;
                let result = unpack(self.operation(
                    &read,
                    p,
                    string(&p.package.manifest, "calendarSource"),
                    Some(&raw(&v["input"])?),
                )?)?;
                require(p.current(), DENIED)?;
                return Ok(result);
            }
            require(shape(v, "", "after"), INVALID)?;
            let mut items = providers
                .filter(|p| p.key() > string(v, "after"))
                .take(17)
                .map(|p| json!({"key":p.key(),"name":p.package.manifest["name"]}))
                .collect::<Vec<_>>();
            let next = (items.len() > 16).then(|| items[15]["key"].clone());
            items.truncate(16);
            return Ok(json!({"items":items,"nextCursor":next}));
        }
        if op == "entities.list" {
            let intent = string(v, "intent");
            require(shape(v, "intent", "limit cursor"), INVALID)?;
            require(
                !intent.is_empty()
                    && ["entitySourceIntents", "semanticIntents"]
                        .iter()
                        .any(|field| array(&b.package.manifest, field).contains(&v["intent"])),
                DENIED,
            )?;
            let limit = v
                .get("limit")
                .map_or(Some(0), Value::as_u64)
                .filter(|n| *n <= 8)
                .ok_or(INVALID)? as usize;
            let limit = if limit == 0 { 5 } else { limit };
            let mut candidates = BTreeMap::new();
            let mut proof = vec![];
            for p in bindings.values() {
                for s in array(&p.package.manifest, "entitySources")
                    .iter()
                    .filter(|s| admits(b, s, intent))
                {
                    require(p.current(), UNAVAILABLE)?;
                    let key = format!("{}/{}", p.key(), string(s, "key"));
                    proof.push(json!([key, p.package.digest, p.installation, p.revision]));
                    let mut item = s.clone();
                    item["provider"] = json!(p.key());
                    candidates.insert(key, item);
                }
            }
            let codec = base64::engine::general_purpose::URL_SAFE;
            let mut cursor = json!({"Context":self.context,"Intent":intent,"State":digest(&encode(&proof)?),"Limit":limit,"After":""});
            if let Some(token) = v["cursor"].as_str() {
                require(token.len() <= 4096, INVALID)?;
                let previous: Value =
                    serde_json::from_slice(&codec.decode(token).map_err(|_| INVALID)?)
                        .map_err(|_| INVALID)?;
                cursor["After"] = previous["After"].clone();
                require(
                    previous == cursor && candidates.contains_key(string(&cursor, "After")),
                    INVALID,
                )?
            }
            let after = string(&cursor, "After").to_owned();
            let mut items = vec![];
            let mut next = None;
            for (key, item) in candidates.into_iter().filter(|(key, _)| key > &after) {
                if items.len() == limit {
                    next = Some(codec.encode(encode(&cursor)?));
                    break;
                }
                items.push(item);
                cursor["After"] = json!(key)
            }
            let page = json!({"items":items,"nextCursor":next});
            require(canonical(&page)?.len() <= 15360, LARGE)?;
            return Ok(page);
        }
        let entity = string(v, "entityId");
        require(
            shape(
                v,
                "provider sourceKey entityId",
                if op == "entities.describe" {
                    "rich"
                } else {
                    ""
                },
            ) && v.get("rich").is_none_or(Value::is_boolean)
                && is_id(entity)
                && plugin_key(string(v, "provider"))
                && plugin_key(string(v, "sourceKey")),
            INVALID,
        )?;
        let p = self.binding(string(v, "provider"))?;
        let source = array(&p.package.manifest, "entitySources")
            .iter()
            .find(|s| s["key"] == v["sourceKey"] && admits(b, s, ""))
            .ok_or(UNAVAILABLE)?;
        let (row, status) = self.entity_row(&p, source, entity)?;
        let file = source["binding"]["kind"] == "files";
        let kind = if file {
            "managed-file"
        } else {
            string(&source["binding"], "typeKey")
        };
        let address = json!({"dataClass":if file{"platform"}else{"module"},"ownerDomainKey":if file{"platform"}else{p.key()},"entityTypeKey":kind,"entityId":entity});
        let mut result = json!({"provider":p.key(),"sourceKey":v["sourceKey"],"kind":"entity","sourceName":source["name"],"address":address,"status":status,"canOpen":status=="available"&&!source["open"].is_null()});
        if !row.is_null() {
            result["revision"] = row["revision"].clone()
        }
        if op == "entities.open" {
            require(status == "available" && !source["open"].is_null(), CONFLICT)?;
            return self.navigate(ctx, actor, &p, source, entity);
        }
        if op == "entities.describe"
            && status == "available"
            && let Some(name) = source["describeOperation"].as_str()
        {
            let title =
                unpack(self.operation(&read, &p, name, Some(&raw(&json!({"id":entity}))?))?)?;
            let fields = summary(&title, &row["revision"], v["rich"] == true)?;
            result
                .as_object_mut()
                .ok_or(UNAVAILABLE)?
                .extend(fields.as_object().ok_or(UNAVAILABLE)?.clone());
        }
        require(p.current(), DENIED)?;
        require(encode(&result)?.len() <= 15360, LARGE)?;
        Ok(result)
    }
}

#[test]
fn summary_fields_are_strict_and_opt_in() {
    let legacy = json!({"title":"book","revision":1});
    let mut rich = legacy.clone();
    rich["subtitle"] = json!("published");
    rich["iconKey"] = json!("note");
    rich["timestamp"] = json!("2024-02-29T12:00:00.000Z");
    rich["statusBadge"] = json!("ready");
    assert_eq!(
        summary(&legacy, &json!(1), true).unwrap(),
        json!({"title":"book"})
    );
    assert_eq!(
        summary(&rich, &json!(1), false).unwrap(),
        json!({"title":"book"})
    );
    assert_eq!(
        summary(&rich, &json!(1), true).unwrap()["subtitle"],
        "published"
    );
    for (name, value) in [
        ("title", json!("line\nfeed")),
        ("subtitle", json!("x".repeat(257))),
        ("statusBadge", json!(3)),
        ("timestamp", json!("yesterday")),
        ("iconKey", json!("../../path")),
        ("extra", json!(true)),
        ("revision", json!(2)),
    ] {
        let mut invalid = rich.clone();
        invalid[name] = value;
        assert_eq!(summary(&invalid, &json!(1), true), Err(UNAVAILABLE));
    }
}
