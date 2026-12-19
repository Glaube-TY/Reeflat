use reeflat_contract::{
    APP_VERSION,
    broker::{Broker, Context, Descriptor},
    ordered_id,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn category(op: &Descriptor) -> String {
    if !op.provider.is_empty() {
        return format!("plugin/{}", op.provider);
    }
    let mut parts = op.operation_id.split('.');
    let domain = parts.next().unwrap_or_default();
    if domain == "platform" {
        return format!("platform.{}", parts.next().unwrap_or_default());
    }
    domain.into()
}
pub fn document(ops: &[Descriptor], origin: &str) -> Value {
    let mut paths = json!({});
    let mut tags = BTreeSet::new();
    for op in ops {
        let label = category(op);
        tags.insert(label.clone());
        let description = if op.input_schema.is_none() {
            format!(
                "{} 当前处理器尚未声明参数 Schema；空结构不表示无需参数。",
                op.description
            )
        } else {
            op.description.clone()
        };
        let schema = op.input_schema.as_ref().map_or(json!({}), |v| json!(v));
        let key = op.operation_id.replace('%', "%25").replace('/', "%2F");
        paths[format!("/api/operations/{key}")] = json!({"post":{"operationId":op.operation_id,"summary":op.operation_id,"description":description,"tags":[label],"x-reeflat-effect":op.domain_operation_key,"x-reeflat-watchable":op.watchable,"requestBody":{"required":true,"content":{"application/json":{"schema":schema}}},"responses":{"200":{"description":"操作回执。必须检查 ok/code；Unknown 核对原请求，不自动重发。"}}}});
    }
    json!({"openapi":"3.1.1","info":{"title":"Reeflat API","version":"1.0.0"},"servers":[{"url":origin}],"paths":paths,"tags":tags.into_iter().map(|name|json!({"name":name})).collect::<Vec<_>>(),"security":[{"bearerAuth":[]}],"components":{"securitySchemes":{"bearerAuth":{"type":"http","scheme":"bearer"}}}})
}
pub fn call(api: &Broker, ctx: &Context, operation: &str, input: &Value) -> Value {
    let Ok(id) = ordered_id() else {
        return failure("capability_unavailable");
    };
    let packet = json!({"format":1,"id":id,"operationId":operation,"input":input});
    json!(api.handle_frame(ctx, packet.to_string().as_bytes()))
}
pub fn failure(code: &str) -> Value {
    json!({"id":"","ok":false,"code":code})
}
fn success(value: Value) -> Value {
    json!({"id":"","ok":true,"result":value})
}
pub struct Public<'a> {
    pub api: &'a Broker,
    pub ctx: &'a Context,
    pub scope: &'a str,
}
impl Public<'_> {
    pub fn operations(&self) -> Vec<Descriptor> {
        self.api
            .discover(self.ctx)
            .into_iter()
            .filter(|op| {
                let id = op.operation_id.as_str();
                ![
                    "platform.extensions.",
                    "platform.agent.",
                    "platform.local-api.",
                    "platform.sync.relay.",
                ]
                .iter()
                .any(|prefix| id.starts_with(prefix))
                    && !matches!(
                        id,
                        "platform.storage.choose"
                            | "platform.storage.revoke"
                            | "platform.backup.snapshots"
                            | "platform.backup.recover"
                    )
                    && (op.provider.is_empty()
                        || !op.api_contract_key.is_empty()
                            && op.transports.contains(&self.ctx.transport))
                    && (self.scope.is_empty() || op.provider == self.scope)
            })
            .collect()
    }
    pub fn invoke(&self, operation: &str, input: &Value) -> Value {
        let ops = self.operations();
        if operation == "platform.operations.discover" && self.scope.is_empty() {
            return success(json!(ops));
        }
        if !ops.iter().any(|op| op.operation_id == operation) {
            return failure("forbidden");
        }
        call(self.api, self.ctx, operation, input)
    }
    pub fn catalog(&self, key: &str) -> Value {
        let mut groups = BTreeMap::<String, Vec<Descriptor>>::new();
        let mut plugins = BTreeMap::<String, BTreeMap<String, Vec<Descriptor>>>::new();
        let mut count = 0;
        for op in self.operations() {
            if op.provider.is_empty() {
                count += 1;
                groups.entry(category(&op)).or_default().push(op)
            } else {
                plugins
                    .entry(op.provider.clone())
                    .or_default()
                    .entry(op.api_contract_key.clone())
                    .or_default()
                    .push(op)
            }
        }
        let groups = groups
            .into_iter()
            .map(|(name, ops)| {
                let mut row = json!({"key":name,"operationCount":ops.len()});
                if key == "platform" {
                    row["operations"] = json!(ops)
                }
                row
            })
            .collect::<Vec<_>>();
        if key == "platform" {
            return success(json!({"key":"platform","groups":groups}));
        }
        let mut items = vec![];
        let mut cursor = String::new();
        for _ in 0..8 {
            let mut query = json!({"kind":"plugin","limit":16});
            if !cursor.is_empty() {
                query["cursor"] = json!(cursor)
            }
            let page = call(
                self.api,
                &Context::default(),
                "platform.plugins.list",
                &query,
            );
            if page["ok"] != true {
                return page;
            }
            for row in page["result"]["items"].as_array().into_iter().flatten() {
                let Some(name) = row["key"].as_str() else {
                    continue;
                };
                let Some(apis) = plugins.remove(name) else {
                    continue;
                };
                if row["installed"] != true || row["enabled"] != true || row["registered"] != true {
                    continue;
                }
                let apis = apis
                    .into_iter()
                    .map(|(n, ops)| {
                        let mut api = json!({"apiContractKey":n,"operationCount":ops.len()});
                        if !key.is_empty() {
                            api["operations"] = json!(ops)
                        }
                        api
                    })
                    .collect::<Vec<_>>();
                let value = json!({"key":name,"name":row["name"],"version":row["version"],"trustedBuiltin":row["trustedBuiltin"],"apis":apis,"mcpPath":format!("/mcp/plugins/{name}")});
                if key == name {
                    return success(value);
                }
                items.push(value)
            }
            cursor = page["result"]["nextCursor"]
                .as_str()
                .unwrap_or_default()
                .into();
            if cursor.is_empty() {
                break;
            }
        }
        if !cursor.is_empty() {
            return failure("body_too_large");
        }
        if !key.is_empty() {
            return failure("not_found");
        }
        success(json!({"platform":{"operationCount":count,"groups":groups},"plugins":items}))
    }
    pub fn mcp(&self, request: &Value, agent: Option<&str>) -> Value {
        let id = &request["id"];
        let error = |code: i32, message: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
        if request["jsonrpc"] != "2.0" {
            return error(-32600, "Invalid Request");
        }
        let scoped = !self.scope.is_empty();
        let ops = self.operations();
        if scoped && ops.is_empty() {
            return error(-32601, "Method not found");
        }
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => {
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":if agent.is_some(){"Reeflat Agent"}else{"Reeflat"},"version":APP_VERSION}})
            }
            "ping" | "notifications/initialized" => json!({}),
            "tools/list" => {
                let tools = if agent.is_some() {
                    json!([{"name":"reeflat_agent","inputSchema":{"type":"object"}}])
                } else if scoped {
                    json!(ops.iter().map(|op|{
 let mut schema=json!(op.input_schema);
 if schema["type"]!="object"{if schema.is_null(){schema=json!({})}schema=json!({"type":"object","properties":{"input":schema},"required":["input"],"additionalProperties":false})}
 let mut description=op.description.clone();
 if op.watchable{description.push_str(" Subscribe via platform.events.subscribe/next through the root reeflat_call tool.")}
 json!({"name":op.operation_key,"description":description,"inputSchema":schema})
 }).collect::<Vec<_>>())
                } else {
                    json!([{"name":"reeflat_catalog","description":"发现平台类别和插件；pluginKey=platform 或插件 key 查看实际方法和 Schema。","inputSchema":{"type":"object","properties":{"pluginKey":{"type":"string"}},"additionalProperties":false}},{"name":"reeflat_call","description":"调用已发现的方法；复用相同处理器、权限和原请求回执，不自动重试。watchable=true 的读方法可通过 platform.events.subscribe/next 等待变化，结束时 close；重连读取新快照。","inputSchema":{"type":"object","properties":{"operationId":{"type":"string"},"input":{}},"required":["operationId","input"],"additionalProperties":false}}])
                };
                json!({"tools":tools})
            }
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or_default();
                let args = &request["params"]["arguments"];
                let receipt = if let Some(token) = agent {
                    if name != "reeflat_agent" {
                        return error(-32602, "Invalid params");
                    }
                    self.agent(token, args)
                } else if scoped {
                    let Some(op) = ops.iter().find(|op| op.operation_key == name) else {
                        return error(-32602, "Invalid params");
                    };
                    let direct = json!(op.input_schema)["type"] == "object";
                    if !direct
                        && (args.as_object().map(|m| m.len()) != Some(1) || args["input"].is_null())
                    {
                        failure("invalid_argument")
                    } else {
                        self.invoke(&op.operation_id, if direct { args } else { &args["input"] })
                    }
                } else {
                    match name {
                        "reeflat_catalog" => {
                            self.catalog(args["pluginKey"].as_str().unwrap_or_default())
                        }
                        "reeflat_call" => self.invoke(
                            args["operationId"].as_str().unwrap_or_default(),
                            &args["input"],
                        ),
                        _ => return error(-32602, "Invalid params"),
                    }
                };
                tool_result(receipt)
            }
            _ => return error(-32601, "Method not found"),
        };
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }
    pub fn agent(&self, token: &str, request: &Value) -> Value {
        call(
            self.api,
            self.ctx,
            "platform.agent.external.call",
            &json!({"token":token,"call":request,"approval":null}),
        )
    }
}
pub fn tool_result(receipt: Value) -> Value {
    json!({"content":[{"type":"text","text":receipt.to_string()}],"structuredContent":receipt,"isError":receipt["ok"]!=true})
}
