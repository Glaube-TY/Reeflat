use reeflat_core::workspace::catalog::Package;
use serde_json::{Value, json};
use std::{env, path::Path, process::ExitCode};

type Issue = (&'static str, String);
type Checked<T> = Result<T, Issue>;
fn check(valid: bool, code: &'static str, path: &str) -> Checked<()> {
    valid.then_some(()).ok_or_else(|| (code, path.to_owned()))
}
fn version(p: &Package) -> Checked<semver::Version> {
    semver::Version::parse(p.descriptor()["version"].as_str().unwrap_or_default())
        .map_err(|_| ("invalid_version", "version".into()))
}
fn run(report: &mut Value) -> Checked<()> {
    let mut args = env::args().skip(1);
    let mut strict = false;
    let mut previous = None;
    let mut package = None;
    let usage = ("invalid_arguments", "arguments".to_owned());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--market" if !strict => strict = true,
            "--previous" if previous.is_none() => {
                previous = Some(
                    args.next()
                        .filter(|s| !s.starts_with('-'))
                        .ok_or_else(|| usage.clone())?,
                )
            }
            _ if package.is_none() && !arg.starts_with('-') => package = Some(arg),
            _ => return Err(usage),
        }
    }
    let path = package.ok_or(usage)?;
    let mut hash = None;
    let checked = Package::open_report(Path::new(&path), strict, &mut hash);
    report["packageSha256"] = json!(hash);
    let p = checked.map_err(|error| {
        let field = match error.0 {
            "unreadable_package" | "market_package_quota" | "invalid_plugin_package" => {
                "package.zip"
            }
            "entry_script_too_large" => "entry",
            "unsupported_view" => "views",
            "invalid_icon" => "appIcon",
            _ => "plugin.json",
        };
        (error.0, field.into())
    })?;
    let m = p.descriptor();
    report["kind"] = json!(if m["runtime"] == "static" {
        "theme"
    } else {
        "plugin"
    });
    for key in [
        "key",
        "version",
        "minAppVersion",
        "requiredFeatures",
        "name",
        "url",
        "author",
        "description",
        "appIcon",
        "preview",
        "readme",
    ] {
        if let Some(value) = m.get(key) {
            report[key] = value.clone();
        }
    }
    if strict {
        report["display"] = p.display().clone();
        report["position"] = p.positions().clone();
    }
    report["appearanceBytes"] = json!(p.appearance_bytes);
    let old = previous
        .map(|path| {
            Package::open(Path::new(&path), strict).map_err(|error| (error.0, "previous".into()))
        })
        .transpose()?;
    if let Some(ref old) = old {
        check(
            p.key() == old.key() && version(&p)? > version(old)?,
            "invalid_upgrade",
            "version",
        )?;
    }
    p.check_installation(old.as_ref())
        .map_err(|e| (e.0, "plugin.json".into()))?;
    Ok(())
}
fn main() -> ExitCode {
    let mut report = json!({"ok":false,"verifierVersion":env!("CARGO_PKG_VERSION"),"features":Package::supported_features(),
        "packageSha256":null,"kind":null,"key":null,"version":null,"minAppVersion":null,"requiredFeatures":[],"display":{},"diagnostics":[]});
    let status = match run(&mut report) {
        Ok(()) => {
            report["ok"] = json!(true);
            ExitCode::SUCCESS
        }
        Err((code, path)) => {
            let message = match code {
                "invalid_arguments" => "verifier [--market] [--previous old.zip] package.zip",
                "market_package_quota" => {
                    "Public packages must be at most 64 MiB. Request a manual review from the marketplace maintainers or verify a private package without --market."
                }
                "entry_script_too_large" => {
                    "The executable entry exceeds the 1 MiB mobile script budget. Move static resources out of JavaScript."
                }
                "invalid_upgrade" | "conflict" => {
                    "Keep the same extension and contracts, and increase its version."
                }
                "missing_metadata" => "Provide this market field.",
                "unsupported_view" => "Third-party views are unavailable.",
                "capability_unavailable" => "Check the service script and its registrations.",
                "invalid_plugin_package" => "Check archive structure, paths, sizes and hashes.",
                _ => "Check this value against the extension format and resource limits.",
            };
            report["diagnostics"] = json!([{"code":code,"path":path,"message":message}]);
            ExitCode::FAILURE
        }
    };
    println!("{report}");
    status
}
