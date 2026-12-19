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
