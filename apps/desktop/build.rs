#[cfg(windows)]
use std::{env, fs, path::PathBuf, process::Command};

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=reeflat.ico");
    println!("cargo:rerun-if-changed=reeflat.rc");
    println!("cargo:rerun-if-changed=reeflat.manifest");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split('-').next().unwrap().replace('.', ",");
    println!("cargo:rustc-check-cfg=cfg(reeflat_release)");
    let release = env::var("PROFILE").unwrap() == "release";
    for name in [
        "REEFLAT_PREVIEW_ISSUER",
        "REEFLAT_PREVIEW_ROOT",
        "REEFLAT_MARKET_PREVIEW_PORT",
        "REEFLAT_MARKET_PREVIEW_ROOT",
        "REEFLAT_SPACE",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        assert!(
            !release || env::var_os(name).is_none(),
            "development override in release"
        );
    }
    let name = if release {
        println!("cargo:rustc-cfg=reeflat_release");
        "Reeflat"
    } else {
        "ReeflatDev"
    };
    let source = output.join("reeflat.rc");
    let resource = output.join("reeflat.res");
    let script = include_str!("reeflat.rc")
        .replace("@numbers@", &numbers)
        .replace("@version@", version)
        .replace("@name@", name);
    fs::write(&source, script).unwrap();
    let compiler = find_msvc_tools::find_windows_sdk(&env::var("TARGET").unwrap())
        .and_then(|sdk| {
            sdk.path()
                .map(|dir| dir.join("rc.exe"))
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(compiler)
        .args(["/nologo", "/I", env!("CARGO_MANIFEST_DIR"), "/fo"])
        .arg(&resource)
        .arg(source)
        .status()
        .expect("Windows SDK resource compiler required");
    assert!(status.success(), "Windows resource compilation failed");
    println!("cargo:rustc-link-arg=/MANIFEST:NO");
    println!("cargo:rustc-link-arg={}", resource.display());
}
