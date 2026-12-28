use reeflat_core::update::{RELEASE_ROOT_KEY, verify_archive};
use std::{
    fs::{File, read_to_string},
    io::Read,
    path::Path,
};

fn verify() -> Option<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (directory, root, channel) = match args.as_slice() {
        [directory, channel] => (directory, RELEASE_ROOT_KEY?.to_owned(), channel),
        [directory, public, channel] => (directory, read_to_string(public).ok()?, channel),
        _ => return None,
    };
    let folder = Path::new(directory);
    let mut raw = Vec::new();
    File::open(folder.join("latest.json"))
        .ok()?
        .take(65537)
        .read_to_end(&mut raw)
        .ok()?;
    let doc = verify_archive(&raw, channel.to_str()?, root.trim()).ok()?;
    for (kind, item) in doc["assets"].as_object()? {
        if kind == "docker" {
            continue;
        }
        let file = File::open(folder.join(item["filename"].as_str()?)).ok()?;
        if file.metadata().ok()?.len() != item["size"].as_u64()?
            || reeflat_contract::sha256(file).ok()? != item["sha256"]
        {
            return None;
        }
        println!("verified {kind} {} {}", item["size"], item["sha256"]);
    }
    Some(())
}
fn main() {
    if verify().is_none() {
        eprintln!("release verification failed");
        std::process::exit(1)
    }
}
