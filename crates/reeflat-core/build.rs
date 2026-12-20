use std::{env, fs, path::PathBuf};

fn main() {
    let root = "../../themes/kestrel-web";
    println!("cargo:rerun-if-changed={root}");
    let mut paths = vec![String::from("theme.css"), String::from("tokens.css")];
    for entry in fs::read_dir(format!("{root}/icons")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "svg") {
            paths.push(format!(
                "icons/{}",
                path.file_name().unwrap().to_str().unwrap()
            ));
        }
    }
    paths.sort();
    let mut assets = String::from("&[");
    for path in paths {
        assets.push_str(&format!(r#"("{path}",include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/{root}/{path}")) as &[u8]),"#));
    }
    assets.push(']');
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("theme.rs"),
        assets,
    )
    .unwrap();
}
