use super::*;
use std::net::IpAddr;

#[derive(Default, Deserialize, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Selection {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning_effort: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct TestSelection {
    pub id: String,
    pub model_id: String,
    pub reasoning_effort: String,
}
#[derive(Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Provider {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub base_url: String,
    model_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub proxy_url: String,
    pub proxy_mode: String,
    pub timeout_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    key_mask: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<Model>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Saved {
    pub model: Provider,
    #[serde(skip_serializing_if = "String::is_empty")]
    protector: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    secret: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Edit {
    pub id: String,
    revision: i64,
    pub name: String,
    base_url: String,
    model_id: String,
    proxy_url: Option<String>,
    proxy_mode: Option<String>,
    timeout_seconds: u64,
    temperature: Option<f32>,
    api_key: Option<String>,
    choice: Option<Choice>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Choice {
    pub id: String,
    selected: bool,
    #[serde(default)]
    pub name: String,
    efforts: Option<Vec<String>>,
    #[serde(default)]
    efforts_configured: bool,
    context_window_override: Option<u32>,
}
#[derive(Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Model {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    efforts_configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_window_override: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_context_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub context_window_source: String,
}
fn endpoint(raw: &str, proxy: bool) -> Result<String> {
    let address = raw.trim();
    if proxy && address.is_empty() {
        return Ok(String::new());
    }
    require(
        raw.len() <= 2048
            && !address.contains(['?', '#', '\\'])
            && !address.chars().any(char::is_control),
        INVALID,
    )?;
    let (scheme, tail) = address.split_once("://").ok_or(INVALID)?;
    let authority = tail.split('/').next().unwrap_or_default();
    require(!authority.is_empty() && !authority.contains('@'), INVALID)?;
    let url = url::Url::parse(address).map_err(|_| INVALID)?;
    require(
        url.host_str().is_some() && url.password().is_none() && url.username().is_empty(),
        INVALID,
    )?;
    if proxy {
        require(
            matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
                && matches!(&tail[authority.len()..], "" | "/"),
            INVALID,
        )?;
    } else if url.scheme() != "https" {
        let literal = if let Some(ip) = authority.strip_prefix('[') {
            ip.split(']').next().unwrap_or_default()
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        require(
            url.scheme() == "http"
                && literal
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.to_canonical().is_loopback()),
            INVALID,
        )?;
    }
    Ok(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        tail.trim_end_matches('/')
    ))
}
pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 240
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}
fn title(value: &str) -> String {
    let mut name = value.split_whitespace().collect::<Vec<_>>().join(" ");
    name.truncate(name.floor_char_boundary(160));
    name
}
const EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
fn levels(list: Vec<String>) -> Vec<String> {
    EFFORTS
        .iter()
        .filter(|item| list.iter().any(|entry| entry == **item))
        .map(|x| x.to_string())
        .collect()
}
impl Saved {
    pub(super) fn key(&self, store: &Store<'_>) -> Result<String> {
        if self.secret.is_empty() {
            require(self.protector.is_empty(), MODEL)?;
            return Ok(String::new());
        }
        require(self.protector == store.secrets.kind(), MODEL)?;
        let bytes = STANDARD.decode(&self.secret).map_err(|_| MODEL)?;
        let raw = store
            .secrets
            .unprotect(&format!("{}:model:{}", store.scope, self.model.id), &bytes)
            .map_err(|_| MODEL)?;
        String::from_utf8(raw).map_err(|_| MODEL)
    }
    pub(super) fn open(self, store: &Store<'_>) -> Result<(Provider, String)> {
        let key = self.key(store)?;
        require(
            endpoint(&self.model.base_url, false)? == self.model.base_url,
            MODEL,
        )?;
        if self.model.proxy_mode == "manual" {
            require(
                !self.model.proxy_url.is_empty()
                    && endpoint(&self.model.proxy_url, true)? == self.model.proxy_url,
                MODEL,
            )?;
        }
        require(
            key.len() <= 4096 && !key.contains(['\r', '\n', '\0']),
            MODEL,
        )?;
        Ok((self.model, key))
    }
}
impl Providers {
    pub(super) fn save(&self, store: &Store<'_>, edit: Edit) -> Result<Value> {
        let base = endpoint(&edit.base_url, false)?;
        let name = edit.name.trim().to_string();
        let mut selected = edit.model_id.trim().to_owned();
        let timeout = if edit.timeout_seconds == 0 {
            45
        } else {
            edit.timeout_seconds
        };
        require(
            !name.is_empty()
                && name.len() <= 120
                && (selected.is_empty() || valid_id(&selected))
                && (5..=600).contains(&timeout)
                && edit.temperature.is_none_or(|t| (0.0..=2.0).contains(&t)),
            INVALID,
        )?;
        let mut saved = if edit.id.is_empty() {
            require(store.list()?.len() < 16, INVALID)?;
            let mut new = Saved::default();
            new.model.id = id()?;
            new
        } else {
            store.revision(&Revision {
                id: edit.id,
                revision: edit.revision,
            })?
        };
        let previous = &saved.model;
        let proxy = match edit.proxy_url.as_ref() {
            Some(raw) => endpoint(raw, true)?,
            None => previous.proxy_url.clone(),
        };
        let mode = edit.proxy_mode.unwrap_or_else(|| {
            if edit.proxy_url.is_none() && !previous.proxy_mode.is_empty() {
                previous.proxy_mode.clone()
            } else if proxy.is_empty() {
                "inherit".into()
            } else {
                "manual".into()
            }
        });
        require(
            matches!(mode.as_str(), "inherit" | "auto" | "direct")
                || mode == "manual" && !proxy.is_empty(),
            INVALID,
        )?;
        let same = base == previous.base_url;
        let keep = same && proxy == previous.proxy_url && edit.api_key.is_none();
        let windows = if keep {
            self.windows(previous)
        } else {
            Windows::new()
        };
        if same && selected.is_empty() {
            selected = previous.model_id.clone()
        }
        if !same {
            require(edit.api_key.is_some() || saved.secret.is_empty(), INVALID)?;
            if selected == previous.model_id {
                selected.clear()
            }
        }
        let key = match &edit.api_key {
            Some(k) => k.clone(),
            None => saved.key(store)?,
        };
        require(
            key.len() <= 4096 && !key.contains(['\r', '\n', '\0']),
            INVALID,
        )?;
        let contains = |s: &str| !key.is_empty() && s.contains(&key);
        let mut options = if same {
            previous.models.clone()
        } else {
            Vec::new()
        };
        if let Some(choice) = edit.choice {
            require(
                valid_id(&choice.id) && choice.context_window_override.is_none_or(|n| n <= 1 << 24),
                INVALID,
            )?;
            let old = options
                .iter()
                .position(|row| row.id == choice.id)
                .map(|i| options.remove(i))
                .unwrap_or_default();
            if choice.selected {
                require(options.len() < 512 && !contains(&choice.name), INVALID)?;
                options.push(Model {
                    id: choice.id,
                    name: title(&choice.name),
                    efforts: choice.efforts.map(levels),
                    efforts_configured: choice.efforts_configured,
                    context_window_override: choice
                        .context_window_override
                        .or(old.context_window_override)
                        .filter(|n| *n > 0),
                    remote_context_window: old.remote_context_window,
                    ..Default::default()
                })
            } else if selected == choice.id {
                selected.clear()
            }
        }
        if windows.get(&selected).is_some_and(|n| *n > 0)
            && !options.iter().any(|row| row.id == selected)
        {
            options.push(Model {
                id: selected.clone(),
                ..Default::default()
            })
        }
        for entry in &mut options {
            if !keep || windows.contains_key(&entry.id) {
                entry.remote_context_window = windows.get(&entry.id).copied().filter(|n| *n > 0)
            }
        }
        require(
            !contains(&name)
                && !contains(&base)
                && !contains(&proxy)
                && !contains(&selected)
                && !options.iter().any(|m| contains(&m.name) || contains(&m.id)),
            INVALID,
        )?;
        let mut mask = previous.key_mask.clone();
        if edit.api_key.is_some() {
            saved.secret.clear();
            saved.protector.clear();
            mask.clear();
            if !key.is_empty() {
                let sealed = store
                    .secrets
                    .protect(
                        &format!("{}:model:{}", store.scope, previous.id),
                        key.as_bytes(),
                    )
                    .map_err(|_| MODEL)?;
                require(!sealed.is_empty(), MODEL)?;
                saved.secret = STANDARD.encode(sealed);
                saved.protector = store.secrets.kind().into();
                mask = "••••".into();
                if let Some((offset, _)) = key.char_indices().rev().nth(3).filter(|(i, _)| *i > 0) {
                    mask.push_str(&key[offset..])
                }
            }
        }
        saved.model = Provider {
            id: previous.id.clone(),
            revision: previous.revision.checked_add(1).ok_or(BAD)?,
            name,
            base_url: base,
            model_id: selected,
            proxy_url: proxy,
            proxy_mode: mode,
            timeout_seconds: timeout,
            temperature: edit.temperature,
            key_mask: mask,
            models: options,
        };
        let model = &saved.model;
        store.save(&format!("model:{}", model.id), &saved)?;
        let mut catalogs = self.catalogs.lock().unwrap();
        if keep && !windows.is_empty() {
            catalogs.insert(model.id.clone(), (model.revision, windows.clone()));
        } else {
            catalogs.remove(&model.id);
        }
        Ok(json!(saved.model.public(&windows)))
    }
}
fn builtin_window(model: &str) -> Option<u32> {
    let id = model.rsplit('/').next()?.to_ascii_lowercase();
    let lookup = |value: &str| match value {
        "gpt-4o" | "gpt-4o-mini" => Some(128000),
        "o3" | "claude-opus-4-6" | "claude-opus-4-5" | "claude-sonnet-4-6"
        | "claude-sonnet-4-5" | "claude-haiku-4-5" => Some(200000),
        "gpt-5.4-mini" | "gpt-5.4-nano" | "gpt-5.3-codex" | "gpt-5.2" | "gpt-5.2-codex"
        | "gpt-5.1" | "gpt-5.1-codex" | "gpt-5.1-codex-max" | "gpt-5.1-codex-mini"
        | "gpt-5-codex" | "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => Some(400000),
        "claude-opus-4-8" | "claude-opus-4-7" | "deepseek-flash" | "deepseek-v4-flash"
        | "deepseek-v4-pro" => Some(1000000),
        "gpt-4.1" | "gpt-4.1-mini" => Some(1047576),
        "gemini-3.5-flash"
        | "gemini-3.5-flash-lite"
        | "gemini-3.1-pro-preview-customtools"
        | "gemini-3.1-flash-lite"
        | "gemini-3-pro-preview"
        | "gemini-3-flash-preview"
        | "gemini-2.5-pro"
        | "gemini-2.5-flash" => Some(1048576),
        "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6.1-terra" | "gpt-6.1-sol" | "gpt-6-astra"
        | "gpt-6-sol" | "gpt-6-luna" | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-5.6-luna"
        | "gpt-5.5" | "gpt-5.5-pro" | "gpt-5.4" | "gpt-5.4-pro" => Some(1050000),
        _ => None,
    };
    lookup(&id).or_else(|| {
        for width in [10, 8] {
            let Some((name, suffix)) = id.split_at_checked(id.len().saturating_sub(width)) else {
                continue;
            };
            let Some(base) = name.strip_suffix('-') else {
                continue;
            };
            let digits = suffix.replace('-', "");
            if digits.len() != 8
                || !digits.bytes().all(|b| b.is_ascii_digit())
                || width == 10 && (!suffix[4..].starts_with('-') || !suffix[7..].starts_with('-'))
            {
                continue;
            }
            let month = time::Month::try_from(digits[4..6].parse::<u8>().ok()?).ok()?;
            time::Date::from_calendar_date(
                digits[..4].parse().ok()?,
                month,
                digits[6..].parse().ok()?,
            )
            .ok()?;
            return lookup(base);
        }
        None
    })
}
fn inferred(id: &str, reasoning: bool) -> Option<Vec<String>> {
    let key = id.rsplit('/').next()?.to_lowercase();
    let starts = |options: &[&str]| options.iter().any(|p| key.starts_with(p));
    let levels: &[&str] = if ["gpt-6-luna", "gpt-6-sol", "gpt-6.1-terra"]
        .iter()
        .any(|part| key == *part || key.strip_prefix(part).is_some_and(|s| s.starts_with("-20")))
    {
        &["none", "low", "medium", "high", "xhigh", "max"]
    } else if key.starts_with("gpt-6") {
        &EFFORTS[2..]
    } else if starts(&["gpt-5.4", "gpt-5.5"]) {
        &["none", "low", "medium", "high", "xhigh"]
    } else if key.starts_with("deepseek-v4") || key == "deepseek-flash" {
        &["none", "low", "high", "max"]
    } else if starts(&["gemini-2.5", "gemini-3"]) {
        &["none", "low", "medium", "high"]
    } else if key.starts_with("claude-")
        && (reasoning || starts(&["claude-3.7", "claude-3-7"]) || key.contains("-4"))
    {
        &["low", "medium", "high", "max"]
    } else if starts(&["o1", "o3", "o4"]) || key == "deepseek-reasoner" || reasoning {
        &EFFORTS[2..5]
    } else {
        return None;
    };
    Some(levels.iter().map(|v| v.to_string()).collect())
}
impl Model {
    fn project(&mut self, windows: &Windows, reasoning: bool) {
        if self.efforts.is_none() && !self.efforts_configured {
            self.efforts = inferred(&self.id, reasoning)
        }
        let remote = windows
            .get(&self.id)
            .copied()
            .or(self.remote_context_window.take());
        let (width, source) = if let Some(width) = self.context_window_override {
            (width, "override")
        } else if let Some(width) = remote.filter(|n| *n > 0) {
            (width, "remote")
        } else if let Some(width) = builtin_window(&self.id) {
            (width, "built-in")
        } else {
            (128000, "default")
        };
        self.context_window = Some(width);
        self.context_window_source = source.into()
    }
}
impl Provider {
    pub(super) fn public(mut self, windows: &Windows) -> Self {
        if self.proxy_mode.is_empty() {
            self.proxy_mode = if self.proxy_url.is_empty() {
                "inherit"
            } else {
                "manual"
            }
            .into()
        }
        if !self.model_id.is_empty() && !self.models.iter().any(|m| m.id == self.model_id) {
            self.models.push(Model {
                id: self.model_id.clone(),
                ..Default::default()
            })
        }
        for option in &mut self.models {
            option.project(windows, false)
        }
        self
    }
    pub(super) fn choose(&self, mut selection: Selection) -> Result<Selection> {
        let provider = self.clone().public(&Windows::new());
        if selection.model_id.is_empty() {
            selection.model_id = if provider.model_id.is_empty() {
                provider.models.first().ok_or(INVALID)?.id.clone()
            } else {
                provider.model_id
            };
        }
        require(
            provider.models.iter().any(|option| {
                option.id == selection.model_id
                    && (selection.reasoning_effort.is_empty()
                        || option
                            .efforts
                            .as_ref()
                            .is_some_and(|e| e.contains(&selection.reasoning_effort)))
            }),
            INVALID,
        )?;
        Ok(selection)
    }
    pub(super) fn host(&self) -> String {
        url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    }
    pub(super) fn catalog(&self, reply: Value, secret: &str) -> Result<(Vec<Model>, Windows)> {
        let entries = reply["data"].as_array().ok_or(UNAVAILABLE)?;
        let mut windows = Windows::new();
        let mut options = Vec::new();
        let openai = self.host() == "api.openai.com";
        let contains = |s: &str| !secret.is_empty() && s.contains(secret);
        for entry in entries {
            let key = string(entry, "id");
            let modalities = array(entry, "output_modalities");
            if !valid_id(key)
                || windows.contains_key(key)
                || contains(key)
                || !modalities.is_empty() && !modalities.iter().any(|x| x == "text")
            {
                continue;
            }
            if openai
                && (!(["gpt-", "chatgpt-", "ft:"]
                    .iter()
                    .any(|p| key.starts_with(p))
                    || key
                        .strip_prefix('o')
                        .is_some_and(|s| matches!(s.as_bytes().first(), Some(b'1'..=b'9'))))
                    || key.starts_with("gpt-image")
                    || [
                        "-audio",
                        "-realtime",
                        "-transcribe",
                        "-tts",
                        "-instruct",
                        "-search-preview",
                        "-deep-research",
                        "-cyber",
                    ]
                    .iter()
                    .any(|p| key.contains(p)))
            {
                continue;
            }
            let raw = string(entry, "name");
            let mut name = title(raw);
            if contains(raw) || contains(&raw.split_whitespace().collect::<Vec<_>>().join(" ")) {
                name.clear()
            }
            let cap = &entry["capabilities"];
            let effort = [
                &entry["effort"]["supported_levels"],
                &entry["reasoning_effort_levels"],
                &cap["reasoning_effort_levels"],
            ]
            .into_iter()
            .find(|v| !v.is_null())
            .map(|v| {
                serde_json::from_value(v.clone())
                    .map(levels)
                    .map_err(|_| UNAVAILABLE)
            })
            .transpose()?;
            let reasoning = cap["reasoning"] == true
                || cap["reasoning"].is_object()
                || array(entry, "supported_parameters")
                    .iter()
                    .any(|v| v == "reasoning");
            let top = &entry["top_provider"];
            let window = [
                &entry["context_length"],
                &entry["context_window"],
                &entry["max_context_length"],
                &entry["max_input_tokens"],
                &top["context_length"],
                &top["max_input_tokens"],
            ]
            .into_iter()
            .filter_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .filter(|n| (1..=1 << 24).contains(n))
            .min()
            .unwrap_or(0);
            windows.insert(key.into(), window as u32);
            let mut option = Model {
                id: key.into(),
                name,
                efforts: effort,
                ..Default::default()
            };
            option.project(&windows, reasoning);
            options.push(option);
            if options.len() == 512 {
                break;
            }
        }
        options.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((options, windows))
    }
}
