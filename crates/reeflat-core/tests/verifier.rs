use image::{DynamicImage, ImageFormat};
use reeflat_core::workspace::catalog::Package;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
    process::Command,
};

fn picture(format: ImageFormat, w: u32, h: u32) -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(w, h)
        .write_to(&mut encoded, format)
        .unwrap();
    encoded.into_inner()
}
fn archive(mut m: Value, files: &BTreeMap<&str, Vec<u8>>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (&name, bytes) in files {
        m["files"][name] = json!({"size":bytes.len(),"sha256":reeflat_contract::sha256(bytes.as_slice()).unwrap()});
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.start_file("plugin.json", options).unwrap();
    writer.write_all(&serde_json::to_vec(&m).unwrap()).unwrap();
    writer.finish().unwrap().into_inner()
}
fn verdict(name: &str, zip: &[u8], previous: Option<&std::path::Path>, expected: &str) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_verifier"));
    command.arg("--market");
    if let Some(path) = previous {
        command.arg("--previous").arg(path);
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("package.zip");
    std::fs::write(&path, zip).unwrap();
    let output = command.arg(&path).output().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), zip);
    assert_eq!(directory.path().read_dir().unwrap().count(), 1);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    println!(
        "VERDICT {}",
        json!({"case":name,"exit":output.status.code(),"report":report})
    );
    assert_eq!(report["ok"], expected.is_empty(), "{name}: {report}");
    if previous.is_none() {
        let host = Package::open(&path, true).and_then(|p| p.check_installation(None));
        assert_eq!(host.err().map_or("", |e| e.0), expected, "{name}");
        if expected.is_empty() {
            for (key, item) in report["display"].as_object().unwrap() {
                let extent = &report["position"][key];
                let offset = extent["offset"].as_u64().unwrap() as usize;
                let length = extent["compressedSize"].as_u64().unwrap() as usize;
                assert_eq!(extent["method"], 0);
                assert_eq!(item["size"], length);
                assert_eq!(
                    item["sha256"],
                    reeflat_contract::sha256(&zip[offset..offset + length]).unwrap()
                );
            }
        }
    }
    assert_eq!(output.status.success(), expected.is_empty());
    assert_eq!(
        report["packageSha256"],
        reeflat_contract::sha256(zip).unwrap()
    );
    assert_eq!(
        report["diagnostics"][0]["code"]
            .as_str()
            .unwrap_or_default(),
        expected,
        "{name}: {report}"
    );
}

