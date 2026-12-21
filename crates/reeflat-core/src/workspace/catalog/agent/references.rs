use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Search {
    plugin_key: String,
    query: String,
    #[serde(default)]
    cursor: String,
    #[serde(default)]
    index_cursor: String,
}
pub(super) fn title(text: &str, limit: usize) -> String {
    let mut title = text.split_whitespace().collect::<Vec<_>>().join(" ");
    title.truncate(title.floor_char_boundary(limit));
    title
}
fn read(
    h: &Arc<Host>,
    ctx: &Context,
    binding: &Arc<Binding>,
    operation: &str,
    input: &Value,
) -> Result<Value> {
    let target = format!("{}/{operation}", binding.key());
    let owner = h.clone();
    let current = binding.clone();
    let name = operation.to_owned();
    let mut scoped = ctx.child().with_current(Arc::new(move |_| {
        checked(current.current() && owner.allows_plugin_api(&current, &name))
    }));
    scoped.transport.clear();
    scoped.read_only = true;
    scoped.check_current().map_err(|_| DENIED)?;
    let effect = h.api().invoke(&scoped, &target, Some(&raw(input)?));
    scoped.check_current().map_err(|_| DENIED)?;
    if effect
        .error
        .as_ref()
        .is_some_and(|e| e.code() == "plugin_index_not_ready")
    {
        return Err(Error("plugin_index_not_ready"));
    }
    unpack(effect)
}
pub(super) fn search(h: &Arc<Host>, ctx: &Context, request: Search) -> Result<Value> {
    let Search {
        plugin_key: key,
        query,
        mut cursor,
        index_cursor,
    } = request;
    require(
        matches!(key.as_str(), "notes" | "tasks" | "journal" | "capsules")
            && query.chars().count() <= 160
            && !query.contains('\0')
            && cursor.len() <= 4096
            && index_cursor.len() <= 4096
            && (cursor.is_empty() || index_cursor.is_empty()),
        INVALID,
    )?;
    let query = query.trim();
    let permissions = plugins(h)?;
    let binding = h.binding(&key).map_err(|_| DENIED)?;
    require(
        permissions.as_array().ok_or(BAD)?.iter().any(|p| {
            p["key"] == key
                && p["installationId"] == binding.installation
                && matches!(string(p, "grant"), "read" | "read-write")
        }),
        DENIED,
    )?;
    let archived = key == "capsules" && cursor.starts_with("archive:");
    let (op, mut input, id_field, index) = match key.as_str() {
        "notes" if query.is_empty() => ("list", json!({"limit":5}), "fileId", ""),
        "notes" => (
            "search",
            json!({"limit":5,"query":query}),
            "fileId",
            "rebuild",
        ),
        "tasks" => (
            "query",
            json!({"collection":"all","limit":5,"query":query}),
            "taskId",
            "",
        ),
        "journal" if query.is_empty() => ("entries", json!({}), "entryId", ""),
        "journal" => ("find", json!({"query":query}), "entryId", "index"),
        _ => {
            if archived {
                cursor.drain(.."archive:".len());
            }
            ("list", json!({"archived":archived}), "capsuleId", "")
        }
    };
    if !cursor.is_empty() {
        input["cursor"] = json!(cursor)
    }
    require(index_cursor.is_empty() || !index.is_empty(), INVALID)?;
    let fetch = || read(h, ctx, &binding, op, &input);
    let response = match if index_cursor.is_empty() {
        fetch()
    } else {
        Err(Error("plugin_index_not_ready"))
    } {
        Err(Error("plugin_index_not_ready")) if !index.is_empty() => {
            let position = if index_cursor.is_empty() {
                json!({})
            } else {
                json!({"cursor":index_cursor})
            };
            let progress = read(h, ctx, &binding, index, &position)?;
            if progress["complete"] != true {
                let next = string(&progress, "nextCursor");
                require(!next.is_empty() && next != index_cursor, MODEL)?;
                return Ok(json!({"items":[],"indexCursor":next}));
            }
            fetch()?
        }
        other => other?,
    };
    let mut items = Vec::new();
    for hit in response["items"].as_array().ok_or(MODEL)? {
        let entity = string(hit, id_field);
        let label = match key.as_str() {
            "journal" => {
                let mut label = title(string(hit, "body"), 100);
                let day = number(hit, "day");
                if label.is_empty() && (10101..=99991231).contains(&day) {
                    label = format!("{:04}-{:02}-{:02}", day / 10000, day / 100 % 100, day % 100);
                }
                label
            }
            "capsules" => title(string(hit, "preview"), 100),
            _ => {
                let label = string(hit, "title");
                label[..label.floor_char_boundary(180)].to_owned()
            }
        };
        if is_id(entity)
            && !label.is_empty()
            && (key != "capsules" || label.to_lowercase().contains(&query.to_lowercase()))
        {
            items.push(json!({"pluginKey":key,"entityId":entity,"title":label}));
        }
    }
    let next = string(&response, "nextCursor");
    let mut page = json!({"items":items});
    if key == "capsules" && !archived && next.is_empty() {
        page["nextCursor"] = json!("archive:");
    } else if archived && !next.is_empty() {
        page["nextCursor"] = json!(format!("archive:{next}"));
    } else if !next.is_empty() {
        page["nextCursor"] = json!(next)
    }
    Ok(page)
}
