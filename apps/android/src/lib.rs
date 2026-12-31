#![cfg(target_os = "android")]

use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::jstring,
};
use jni::{
    JavaVM,
    objects::{GlobalRef, JByteArray, JObject, JValue},
};
use reeflat_contract::broker::{Context, SearchCalls};
use reeflat_core::workspace::ApplicationSettings;
use std::sync::{
    LazyLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
static SEARCH: LazyLock<SearchCalls> = LazyLock::new(SearchCalls::default);
static TRANSFERRING: AtomicBool = AtomicBool::new(false);
static PROGRESS: AtomicU64 = AtomicU64::new(0);
use reeflat_core::workspace::{Error, Intent, Result, Root, SecretProtector, catalog::Host};
use std::{
    os::fd::FromRawFd,
    path::Path,
    sync::{Arc, Mutex},
};

struct AndroidSecrets {
    vm: JavaVM,
    store: GlobalRef,
}
const UNAVAILABLE: Error = Error("capability_unavailable");
impl AndroidSecrets {
    fn apply(&self, method: &str, scope: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut env = self.vm.attach_current_thread().map_err(|_| UNAVAILABLE)?;
        let result = env.with_local_frame(8, |env| -> jni::errors::Result<Vec<u8>> {
            let input = env.byte_array_from_slice(bytes)?;
            let context = env.new_string(scope)?;
            let output = env
                .call_method(
                    &self.store,
                    method,
                    "([BLjava/lang/String;)[B",
                    &[JValue::Object(&input), JValue::Object(&context)],
                )?
                .l()?;
            env.convert_byte_array(JByteArray::from(output))
        });
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result.map_err(|_| UNAVAILABLE)
    }
}
impl SecretProtector for AndroidSecrets {
    fn kind(&self) -> &str {
        "android-keystore"
    }
    fn protect(&self, scope: &str, plain: &[u8]) -> Result<Vec<u8>> {
        self.apply("protect", scope, plain)
    }
    fn unprotect(&self, scope: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        self.apply("unprotect", scope, sealed)
    }
}
use serde_json::{Value, json};
struct NotificationBridge {
    name: String,
    vm: JavaVM,
    object: GlobalRef,
}
impl NotificationBridge {
    fn invoke(&self, method: &str, payload: &Value) -> Result<String> {
        let mut env = self.vm.attach_current_thread().map_err(|_| UNAVAILABLE)?;
        let outcome = env.with_local_frame(8, |env| -> jni::errors::Result<String> {
            let input = env.new_string(payload.to_string())?;
            let result = env
                .call_method(
                    &self.object,
                    method,
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&input)],
                )?
                .l()?;
            let reply = JString::from(result);
            let text = env.get_string(&reply)?;
            Ok(text.into())
        });
        if outcome.is_err() {
            let _ = env.exception_clear();
        }
        outcome.map_err(|_| UNAVAILABLE)
    }
}
impl reeflat_core::workspace::catalog::Platform for NotificationBridge {
    fn device_name(&self) -> Option<&str> {
        Some(&self.name)
    }
    fn provider_proxy(&self, target: &str) -> Result<Option<String>> {
        let reply = self.invoke("providerProxy", &json!({"target":target}))?;
        Ok((!reply.is_empty()).then_some(reply))
    }
    fn notify(&self, payload: &Value) -> Result<String> {
        self.invoke("notify", payload)
    }
    fn alarms(&self, policy: &Value, plan: &Value) -> Result<bool> {
        match self
            .invoke("schedule", &json!({"policy":policy,"plan":plan}))?
            .as_str()
        {
            "accepted" => Ok(true),
            "background" => Ok(false),
            _ => Err(UNAVAILABLE),
        }
    }
    fn supports(&self, _operation: &str) -> bool {
        false
    }
    fn select(&self, _plugin: &str, _purpose: &str) -> Result<Option<std::path::PathBuf>> {
        Err(UNAVAILABLE)
    }
    fn open_file(&self, _path: &Path, _hash: &str, _size: u64) -> Result<()> {
        Err(UNAVAILABLE)
    }
    fn dispatch(&self, _installation: &str, _operation: &str, _input: &Value) -> Result<Value> {
        Err(UNAVAILABLE)
    }
}
struct Mobile {
    root: Arc<Root>,
    path: String,
    host: Arc<Host>,
    notifications: GlobalRef,
    proxy: GlobalRef,
}
static ACTIVE: Mutex<Option<Mobile>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_open(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
    secrets: JObject,
    initialize: jni::sys::jboolean,
    notifications: JObject,
    proxy: JObject,
    name: JString,
) -> jni::sys::jboolean {
    let open = || -> Option<()> {
        let path: String = env.get_string(&path).ok()?.into();
        let store = AndroidSecrets {
            vm: env.get_java_vm().ok()?,
            store: env.new_global_ref(secrets).ok()?,
        };
        let mut active = ACTIVE.lock().ok()?;
        if active.is_some() {
            return None;
        }
        let directory = Path::new(&path);
        let intent = if initialize == 0 {
            Intent::Resume { expected: "" }
        } else {
            Intent::Blank
        };
        let root = Root::open(directory, intent, Arc::new(store)).ok()?;
        let notifications = env.new_global_ref(notifications).ok()?;
        let bridge = NotificationBridge {
            name: env.get_string(&name).ok()?.into(),
            vm: env.get_java_vm().ok()?,
            object: notifications.clone(),
        };
        let root = Arc::new(root);
        let host = reeflat_sync::platform_host(
            root.clone(),
            directory.parent()?,
            "android",
            "mobile",
            Some(Arc::new(bridge)),
        )
        .ok()?;
        let _ = reeflat_core::update::record_installation(
            directory.parent()?,
            reeflat_core::update::ANDROID_VERSION_CODE,
        );
        host.start_replication().ok()?;
        *active = Some(Mobile {
            root,
            path,
            host,
            notifications,
            proxy: env.new_global_ref(proxy).ok()?,
        });
        Some(())
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(open))
        .ok()
        .flatten()
        .is_some()
        .into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_updateControl(
    mut env: JNIEnv,
    _: JClass,
    action: JString,
    input: JString,
) -> jstring {
    let execute = || -> Option<String> {
        let operation: String = env.get_string(&action).ok()?.into();
        let payload: String = env.get_string(&input).ok()?.into();
        match operation.as_str() {
            "cancel" => return Some(SEARCH.cancel(&payload).to_string()),
            "progress" => return Some(PROGRESS.load(Ordering::Acquire).to_string()),
            "abort" => {
                TRANSFERRING.store(false, Ordering::Release);
                return Some("true".into());
            }
            _ => {}
        }
        let active = ACTIVE.lock().ok()?;
        let mobile = active.as_ref()?;
        let root = &mobile.root;
        match operation.as_str() {
            "appearance"=>Some(mobile.host.appearance_seed().ok()?.to_string()),
            "startup"=>{
                mobile.host.request_safe_mode(serde_json::from_str(&payload).ok()?).ok()?;
                Some("true".into())
            }
            "proxy"=>{
                let setting=ApplicationSettings::open(Path::new(&mobile.path).parent()?).ok()?;
                setting.network_proxy((!payload.is_empty()).then_some(payload.as_str())).ok()
            }
            "info"=>Some(json!({"version":reeflat_contract::APP_VERSION,"arch":std::env::consts::ARCH,"system":"android",
                "licenses":[["QuickJS",include_str!("../../../crates/reeflat-runner/LICENSE.quickjs")],["fastSchema",include_str!("../../../crates/reeflat-runner/LICENSE.fastSchema")],["Emoji",include_str!("../../ui/messages/EMOJI_LICENSES.txt")]]}).to_string()),
            "paste"=>{
                if payload.len()>1_398_124{return None;}
                let host=mobile.host.clone();
                drop(active);
                Some(host.paste_attachment(&serde_json::from_str(&payload).ok()?).ok()?.to_string())
            }
            "preview"=>{
                let input:Value=serde_json::from_str(&payload).ok()?;
                let reader=mobile.host.take_attachment(input["ticket"].as_str()?).ok()?;
                drop(active);
                Some(reader.preview(input["image"]==true).ok()?.to_string())
            }
            "attachment"|"document"|"extension"=>{
                use std::os::fd::BorrowedFd;
                let request:Value=serde_json::from_str(&payload).ok()?;
                let fd=i32::try_from(request["descriptor"].as_u64()?).ok()?;
                let mut file=std::fs::File::from(unsafe{BorrowedFd::borrow_raw(fd)}.try_clone_to_owned().ok()?);
                let host=mobile.host.clone();
                drop(active);
                let length=match request.get("size"){
                    Some(value)=>Some(reeflat_core::workspace::attachment_length(value.as_str()?)?),
                    None=>None,
                };
                if operation=="document" || operation=="extension" {
                    let staged=if operation=="extension" {
                        host.stage_extension("",length,file)
                    }else{
                        host.stage_note(request["name"].as_str()?,length,file)
                    };
                    return Some(staged.unwrap_or_else(|error|serde_json::json!({"error":error.0})).to_string());
                }
                if let Some(ticket)=request["ticket"].as_str(){
                    let mut reader=host.take_attachment(ticket).ok()?;
                    if let Some(name)=request["open"].as_str()&&!reader.can_open(name){return None}
                    reader.copy_verified(&mut file).ok()?;
                    if file.metadata().ok()?.is_file(){file.sync_all().ok()?}
                    Some("true".into())
                }else{
                    Some(host.attachment_writer(length).ok()?.import(file).ok()?.to_string())
                }
            }
            "import"|"export"=>{
                let request:Value=serde_json::from_str(&payload).ok()?;
                let path=Path::new(request["file"].as_str()?);
                let host=mobile.host.clone();
                drop(active);
                PROGRESS.store(0,Ordering::Release);
                TRANSFERRING.store(true,Ordering::Release);
                let progress=|offset:u64,size:u64|{
                    PROGRESS.store(offset.saturating_mul(100)/size.max(1),Ordering::Release);
                    TRANSFERRING.load(Ordering::Acquire)
                };
                if operation=="import"{
                    Some(host.upload_difference(path,progress).ok()?.to_string())
                }else{
                    host.save_difference(request["id"].as_str()?,path,progress).ok()?;
                    Some("true".into())
                }
            }
            "read" | "configure" | "record" => {
                let settings = Path::new(&mobile.path).parent()?;
                let result = reeflat_core::workspace::installation_updates(
                    settings,
                    &operation,
                    payload.as_bytes(),
                )
                .ok()?;
                Some(result.to_string())
            }
            "configured" => Some(reeflat_core::update::RELEASE_ROOT_KEY.is_some().to_string()),
            "validate-stable" | "validate-preview" => {
                let candidate=reeflat_core::update::Update::release(payload.as_bytes(),operation.strip_prefix("validate-")?, Path::new(&mobile.path).parent()?,true).ok()?;
                Some(candidate.offer().to_string())
            }
            "prepare" => {
                if root.gate.drain(&Context::default()).is_err() {
                    return Some("update_drain_timeout".into());
                }
                if let Err(error) = root.ensure_pre_update(&payload) {
                    root.gate.release();
                    return Some(match error.0 {
                        "insufficient_storage" => "insufficient_storage",
                        _ => "update_snapshot_failed",
                    }.into());
                }
                Some(String::new())
            }
            "release" => {
                root.gate.release();
                Some(String::new())
            }
            "confirm" => {
                let (outcome,protection)=mobile.host.confirm_update()?;
                Some(serde_json::json!({"outcome":outcome,"protection":protection}).to_string())
            }
            _ => None,
        }
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(execute))
        .ok()
        .flatten()
        .and_then(|reply| env.new_string(reply).ok())
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_close(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let path: String = env.get_string(&path).ok()?.into();
        let mut active = ACTIVE.lock().ok()?;
        if let Some(owner) = active.take_if(|a| a.path == path) {
            owner.host.close()
        }
        Some(())
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_importDocument(
    env: JNIEnv,
    _: JClass,
    fd: i32,
) -> jstring {
    if fd < 0 {
        return std::ptr::null_mut();
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ACTIVE.lock().ok()?.as_ref()?;
        reeflat_contract::sha256(file).ok()
    }))
    .ok()
    .flatten()
    .and_then(|digest| env.new_string(digest).ok())
    .map(|value| value.into_raw())
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_launcherIcon(
    mut env: JNIEnv,
    _: JClass,
    name: JString,
    encoded: JString,
) -> jstring {
    let normalize = || -> Option<String> {
        let name: String = env.get_string(&name).ok()?.into();
        let encoded: String = env.get_string(&encoded).ok()?.into();
        Some(
            reeflat_core::workspace::catalog::normalize_launcher_icon(&name, &encoded)
                .ok()?
                .to_string(),
        )
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(normalize))
        .ok()
        .flatten()
        .and_then(|s| env.new_string(s).ok())
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_notification(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
    kind: JString,
    encoded: JString,
) -> jstring {
    let dispatch = || -> Option<String> {
        let path: String = env.get_string(&path).ok()?.into();
        let kind: String = env.get_string(&kind).ok()?.into();
        let encoded: String = env.get_string(&encoded).ok()?.into();
        let active = ACTIVE.lock().ok()?;
        let owner = active.as_ref().filter(|owner| owner.path == path)?;
        let route = match kind.as_str() {
            "handoff" => {
                let records = serde_json::from_str(&encoded).ok()?;
                owner.host.android_alarm_reconcile(&records).ok()?;
                return Some("true".into());
            }
            "alarm" => {
                let receipt = serde_json::from_str(&encoded).ok()?;
                owner.host.android_alarm_click(&receipt).ok()?
            }
            "foreground" => owner.host.android_notification_click(&encoded).ok()?,
            _ => return None,
        };
        Some(route.to_string())
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
        .ok()
        .flatten()
        .and_then(|route| env.new_string(route).ok())
        .map(|route| route.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_exchange(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
    request: JString,
) -> jstring {
    let dispatch = || -> Option<String> {
        let path: String = env.get_string(&path).ok()?.into();
        let packet: String = env.get_string(&request).ok()?.into();
        let active = ACTIVE.lock().ok()?;
        let owner = active.as_ref().filter(|a| a.path == path)?;
        let command = reeflat_contract::wire::decode_value(packet.as_bytes()).ok()?;
        let exchange = |host: &Host| {
            let search = SEARCH.begin(&Context::default(), packet.as_bytes()).ok()?;
            Some(host.api().handle_frame(&search.context, packet.as_bytes()))
        };
        if command["operationId"] == "platform.views.invoke"
            && command["input"]["operationId"] == "capsules/open-note"
        {
            let host = owner.host.clone();
            drop(active);
            return serde_json::to_string(&exchange(&host)?).ok();
        }
        let reply = exchange(&owner.host)?;
        if command["operationId"] == "system.environment" {
            for (object, method) in [
                (&owner.proxy, "networkGeneration"),
                (&owner.notifications, "alarmStatus"),
            ] {
                env.call_method(object, method, "()Ljava/lang/String;", &[])
                    .ok()?;
            }
        }
        serde_json::to_string(&reply).ok()
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
        .ok()
        .flatten()
        .and_then(|reply| env.new_string(reply).ok())
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
