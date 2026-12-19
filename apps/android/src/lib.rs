#![cfg(target_os = "android")]

use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::jstring,
};
use reeflat_core::Space;
use reeflat_sync::{Config, Engine};
use std::os::fd::FromRawFd;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

static SPACE: OnceLock<Arc<Engine>> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_specimen(
    _env: JNIEnv,
    _: JClass,
) -> jstring {
    #[cfg(feature = "adapter-proof")]
    return _env
        .new_string(include_str!("../../ui/dist/guest/bundle.js"))
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut());
    #[cfg(not(feature = "adapter-proof"))]
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_isolate(
    _: JNIEnv,
    _: JClass,
) -> jni::sys::jboolean {
    #[cfg(feature = "adapter-proof")]
    return std::panic::catch_unwind(reeflat_runner::verify_isolation)
        .unwrap_or(false)
        .into();
    #[cfg(not(feature = "adapter-proof"))]
    0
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
        SPACE.get()?.import(file).ok()
    }))
    .ok()
    .flatten()
    .and_then(|digest| env.new_string(digest).ok())
    .map(|value| value.into_raw())
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_reeflat_mobile_MainActivity_extension(
    mut env: JNIEnv,
    _: JClass,
    directory: JString,
    request: JString,
) -> jstring {
    let dispatch = || -> Option<String> {
        let folder: String = env.get_string(&directory).ok()?.into();
        let packet: String = env.get_string(&request).ok()?.into();
        let path = Path::new(&folder);
        if packet == "close" {
            reeflat_core::workspace::catalog::suspend(path, "mobile");
            return None;
        }
        reeflat_core::workspace::catalog::exchange(path, "mobile", packet.as_bytes())
            .ok()
            .map(|reply| reply.to_string())
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
        .ok()
        .flatten()
        .and_then(|reply| env.new_string(reply).ok())
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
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
            let directory = Path::new(&path);
            let config = Config::private_file(&directory.parent()?.join("hub.json")).ok()?;
            let _ = SPACE.set(Engine::start(Space::open(directory).ok()?, config).ok()?);
        }
        let message: String = env.get_string(&request).ok()?.into();
        Some(SPACE.get()?.dispatch(&message))
    };
    let response = std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
        .ok()
        .flatten()
        .unwrap_or_else(|| r#"{"Err":"storage"}"#.into());
    env.new_string(response)
        .map(|text| text.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
