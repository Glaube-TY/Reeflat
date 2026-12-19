#![cfg(target_os = "android")]

use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::jstring,
};
use reeflat_core::Space;
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};

static SPACE: OnceLock<Mutex<Space>> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_pluginCode(
    mut env: JNIEnv,
    _: JClass,
    directory: JString,
) -> jstring {
    let load = || -> Option<String> {
        let folder: String = env.get_string(&directory).ok()?.into();
        Some(reeflat_core::plugin::load(Path::new(&folder)).ok()?.native)
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
        .ok()
        .flatten()
        .and_then(|code| env.new_string(code).ok())
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_summary(_: JNIEnv, _: JClass) -> i64 {
    SPACE
        .get()
        .and_then(|space| space.lock().ok()?.plugin_summary().ok())
        .map(|minutes| minutes as i64)
        .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_exchange(
    mut env: JNIEnv,
    _: JClass,
    directory: JString,
    request: JString,
) -> jstring {
    let dispatch = || -> Option<String> {
        if SPACE.get().is_none() {
            let path: String = env.get_string(&directory).ok()?.into();
            let _ = SPACE.set(Mutex::new(Space::open(Path::new(&path)).ok()?));
        }
        let message: String = env.get_string(&request).ok()?.into();
        Some(SPACE.get()?.lock().ok()?.dispatch(&message))
    };
    let response = std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
        .ok()
        .flatten()
        .unwrap_or_else(|| r#"{"Err":"storage"}"#.into());
    env.new_string(response)
        .map(|text| text.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
