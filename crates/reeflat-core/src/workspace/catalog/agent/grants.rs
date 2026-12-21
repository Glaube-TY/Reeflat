use super::*;
fn hidden(key: &str) -> bool {
    key.ends_with(".outcome")
        || key.starts_with("allocate-")
        || key.starts_with("draft-")
        || key.contains("-draft")
        || matches!(key, "draft" | "index" | "rebuild" | "pending-writes")
        || [
            "allocate",
            "begin",
            "append",
            "commit",
            "state",
            "part",
            "input-frame",
            "forget-write",
            "outcome",
            "reconcile",
        ]
        .iter()
        .any(|suffix| {
            key.strip_suffix(suffix).is_some_and(|start| {
                start.ends_with('-') || start.is_empty() && *suffix != "reconcile"
            })
        })
}
pub(super) fn eligible(descriptor: &Descriptor, all: &[&Descriptor], builtin: bool) -> bool {
    let key = &descriptor.operation_key;
    let Some(input) = descriptor
        .input_schema
        .as_ref()
        .and_then(|v| serde_json::from_str::<Value>(v.get()).ok())
    else {
        return false;
    };
    let policy = descriptor
        .agent
        .as_ref()
        .filter(|a| builtin || !a.use_result);
    if input["type"] != "object" && !input["oneOf"].is_array() || hidden(key) && policy.is_none() {
        return false;
    }
    if descriptor.domain_operation_key == "read" || policy.is_some_and(|a| a.use_result) {
        return true;
    }
    if input["properties"]["requestId"]["type"] != "string" {
        return false;
    }
    all.iter().any(|d| {
        if d.operation_key == *key {
            return false;
        }
        if let Some(a) = policy {
            if d.operation_key != a.outcome {
                return false;
            }
        } else if d.domain_operation_key != "read"
            || d.operation_key != "outcome" && d.operation_key != format!("{key}-outcome")
        {
            return false;
        }
        let Some(schema) = d
            .input_schema
            .as_ref()
            .and_then(|v| serde_json::from_str::<Value>(v.get()).ok())
        else {
            return false;
        };
        schema["properties"]["requestId"]["type"] == "string"
            && array(&schema, "required").iter().all(|name| {
                let field = name.as_str().unwrap_or_default();
                field == "requestId"
                    || policy.is_some()
                        && array(&input, "required").contains(name)
                        && schema["properties"][field]["type"] == input["properties"][field]["type"]
            })
    })
}
pub(super) fn plugins(h: &Host) -> Result<Value> {
    directory(h, &Context::default())
}
pub(super) fn directory(h: &Host, ctx: &Context) -> Result<Value> {
    let access = h
        .setting("plugin-api-access")?
        .unwrap_or_else(|| json!({"enabled":true}));
    let directory = h.api().discover(&Context::default());
    let installed = h.bindings.lock().unwrap().clone();
    let mut rows = BTreeMap::new();
    for (key, binding) in installed {
        if !binding.current() {
            continue;
        }
        let allowed = access["enabled"] == true
            && !array(&access, "disabledInstallationIds").contains(&json!(binding.installation));
        let entries = directory
            .iter()
            .filter(|d| {
                d.provider == key
                    && (ctx.transport.is_empty() || d.transports.contains(&ctx.transport))
                    && !d.api_contract_key.is_empty()
                    && (!allowed
                        || !array(&access, "disabledOperations").contains(&json!(format!(
                            "{}/{}",
                            binding.installation, d.operation_key
                        ))))
            })
            .collect::<Vec<_>>();
        let mut visible = entries
            .iter()
            .filter(|d| eligible(d, &entries, binding.builtin))
            .peekable();
        if visible.peek().is_none() {
            continue;
        }
        let write = visible.any(|d| d.domain_operation_key == "write");
        let manifest = &binding.package.manifest;
        let mut row = json!({"key":key,"installationId":binding.installation,"canWrite":write,"grant":if !allowed{"none"}else if write{"read-write"}else{"read"},"name":manifest["name"]});
        if manifest["description"].is_object() {
            row["description"] = manifest["description"].clone()
        }
        rows.insert(key, row);
    }
    let platform = directory
        .iter()
        .filter(|d| {
            d.provider.is_empty()
                && d.agent.is_some()
                && array(&access, "platformOperations").contains(&json!(d.operation_id))
        })
        .collect::<Vec<_>>();
    if access["enabled"] == true && !platform.is_empty() {
        let write = platform.iter().any(|d| d.domain_operation_key == "write");
        rows.insert("reeflat/platform".into(),json!({"key":"reeflat/platform","installationId":"","canWrite":write,"grant":if write{"read-write"}else{"read"},"name":{"zh":"工作台","en":"Workbench"},"description":{"zh":"已授权的软件操作","en":"Authorized workbench operations"}}));
    }
    Ok(Value::Array(rows.into_values().collect()))
}
