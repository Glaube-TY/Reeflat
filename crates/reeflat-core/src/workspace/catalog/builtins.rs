use super::*;

fn bundle(mut manifest: Value, files: &[(&str, &[u8])]) -> Result<Package> {
    let mut encoded = json!({});
    for &(name, bytes) in files {
        manifest["files"][name] = json!({"size":bytes.len(),"sha256":digest(bytes)});
        encoded[name] = json!(STANDARD.encode(bytes));
    }
    Package::builtin(canonical(&json!({"manifest":manifest,"files":encoded}))?.as_bytes())
}

pub fn builtin_packages() -> Result<Vec<Package>> {
    let theme: Value = serde_json::from_str(include_str!(
        "../../../../../themes/kestrel-web/plugin.json"
    ))?;
    let resources: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/theme.rs"));
    let mut welcome = json!({"version":"1.0.0","maxInstances":null,"operations":[],"providedApis":[],"apiDependencies":[],"configuration":[],"intervals":[],"storage":null});
    for document in [
        include_str!("../../../../../plugins/welcome/plugin.json"),
        include_str!("../../../../../plugins/welcome/manifest/views.json"),
    ] {
        welcome
            .as_object_mut()
            .unwrap()
            .extend(serde_json::from_str::<serde_json::Map<String, Value>>(
                document,
            )?);
    }
    let entry = include_str!("../../../../../plugins/welcome/src/main.js").replace(
        "import { registerView } from '@reeflat/plugin';",
        "const { registerView } = reeflat;",
    );
    let files = &[
        ("main.js", entry.as_bytes()),
        (
            "assets/app-icon.webp",
            include_bytes!("../../../../../plugins/welcome/assets/app-icon.webp").as_slice(),
        ),
    ];
    macro_rules! service {
        ($key:literal, $service:expr) => {
            bundle(
                serde_json::from_str($service.manifest)?,
                &[
                    ("main.js", $service.source.as_bytes()),
                    (
                        "assets/app-icon.webp",
                        include_bytes!(concat!(
                            "../../../../../plugins/",
                            $key,
                            "/assets/app-icon.webp"
                        )),
                    ),
                    (
                        "THIRD_PARTY_NOTICES.txt",
                        include_bytes!(concat!(
                            "../../../../../plugins/",
                            $key,
                            "/THIRD_PARTY_NOTICES.txt"
                        )),
                    ),
                    (
                        "i18n/zh.json",
                        include_bytes!(concat!("../../../../../plugins/", $key, "/i18n/zh.json")),
                    ),
                    (
                        "i18n/en.json",
                        include_bytes!(concat!("../../../../../plugins/", $key, "/i18n/en.json")),
                    ),
                ],
            )?
        };
    }
    Ok(vec![
        bundle(theme, resources)?,
        bundle(welcome, files)?,
        service!("notes", reeflat_runner::NOTES),
        service!("tasks", reeflat_runner::TASKS),
    ])
}

#[test]
fn admitted_packages() {
    let packages = builtin_packages().unwrap();
    for package in &packages {
        compatible(&package.manifest).unwrap();
    }
    for bundle in &packages[2..] {
        assert!(bundle.service(false).unwrap().is_some());
    }
    assert_eq!(packages[1].manifest["views"][0]["maxInstances"], 1);
}
