use reeflat_core::workspace::catalog::Package;
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::{self, Read},
    process::ExitCode,
};
mod picture;
mod theme;

type Issue = (&'static str, String);
type Checked<T> = Result<T, Issue>;
fn check(valid: bool, code: &'static str, path: &str) -> Checked<()> {
    valid.then_some(()).ok_or_else(|| (code, path.to_owned()))
}
fn read(path: &str) -> Checked<Vec<u8>> {
    let error = |_| ("unreadable_package", "package.zip".into());
    let input: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).map_err(error)?)
    };
    let mut bytes = Vec::new();
    input
        .take((4 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    check(bytes.len() <= 4 << 20, "package_too_large", "package.zip")?;
    Ok(bytes)
}
fn parse(bytes: &[u8]) -> Checked<Package> {
    Package::inspect(bytes).map_err(|e| (e.0, "plugin.json".into()))
}
fn version(p: &Package) -> Checked<semver::Version> {
    semver::Version::parse(p.descriptor()["version"].as_str().unwrap_or_default())
        .map_err(|_| ("invalid_version", "version".into()))
}
fn market(p: &Package, display: &mut Value) -> Checked<()> {
    let m = p.descriptor();
    for key in ["url", "author", "description", "readme", "appIcon"] {
        check(!m[key].is_null(), "missing_metadata", key)?;
    }
    check(
        m["author"].as_str().unwrap().chars().count() <= 80,
        "invalid_author",
        "author",
    )?;
    for language in ["en", "zh"] {
        check(
            m["description"][language].as_str().unwrap().len() <= 512,
            "description_too_long",
            &format!("description.{language}"),
        )?;
    }
    check(
        version(p)? != semver::Version::new(0, 0, 0),
        "invalid_version",
        "version",
    )?;
    check(m["views"] == json!([]), "unsupported_view", "views")?;
    for path in m["readme"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
    {
        display[path] = m["files"][path].clone();
    }
    for field in ["appIcon", "preview"] {
        if let Some(path) = m[field].as_str() {
            let icon = field == "appIcon";
            check(
                !icon || path.ends_with(".png") || path.ends_with(".webp"),
                "invalid_icon",
                path,
            )?;
            let (width, height) = picture::dimensions(p.resource(path).unwrap(), icon)
                .map_err(|code| (code, path.to_owned()))?;
            display[path] = m["files"][path].clone();
            display[path]["width"] = json!(width);
            display[path]["height"] = json!(height);
        }
    }
    if m["runtime"] == "static" {
        theme::validate(p)?;
    }
    Ok(())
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
            _ if package.is_none() && (arg == "-" || !arg.starts_with('-')) => package = Some(arg),
            _ => return Err(usage),
        }
    }
    let bytes = read(package.as_deref().unwrap_or("-"))?;
    report["packageSha256"] = json!(reeflat_contract::sha256(bytes.as_slice()).unwrap());
    let p = parse(&bytes)?;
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
        market(&p, &mut report["display"])?;
    }
    let old = previous
        .map(|path| {
            read(&path)
                .and_then(|bytes| parse(&bytes))
                .map_err(|(code, _)| (code, "previous".into()))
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
                "invalid_arguments" => "verifier [--market] [--previous old.zip] [package.zip|-]",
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
