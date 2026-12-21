use std::env;

fn main() {
    for path in [
        "crates/reeflat-runner/quickjs.wasm.gz",
        "plugins/notes",
        "plugins/tasks",
        "plugins/accounting",
        "plugins/calendar",
        "plugins/capsules",
        "plugins/journal",
        "plugins/files",
        "plugins/launcher",
        "plugins/assistant",
        "sdk/plugin",
        "packages/contracts",
        "packages/markdown/src",
        "tools/services/build.mjs",
        "tools/services/package.json",
        "tools/services/package-lock.json",
    ] {
        println!("cargo:rerun-if-changed=../../{path}");
    }
    assert!(
        std::process::Command::new("node")
            .arg("../../tools/services/build.mjs")
            .arg(env::var_os("OUT_DIR").unwrap())
            .status()
            .expect("build builtin services")
            .success()
    );
}
