use super::*;
use std::io::BufRead;
pub(super) const INVALID_REPLY: Error = Error("model_invalid_response");
pub(super) const INTERRUPTED: Error = Error("model_stream_interrupted");
const INCOMPLETE: Error = Error("model_output_incomplete");
const PROVIDER: Error = Error("model_provider_failed");
const FRAME: usize = 4 << 20;
pub(super) struct Request {
    pub path: &'static str,
    pub body: Value,
}
pub(super) fn probe(provider: &Provider, selection: &Selection) -> Request {
    let model = &selection.model_id;
    let host = provider.host();
    let messages = json!([{"role":"user","content":"Reply with OK."}]);
    let effort = &selection.reasoning_effort;
    if host == "api.openai.com"
        && (model.starts_with("gpt-6") || model.contains("-pro") || model.contains("-codex"))
    {
        let mut body = json!({"model":model,"input":messages,"store":false,"stream":false});
        if !effort.is_empty() {
            body["reasoning"] = json!({"effort":effort})
        }
        Request {
            path: "/responses",
            body,
        }
    } else {
        let mut body = json!({"model":model,"messages":messages,"stream":false});
        if !effort.is_empty() {
            body["reasoning_effort"] = json!(effort)
        }
        if let Some(temperature) = provider.temperature
            && (effort.is_empty() || effort == "none")
            && !(host == "api.deepseek.com"
                && (model.starts_with("deepseek-v4") || model == "deepseek-flash"))
        {
            body["temperature"] = json!(temperature)
        }
        Request {
            path: "/chat/completions",
            body,
        }
    }
}
fn context_error(reply: &Value) -> bool {
    [
        string(reply, "code"),
        string(&reply["error"], "code"),
        string(&reply["incomplete_details"], "reason"),
    ]
    .iter()
    .any(|code| {
        matches!(
            code.to_ascii_lowercase().as_str(),
            "context_length_exceeded"
                | "context_window_exceeded"
                | "input_too_long"
                | "prompt_too_long"
                | "max_context_length_exceeded"
        )
    })
}
pub(super) fn status(status: u16, body: &Value) -> Error {
    match status {
        401 | 403 => Error("model_authorization_failed"),
        429 => Error("model_rate_limited"),
        _ if context_error(body) => Error("agent_context_limit"),
        500.. => PROVIDER,
        _ => MODEL,
    }
}
fn completed(output: &Value) -> Result<Value> {
    if context_error(output) {
        return Err(Error("agent_context_limit"));
    }
    require(output["status"] != "incomplete", INCOMPLETE)?;
    require(
        output["status"] == "completed" && output["output"].is_array(),
        PROVIDER,
    )?;
    let mut text = String::new();
    let mut calls = BTreeMap::new();
    for part in array(output, "output") {
        match string(part, "type") {
            "message" => {
                for fragment in array(part, "content") {
                    match string(fragment, "type") {
                        "output_text" => text.push_str(string(fragment, "text")),
                        "refusal" => text.push_str(string(fragment, "refusal")),
                        _ => {}
                    }
                }
            }
            "function_call" => {
                let id = string(part, "call_id");
                require(
                    !id.is_empty()
                        && !string(part, "name").is_empty()
                        && serde_json::from_str::<Value>(string(part, "arguments")).is_ok()
                        && !calls.contains_key(id),
                    MODEL,
                )?;
                calls.insert(
                    id,
                    json!({"name":part["name"],"arguments":part["arguments"]}),
                );
            }
            _ => {}
        }
    }
    Ok(json!({"content":text,"calls":calls}))
}
pub(super) fn parse_json(path: &str, raw: &[u8]) -> Result<Value> {
    require(raw.len() <= FRAME, INVALID_REPLY)?;
    let reply: Value = serde_json::from_slice(raw).map_err(|_| INVALID_REPLY)?;
    if path == "/responses" {
        return completed(&reply);
    }
    if context_error(&reply) {
        return Err(Error("agent_context_limit"));
    }
    if matches!(
        string(&reply["choices"][0], "finish_reason"),
        "length" | "content_filter"
    ) {
        return Err(INCOMPLETE);
    }
    let message = &reply["choices"][0]["message"];
    require(message.is_object(), MODEL)?;
    Ok(message.clone())
}
#[derive(Default)]
struct Chat {
    text: String,
    tools: BTreeMap<usize, Value>,
    terminal: bool,
    pending: bool,
}
fn append(field: &mut Value, delta: &str) -> Result<()> {
    let mut value = match field.take() {
        Value::String(value) => value,
        _ => String::new(),
    };
    require(value.len() + delta.len() <= FRAME, INVALID_REPLY)?;
    value.push_str(delta);
    *field = Value::String(value);
    Ok(())
}
impl Chat {
    fn accept(&mut self, event: &Value) -> Result<bool> {
        require(event["error"].is_null(), PROVIDER)?;
        let mut advanced = !event["usage"].is_null();
        for choice in array(event, "choices") {
            let delta = &choice["delta"];
            advanced |= delta.as_object().is_some_and(|values| {
                values
                    .values()
                    .any(|v| !v.is_null() && v != "" && !v.as_array().is_some_and(Vec::is_empty))
            });
            let text = string(delta, "content");
            self.text.push_str(text);
            for tool in array(delta, "tool_calls") {
                let index = tool["index"].as_u64().unwrap_or(0) as usize;
                let saved = self.tools.entry(index).or_insert_with(|| json!({}));
                if let Some(id) = tool["id"].as_str() {
                    require(saved["id"].is_null() || saved["id"] == id, INVALID_REPLY)?;
                    saved["id"] = json!(id)
                }
                let function = &tool["function"];
                append(&mut saved["name"], string(function, "name"))?;
                append(&mut saved["arguments"], string(function, "arguments"))?;
                self.pending = true;
                self.terminal = false;
            }
            if delta["function_call"].is_object() {
                self.pending = true;
                self.terminal = false
            }
            match string(choice, "finish_reason") {
                "" => {}
                "length" | "content_filter" => return Err(INCOMPLETE),
                _ => {
                    self.terminal = true;
                    self.pending = false;
                    advanced = true
                }
            }
        }
        Ok(advanced)
    }
    fn finish(self) -> Result<Value> {
        require(self.terminal && !self.pending, INTERRUPTED)?;
        let mut seen = BTreeSet::new();
        for call in self.tools.values() {
            let id = string(call, "id");
            require(
                !id.is_empty()
                    && seen.insert(id)
                    && !string(call, "name").is_empty()
                    && serde_json::from_str::<Value>(string(call, "arguments")).is_ok(),
                INVALID_REPLY,
            )?;
        }
        Ok(json!({"content":self.text,"calls":self.tools}))
    }
}
pub(super) fn stream(
    path: &str,
    mut source: impl BufRead,
    mut progress: impl FnMut(&str, usize),
) -> Result<Value> {
    let mut chat = Chat::default();
    let mut line = Vec::new();
    let mut text = String::new();
    let responses = path == "/responses";
    loop {
        line.clear();
        let read = source
            .by_ref()
            .take((FRAME + 2) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| INTERRUPTED)?;
        if read == 0 {
            break;
        }
        require(read <= FRAME + 1, INVALID_REPLY)?;
        if !line.ends_with(b"\n") && !responses {
            return Err(INTERRUPTED);
        }
        let Some(payload) = line.trim_ascii().strip_prefix(b"data:") else {
            continue;
        };
        let payload = payload.trim_ascii();
        if payload.is_empty() {
            continue;
        }
        if payload == b"[DONE]" {
            if responses {
                return Err(INTERRUPTED);
            }
            require(!chat.pending, INTERRUPTED)?;
            chat.terminal = true;
            break;
        }
        let event: Value = serde_json::from_slice(payload).map_err(|_| INVALID_REPLY)?;
        if context_error(&event) || context_error(&event["response"]) {
            return Err(if responses && !text.is_empty() {
                INCOMPLETE
            } else {
                Error("agent_context_limit")
            });
        }
        if responses {
            let kind = string(&event, "type");
            if kind.starts_with("response.") {
                progress(
                    if matches!(
                        kind,
                        "response.output_text.delta" | "response.refusal.delta"
                    ) {
                        string(&event, "delta")
                    } else {
                        ""
                    },
                    number(&event["response"]["usage"], "input_tokens").max(0) as usize,
                )
            }
            match kind {
                "response.output_text.delta" | "response.refusal.delta" => {
                    let delta = string(&event, "delta");
                    if text.len() < stream::PART {
                        text.push_str(delta)
                    }
                }
                "response.completed" => {
                    let mut message = completed(&event["response"])?;
                    if !text.is_empty() {
                        message["content"] = Value::String(text)
                    }
                    return Ok(message);
                }
                "response.incomplete" => return Err(INCOMPLETE),
                "response.failed" | "error" => return Err(PROVIDER),
                _ => {}
            }
        } else {
            let start = chat.text.len();
            let status = chat.accept(&event);
            if status.as_ref().is_ok_and(|v| *v) || chat.text.len() > start {
                progress(
                    &chat.text[start..],
                    number(&event["usage"], "prompt_tokens").max(0) as usize,
                );
            }
            status?;
            if chat.text.len() > stream::PART {
                chat.text.truncate(clip(&chat.text, stream::PART).len())
            }
        }
    }
    if responses {
        return Err(INTERRUPTED);
    }
    chat.finish()
}
