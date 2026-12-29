use super::*;
use reeflat_core::workspace::ApplicationSettings;
use serde_json::{Value, json};
use std::sync::Mutex;

pub(super) const ACTIONS: &[&str] = &[
    "window.preferences",
    "window.zoom",
    "network.proxy.read",
    "network.proxy.write",
    "network.status",
    "spaces.reveal",
    "spaces.manage",
    "lifecycle.startup",
    "clipboard.copyLocalToken",
    "application.link",
    "application.open-logs",
    "application.save",
    "attachment.pick",
    "document.pick",
    "extension.upload",
    "attachment.paste",
    "attachment.preview",
    "attachment.open",
    "attachment.digest",
    "launcher.icon",
    "difference.upload",
    "difference.progress",
    "application.info",
    "api.docs",
    "account.wechat.open",
];

#[derive(Clone)]
pub(super) struct Settings {
    pub profile: PathBuf,
    pub space: PathBuf,
    pub host: Arc<Host>,
    pub bindings: reeflat_sync::BindingStatus,
    pub scan: Arc<Mutex<Option<String>>>,
    pub transfer: Arc<Mutex<Option<u64>>>,
}
pub(super) fn scale(profile: &std::path::Path) -> f32 {
    ApplicationSettings::open(profile)
        .and_then(|settings| settings.ui_zoom(None))
        .ok()
        .and_then(|zoom| zoom["value"].as_f64())
        .unwrap_or(100.0) as f32
        / 100.0
}
pub(super) fn filter(operation: &str, reply: &mut Value, scan: &Mutex<Option<String>>) {
    match operation {
        "platform.local-api.read" | "platform.local-api.configure" => {
            if let Some(result) = reply.get_mut("result").and_then(Value::as_object_mut) {
                result.remove("token");
            }
        }
        "platform.account.wechat.start" => {
            *scan.lock().unwrap() = reply["result"]["uri"].as_str().map(str::to_owned)
        }
        "platform.account.logout" | "platform.account.browser.start" => {
            *scan.lock().unwrap() = None
        }
        "platform.account.browser.poll" if reply["result"]["pending"] != true => {
            *scan.lock().unwrap() = None
        }
        _ => {}
    }
}
impl Settings {
    fn open_attachment(&self, input: &Value) -> Result<Value, &'static str> {
        let name = attachment_name(input)?;
        self.host
            .open_attachment(
                input["ticket"].as_str().ok_or("invalid_argument")?,
                name,
                |path| crate::system::launch(path.as_os_str()),
            )
            .map_err(|error| error.0)?;
        Ok(json!(true))
    }
    fn pick_file(&self, parent: usize, action: &str) -> Result<Value, &'static str> {
        let document = action == "document.pick";
        let extension = action == "extension.upload";
        let Some(path) = choose(parent, true, false, (!extension).then_some(""), document)? else {
            return Ok(json!(false));
        };
        if document {
            return Ok(self
                .host
                .stage_selected_note(&path)
                .unwrap_or_else(|error| json!({"error":error.0})));
        }
        use std::os::windows::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .map_err(|_| "storage_error")?;
        let size = file.metadata().map_err(|_| "storage_error")?.len();
        if extension {
            return Ok(self
                .host
                .stage_extension("", Some(size), file)
                .unwrap_or_else(|error| json!({"error":error.0})));
        }
        let mut result = self
            .host
            .attachment_writer(Some(size))
            .and_then(|writer| writer.import(file))
            .map_err(|error| error.0)?;
        result["name"] = json!(
            path.file_name()
                .and_then(|name| name.to_str())
                .ok_or("invalid_argument")?
        );
        Ok(result)
    }
    pub fn answer(&self, action: &'static str, parent: usize, call: HostCall) {
        let input = call
            .data()
            .as_str()
            .filter(|raw| {
                raw.len()
                    <= if matches!(action, "attachment.digest" | "attachment.paste") {
                        1_398_124
                    } else {
                        24 * 1024 * 1024
                    }
            })
            .and_then(|raw| reeflat_contract::wire::decode_value(raw.as_bytes()).ok());
        if let Some(v) = input.as_ref()
            && (action == "attachment.open"
                || action == "attachment.preview"
                || action == "attachment.paste"
                || action == "attachment.pick"
                || action == "document.pick"
                || action == "extension.upload"
                || action == "difference.upload"
                || action == "application.save"
                    && matches!(v["kind"].as_str(), Some("difference" | "attachment")))
        {
            let upload = action == "difference.upload";
            let external = action == "attachment.open";
            let preview = action == "attachment.preview";
            let paste = action == "attachment.paste";
            let attachment = !upload && v["kind"] == "attachment";
            let key = v["id"].as_str().unwrap_or_default().to_owned();
            let mut state = self.transfer.lock().unwrap();
            if state.is_some() {
                call.reject("busy");
                return;
            }
            *state = Some(0);
            drop(state);
            let controls = self.clone();
            std::thread::spawn(move || {
                let result = if external {
                    controls.open_attachment(input.as_ref().unwrap())
                } else if preview {
                    let v = input.as_ref().unwrap();
                    controls
                        .host
                        .take_attachment(v["ticket"].as_str().unwrap_or_default())
                        .and_then(|reader| reader.preview(v["image"] == true))
                        .map_err(|error| error.0)
                } else if paste {
                    controls
                        .host
                        .paste_attachment(input.as_ref().unwrap())
                        .map_err(|error| error.0)
                } else if matches!(
                    action,
                    "attachment.pick" | "document.pick" | "extension.upload"
                ) {
                    controls.pick_file(parent, action)
                } else if attachment {
                    save_attachment(&controls.host, parent, input.as_ref().unwrap())
                } else {
                    controls.transfer(parent, upload, &key)
                };
                *controls.transfer.lock().unwrap() = None;
                match result {
                    Ok(v) => call.resolve(v.to_string().into()),
                    Err(code) => call.reject(code),
                }
            });
            return;
        }
        match input
            .as_ref()
            .filter(|v| v.is_object())
            .ok_or("invalid_argument")
            .and_then(|v| self.dispatch(action, parent, v))
        {
            Ok(result) => call.resolve(result.to_string().into()),
            Err(code) => call.reject(code),
        }
    }
    fn transfer(&self, parent: usize, upload: bool, key: &str) -> Result<Value, &'static str> {
        let Some(path) = choose(parent, upload, false, None, false)? else {
            return Ok(json!(false));
        };
        let progress = |offset: u64, size: u64| {
            *self.transfer.lock().unwrap() = Some(offset * 100 / size);
            unsafe { IsWindow(Some(HWND(parent as *mut _))).as_bool() }
        };
        if upload {
            let mut reply = self
                .host
                .upload_difference(&path, progress)
                .map_err(|e| e.0)?;
            reply["name"] = json!(
                path.file_name()
                    .ok_or("invalid_argument")?
                    .to_string_lossy()
            );
            Ok(reply)
        } else {
            self.host
                .save_difference(key, &path, progress)
                .map_err(|e| e.0)?;
            Ok(json!(true))
        }
    }
    fn dispatch(&self, action: &str, parent: usize, input: &Value) -> Result<Value, &'static str> {
        let invalid = "invalid_argument";
        let unavailable = "capability_unavailable";
        let text = |key: &str| input[key].as_str().ok_or(invalid);
        let profile = || ApplicationSettings::open(&self.profile).map_err(|e| e.0);
        let open = |target: &std::ffi::OsStr| crate::system::launch(target).map_err(|e| e.0);
        match action {
            "window.preferences" => {
                let change = if input == &json!({}) {
                    None
                } else {
                    Some((
                        text("state")?,
                        input["minimizeToTray"].as_bool().ok_or(invalid)?,
                        text("startupBehavior")?,
                    ))
                };
                let mut prefs = profile()?.window(change).map_err(|e| e.0)?;
                prefs["login"] = json!({"supported":false});
                return Ok(prefs);
            }
            "window.zoom" => {
                let next = if input == &json!({}) {
                    None
                } else {
                    Some((
                        text("state")?,
                        input["value"]
                            .as_u64()
                            .and_then(|v| u16::try_from(v).ok())
                            .ok_or(invalid)?,
                    ))
                };
                let prefs = profile()?.ui_zoom(next).map_err(|e| e.0)?;
                if next.is_some() {
                    notify(ZOOM)
                }
                return Ok(prefs);
            }
            "network.proxy.read" | "network.proxy.write" => {
                let mode = if action.ends_with("write") {
                    Some(text("mode")?)
                } else {
                    None
                };
                return profile()?
                    .network_proxy(mode)
                    .map(Value::String)
                    .map_err(|e| e.0);
            }
            "spaces.reveal" => open(self.space.as_os_str())?,
            "spaces.manage" => notify(CHOOSE),
            "lifecycle.startup" => {
                let safe = input["safe"].as_bool().ok_or(invalid)?;
                self.host.request_safe_mode(safe).map_err(|e| e.0)?;
                notify(if safe { SAFE } else { NORMAL })
            }
            "network.status" => return Ok(self.bindings.snapshot()),
            "api.docs" => {
                let status = self.bindings.snapshot();
                let url = status["local"]["url"].as_str().ok_or(unavailable)?;
                open(format!("{url}/api/docs").as_ref())?
            }
            "clipboard.copyLocalToken" => {
                let result = reeflat_sync::public::call(
                    &self.host.api(),
                    &Context::default(),
                    "platform.local-api.read",
                    &json!({}),
                );
                let token = result["result"]["token"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(unavailable)?;
                if !crate::supervisor::copy_text(parent as *mut _, token) {
                    return Err(unavailable);
                }
            }
            "application.open-logs" => open(self.profile.join("logs").as_os_str())?,
            "application.link" => open(
                match text("key")? {
                    "releases" => "https://github.com/Glaube-TY/Reeflat/releases",
                    "repository" => "https://github.com/Glaube-TY/Reeflat",
                    "issues" => "https://github.com/Glaube-TY/Reeflat/issues",
                    _ => return Err(invalid),
                }
                .as_ref(),
            )?,
            "account.wechat.open" => {
                let scan = self.scan.lock().unwrap();
                let uri = scan.as_deref().ok_or(unavailable)?;
                if uri != text("uri")? {
                    return Err(invalid);
                }
                open(uri.as_ref())?
            }
            "application.info" => {
                return Ok(
                    json!({"version":reeflat_contract::APP_VERSION,"arch":std::env::consts::ARCH,"system":std::env::consts::OS,
                "licenses":[["QuickJS",include_str!("../../../../crates/reeflat-runner/LICENSE.quickjs")],["fastSchema",include_str!("../../../../crates/reeflat-runner/LICENSE.fastSchema")],["Swagger UI",include_str!("../../../../crates/reeflat-sync/src/docs/LICENSE")],["Emoji",include_str!("../../../ui/messages/EMOJI_LICENSES.txt")]]}),
                );
            }
            "difference.progress" => return Ok(json!(*self.transfer.lock().unwrap())),
            "attachment.digest" => return attachment_digest(input),
            "launcher.icon" => {
                return reeflat_core::workspace::catalog::normalize_launcher_icon(
                    text("name")?,
                    text("contentBase64")?,
                )
                .map_err(|_| invalid);
            }
            "application.save" if text("kind")? == "diagnostics" => {
                let content = text("content")?;
                if content.len() > 1 << 20 {
                    return Err(invalid);
                }
                let Some(path) = choose(parent, false, true, None, false)? else {
                    return Ok(json!(false));
                };
                std::fs::write(path, content).map_err(|_| "storage_error")?;
            }
            _ => return Err(invalid),
        }
        Ok(json!(true))
    }
}
fn attachment_bytes(input: &Value) -> Result<(&str, Vec<u8>), &'static str> {
    Ok((
        attachment_name(input)?,
        attachment_content(input["contentBase64"].as_str().ok_or("invalid_argument")?)?,
    ))
}
fn attachment_name(input: &Value) -> Result<&str, &'static str> {
    let invalid = "invalid_argument";
    let name = input["name"].as_str().ok_or(invalid)?;
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.encode_utf16().count() > 255
        || name.contains("..")
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || ["COM", "LPT"].into_iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        })
    {
        return Err(invalid);
    }
    Ok(name)
}
fn attachment_digest(input: &Value) -> Result<Value, &'static str> {
    let fields = input
        .as_object()
        .filter(|fields| fields.len() == 1)
        .ok_or("invalid_argument")?;
    let bytes = attachment_content(
        fields
            .get("contentBase64")
            .and_then(Value::as_str)
            .ok_or("invalid_argument")?,
    )?;
    reeflat_contract::sha256(bytes.as_slice())
        .map(Value::String)
        .map_err(|_| "invalid_argument")
}
fn attachment_content(encoded: &str) -> Result<Vec<u8>, &'static str> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let invalid = "invalid_argument";
    if encoded.is_empty() || encoded.len() > 1_398_104 {
        return Err(invalid);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid)?;
    if bytes.is_empty() || bytes.len() > 1 << 20 {
        return Err(invalid);
    }
    Ok(bytes)
}
fn save_attachment(host: &Host, parent: usize, input: &Value) -> Result<Value, &'static str> {
    let name = attachment_name(input)?;
    let Some(path) = choose(parent, false, false, Some(name), false)? else {
        return Ok(json!(false));
    };
    let failure = "storage_error";
    let stage = path.with_file_name(format!(
        ".{}.part",
        reeflat_contract::ordered_id().map_err(|_| failure)?
    ));
    let mut output = std::fs::File::create_new(&stage).map_err(|_| failure)?;
    let result = (move || {
        if let Some(ticket) = input["ticket"].as_str() {
            host.take_attachment(ticket)
                .and_then(|mut reader| reader.copy_verified(&mut output))
                .map_err(|error| error.0)?;
        } else {
            use std::io::Write;
            output
                .write_all(&attachment_bytes(input)?.1)
                .map_err(|_| failure)?;
        }
        output.sync_all().map_err(|_| failure)
    })()
    .and_then(|_| std::fs::rename(&stage, &path).map_err(|_| failure));
    if result.is_err() {
        let _ = std::fs::remove_file(&stage);
    }
    result?;
    Ok(json!(true))
}
fn choose(
    parent: usize,
    upload: bool,
    diagnostics: bool,
    attachment: Option<&str>,
    document: bool,
) -> Result<Option<PathBuf>, &'static str> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let invalid = "invalid_argument";
    let extension = if diagnostics { w!("txt") } else { w!("zip") };
    let mut file = [0u16; 32768];
    if let Some(name) = attachment {
        for (slot, unit) in file.iter_mut().zip(name.encode_utf16()) {
            *slot = unit;
        }
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(parent as *mut _),
        lpstrDefExt: if attachment.is_some() {
            Default::default()
        } else {
            extension
        },
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: (if upload {
            OFN_FILEMUSTEXIST
        } else {
            OFN_OVERWRITEPROMPT
        }) | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_PATHMUSTEXIST,
        lpstrFilter: if document {
            w!("Markdown / Text\0*.md;*.markdown;*.txt;*.text\0")
        } else if attachment.is_some() {
            w!("*\0*.*\0")
        } else if diagnostics {
            w!("Text\0*.txt\0")
        } else {
            w!("ZIP\0*.zip\0")
        },
        ..Default::default()
    };
    if !unsafe {
        if upload {
            GetOpenFileNameW(&mut dialog)
        } else {
            GetSaveFileNameW(&mut dialog)
        }
    }
    .as_bool()
    {
        return if unsafe { CommDlgExtendedError() }.0 == 0 {
            Ok(None)
        } else {
            Err("storage_error")
        };
    }
    let path = PathBuf::from(
        String::from_utf16(&file[..file.iter().position(|c| *c == 0).ok_or(invalid)?])
            .map_err(|_| invalid)?,
    );
    if attachment.is_none()
        && !path.extension().is_some_and(|suffix| {
            suffix.eq_ignore_ascii_case(if diagnostics { "txt" } else { "zip" })
        })
    {
        return Err(invalid);
    }
    Ok(Some(path))
}