#[test]
fn marketplace_vectors() {
    let m = json!({"key":"example","format":1,"version":"1.0.0","minAppVersion":"0.0.1",
        "name":{"en":"Example","zh":"示例"},"description":{"en":"Example","zh":"示例"},
        "url":"https://github.com/example/test","author":"Example","readme":{"default":"README.md"},"appIcon":"icon.png",
        "runtime":"none","entry":null,"maxInstances":null,"operations":[],"providedApis":[],"apiDependencies":[],
        "dependencies":[],"views":[],"configuration":[],"intervals":[],"storage":null,"defaultViewKey":null});
    let files = BTreeMap::from([
        ("README.md", b"Example".to_vec()),
        ("icon.png", picture(ImageFormat::Png, 128, 128)),
    ]);
    let base = archive(m.clone(), &files);
    verdict("declarative", &base, None, "");
    let central = base
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    for (case, field, patch) in [
        ("local-name", 30, b'x'),
        ("overlap", central + 42, 1),
        ("link", central + 41, 0xa0),
        ("method", central + 10, 8),
    ] {
        let mut malformed = base.clone();
        malformed[field] = patch;
        verdict(case, &malformed, None, "invalid_plugin_package");
    }
    let mut corrupt = base.clone();
    corrupt[30 + "README.md".len()] ^= 1;
    verdict("crc", &corrupt, None, "invalid_plugin_package");
    for (offset, name) in [(28, "extra"), (23, "bomb")] {
        let mut malformed = base.clone();
        malformed[offset] = 255;
        if offset == 23 {
            let central = malformed
                .windows(4)
                .position(|w| w == b"PK\x01\x02")
                .unwrap();
            malformed[central + 25] = 255;
        }
        verdict(name, &malformed, None, "invalid_plugin_package");
    }
    for path in ["../escape", "readme.md"] {
        let mut bad = files.clone();
        bad.insert(path, vec![1]);
        verdict(
            path,
            &archive(m.clone(), &bad),
            None,
            "invalid_plugin_package",
        );
    }
    let run = |label: &str, patch: Value, extra: &[(&str, Vec<u8>)], code: &str| {
        let mut manifest = m.clone();
        manifest
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let mut members = files.clone();
        members.extend(extra.iter().cloned());
        verdict(label, &archive(manifest, &members), None, code);
    };
    for key in [
        "reeflat-default",
        "kestrel-web",
        "reeflat-linear",
        "welcome",
        "notes",
        "tasks",
        "launcher",
        "files",
        "calendar",
        "accounting",
        "journal",
        "capsules",
        "assistant",
    ] {
        run(key, json!({"key":key}), &[], "reserved_key");
    }
    run(
        "platform",
        json!({"key":"platform"}),
        &[],
        "invalid_plugin_declaration",
    );
    for key in ["author", "readme", "url", "appIcon", "description"] {
        let mut missing = m.clone();
        missing.as_object_mut().unwrap().remove(key);
        verdict(key, &archive(missing, &files), None, "missing_metadata");
    }
    run(
        "bidi",
        json!({"author":"a\u{202e}b"}),
        &[],
        "invalid_plugin_declaration",
    );
    run(
        "link",
        json!({"url":"https://github.com/example/test/more"}),
        &[],
        "invalid_plugin_declaration",
    );
    run(
        "description-size",
        json!({"description":{"zh":"字".repeat(171),"en":"Example"}}),
        &[],
        "description_too_long",
    );
    run(
        "zero-version",
        json!({"version":"0.0.0"}),
        &[],
        "invalid_version",
    );
    run(
        "version",
        json!({"minAppVersion":"9.0.0"}),
        &[],
        "app_version_too_low",
    );
    run(
        "readme-nul",
        json!({}),
        &[("README.md", vec![0])],
        "invalid_plugin_declaration",
    );
    run(
        "view",
        json!({"defaultViewKey":"main","views":[{"key":"main","title":m["name"],"kind":"component","role":"primary","hosts":["desktopCanvas"],"preferredWidth":0.5,"preferredHeight":0.5,"maxInstances":null,"iconKey":"home"}]}),
        &[],
        "unsupported_view",
    );
    run(
        "icon-svg",
        json!({"appIcon":"icon.svg"}),
        &[("icon.svg", b"<svg/>".to_vec())],
        "invalid_icon",
    );
    for (w, h) in [(128, 129), (127, 127), (513, 513)] {
        run(
            &format!("icon-{w}-{h}"),
            json!({}),
            &[("icon.png", picture(ImageFormat::Png, w, h))],
            "image_dimensions",
        );
    }
    let gps = b"II*\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0";
    for tag in [b"eXIf", b"acTL", b"fcTL", b"fdAT"] {
        let mut png = files["icon.png"].clone();
        png.splice(
            33..33,
            [&(gps.len() as u32).to_be_bytes()[..], tag, gps, &[0; 4]].concat(),
        );
        run(
            std::str::from_utf8(tag).unwrap(),
            json!({}),
            &[("icon.png", png)],
            "unsafe_image",
        );
    }
    let webp = picture(ImageFormat::WebP, 128, 128);
    let jpeg = picture(ImageFormat::Jpeg, 256, 128);
    run(
        "webp-jpeg",
        json!({"appIcon":"icon.webp","preview":"preview.jpg"}),
        &[("icon.webp", webp.clone()), ("preview.jpg", jpeg.clone())],
        "",
    );
    for tag in [b"EXIF", b"ANIM", b"ANMF"] {
        let mut bytes = webp.clone();
        bytes.extend(tag);
        bytes.extend((gps.len() as u32).to_le_bytes());
        bytes.extend(gps);
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        run(
            std::str::from_utf8(tag).unwrap(),
            json!({"appIcon":"icon.webp"}),
            &[("icon.webp", bytes)],
            "unsafe_image",
        );
    }
    let mut tagged = jpeg;
    tagged.splice(
        2..2,
        [
            &[255, 225][..],
            &((gps.len() + 8) as u16).to_be_bytes(),
            b"Exif\0\0",
            gps,
        ]
        .concat(),
    );
    run(
        "jpeg-gps",
        json!({"preview":"image.jpg"}),
        &[("image.jpg", tagged)],
        "unsafe_image",
    );
    let style = ":root{--rf-accent:#123456}";
    let theme = |name: &str, key: &str, css: &str, svg: &str, code: &str| {
        run(
            name,
            json!({"runtime":"static","appearance":{"entry":"entry.css","resources":["entry.css","icon.svg"],"icons":{(key):"icon.svg"}}}),
            &[
                ("entry.css", css.as_bytes().to_vec()),
                ("icon.svg", svg.as_bytes().to_vec()),
            ],
            code,
        )
    };
    theme("light", "reeflat-add", style, "<svg/>", "");
    theme("icon-key", "unknown", style, "<svg/>", "unknown_icon");
    theme(
        "unsafe-svg",
        "reeflat-add",
        style,
        "<svg onclick='run()'/>",
        "invalid_svg",
    );
    for (label, css) in [
        ("import", "@import 'x'"),
        ("selector", "body{}"),
        ("token", ":root{--rf-missing:red}"),
        ("large", &" ".repeat(262145)),
        ("count", &":root{}".repeat(513)),
    ] {
        theme(label, "reeflat-add", css, "<svg/>", "invalid_style");
    }
    let source = b"reeflat.registerOperation('read',()=>1);";
    let mut plugin = m.clone();
    plugin["runtime"] = json!("ecmascript");
    plugin["entry"] = json!("main.js");
    plugin["operations"] =
        json!([{"key":"read","domainOperationKey":"read","inputSchema":{},"outputSchema":{}}]);
    plugin["providedApis"] =
        json!([{"apiContractKey":"example","operations":["read"],"transports":["http"]}]);
    run(
        "source-size",
        plugin.clone(),
        &[("main.js", vec![b' '; (1 << 20) + 1])],
        "entry_script_too_large",
    );
    for (label, code) in [
        ("syntax", "!;"),
        ("exception", "throw Error()"),
        ("missing-operation", "0;"),
        ("timeout", "for(;;){}"),
    ] {
        run(
            label,
            plugin.clone(),
            &[("main.js", code.as_bytes().to_vec())],
            "capability_unavailable",
        );
    }
    for (key, decl) in [
        ("intervals", json!([{"key":"tick","periodMs":1000}])),
        (
            "entitySources",
            json!([{"key":"rows","name":m["name"],"intents":["relate"],"binding":{"kind":"records","typeKey":"item"}}]),
        ),
    ] {
        let mut missing = plugin.clone();
        missing[key] = decl;
        run(
            key,
            missing,
            &[("main.js", source.to_vec())],
            "capability_unavailable",
        );
    }
    let mut members = files.clone();
    members.insert("main.js", source.to_vec());
    let old = archive(plugin.clone(), &members);
    verdict("script", &old, None, "");
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("old.zip");
    std::fs::write(&path, &old).unwrap();
    verdict("same-version", &old, Some(&path), "invalid_upgrade");
    plugin["version"] = json!("1.0.1");
    verdict(
        "upgrade",
        &archive(plugin.clone(), &members),
        Some(&path),
        "",
    );
    for (key, value, code) in [
        ("key", json!("renamed"), "invalid_upgrade"),
        ("version", json!("0.1.0"), "invalid_upgrade"),
        ("dataSchemaVersion", json!(2), "conflict"),
        ("providedApis", json!([]), "conflict"),
    ] {
        let mut next = plugin.clone();
        next[key] = value;
        verdict(
            &format!("upgrade-{key}"),
            &archive(next, &members),
            Some(&path),
            code,
        );
    }
}
