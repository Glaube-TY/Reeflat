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
    pub fn answer(&self, action: &str, parent: usize, call: HostCall) {
        let input = call
            .data()
            .as_str()
            .filter(|raw| raw.len() <= 24 * 1024 * 1024)
            .and_then(|raw| reeflat_contract::wire::decode_value(raw.as_bytes()).ok());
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
            "application.save" => return save(parent, text("kind")?, text("content")?),
            _ => return Err(invalid),
        }
        Ok(json!(true))
    }
}
fn save(parent: usize, kind: &str, content: &str) -> Result<Value, &'static str> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use windows::Win32::UI::Controls::Dialogs::*;
    let invalid = "invalid_argument";
    let (extension, bytes) = match kind {
        "diagnostics" if content.len() <= 1024 * 1024 => (w!("txt"), content.as_bytes().to_vec()),
        "difference" => {
            let archive = STANDARD.decode(content).map_err(|_| invalid)?;
            if !archive.starts_with(b"PK") {
                return Err(invalid);
            }
            (w!("zip"), archive)
        }
        _ => return Err(invalid),
    };
    let mut file = [0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(parent as *mut _),
        lpstrDefExt: extension,
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut dialog) }.as_bool() {
        return Ok(json!(false));
    }
    let path = PathBuf::from(
        String::from_utf16(&file[..file.iter().position(|c| *c == 0).ok_or(invalid)?])
            .map_err(|_| invalid)?,
    );
    if !path.extension().is_some_and(|suffix| {
        suffix.eq_ignore_ascii_case(if kind == "diagnostics" { "txt" } else { "zip" })
    }) {
        return Err(invalid);
    }
    std::fs::write(path, bytes).map_err(|_| "storage_error")?;
    Ok(json!(true))
}

#[test]
fn bridge_keeps_local_credentials_native() {
    for action in ["platform.local-api.read", "platform.local-api.configure"] {
        let mut reply = json!({"ok":true,"result":{"token":"private","port":53880}});
        filter(action, &mut reply, &Mutex::default());
        assert_eq!(reply["result"], json!({"port":53880}));
    }
}
