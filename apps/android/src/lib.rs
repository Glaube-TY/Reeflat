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
use reeflat_contract::broker::Context;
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
    fn notify(&self, payload: &Value) -> Result<String> {
        self.invoke("notify", payload)
    }
    fn alarms(&self, policy: &Value, plan: &Value) -> Result<()> {
        if self.invoke("schedule", &json!({"policy":policy,"plan":plan}))? == "accepted" {
            Ok(())
        } else {
            Err(UNAVAILABLE)
        }
    }
    fn supports(&self, _operation: &str) -> bool {
        false
    }
    fn select(&self, _plugin: &str, _purpose: &str) -> Result<Option<std::path::PathBuf>> {
        Err(UNAVAILABLE)
    }
    fn open_file(&self, _path: &Path, _hash: &str, _size: usize) -> Result<()> {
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
        let root = Root::open(
            directory,
            if initialize != 0 {
                Intent::Create
            } else {
                Intent::Resume { expected: "" }
            },
            Arc::new(store),
        )
        .ok()?;
        let notifications = env.new_global_ref(notifications).ok()?;
        let bridge = NotificationBridge {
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
        let _ = host.start_replication();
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
        let active = ACTIVE.lock().ok()?;
        let mobile = active.as_ref()?;
        let root = &mobile.root;
        match operation.as_str() {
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
            "validate-stable" | "validate-preview" => {
                reeflat_core::update::manifest::parse(
                    payload.as_bytes(),
                    operation.strip_prefix("validate-")?,
                )?;
                Some(String::new())
            }
            "prepare" => {
                if root.gate.drain(&Context::default()).is_err() {
                    return Some("update_drain_timeout".into());
                }
                if root.ensure_pre_update(&payload).is_err() {
                    root.gate.release();
                    return Some("update_snapshot_failed".into());
                }
                Some(String::new())
            }
            "release" => {
                root.gate.release();
                Some(String::new())
            }
            "confirm" => {
                root.release_pre_update(true, false).ok()?;
                Some("verified".into())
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
        let reply = owner
            .host
            .api()
            .handle_frame(&Context::default(), packet.as_bytes());
        let command = reeflat_contract::wire::decode_value(packet.as_bytes()).ok()?;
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