#[test]
fn attachments_accept_only_bounded_canonical_bytes_and_leaf_names() {
    assert_eq!(
        attachment_digest(&json!({"contentBase64":"YWJj"})),
        Ok(json!(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        ))
    );
    assert!(attachment_digest(&json!({"contentBase64":"YQ==","path":"a"})).is_err());
    for malformed in ["", "YQ", "YR==", "YQ==\n", "%%%="] {
        assert!(attachment_digest(&json!({"contentBase64":malformed})).is_err());
    }
    use base64::{Engine, engine::general_purpose::STANDARD};
    for name in [
        "",
        "../a",
        "..",
        "a\\b",
        "a:b",
        "com1.zip",
        "CON",
        "LPT².txt",
        "a.",
        "a ",
        "a\nb",
    ] {
        assert!(attachment_bytes(&json!({"name":name,"contentBase64":"YQ=="})).is_err());
    }
    for invalid in ["", "YQ", "YQ===", "YR==", "a!bc"] {
        assert!(attachment_bytes(&json!({"name":"a","contentBase64":invalid})).is_err());
    }
    for size in [1, 1048576, 1048577] {
        let input = json!({"name":"文件.png","contentBase64":STANDARD.encode(vec![1u8;size])});
        assert_eq!(attachment_bytes(&input).is_ok(), size <= 1048576);
        assert_eq!(
            attachment_digest(&json!({"contentBase64":input["contentBase64"]})).is_ok(),
            size <= 1048576
        );
    }
}
#[test]
fn bridge_keeps_local_credentials_native() {
    for action in ["platform.local-api.read", "platform.local-api.configure"] {
        let mut reply = json!({"ok":true,"result":{"token":"private","port":53880}});
        filter(action, &mut reply, &Mutex::default());
        assert_eq!(reply["result"], json!({"port":53880}));
    }
}
