use reeflat_contract::Fault;
use reeflat_core::Space;
use std::{env, ffi::OsString, path::Path};

fn run(arguments: &[OsString]) -> Result<(), Fault> {
    match arguments {
        [action, folder] if action == "verify" => Space::verify_export(Path::new(folder)),
        [action, root, folder] if action == "export" => {
            Space::open(Path::new(root))?.export(Path::new(folder))
        }
        [action, root, folder] if action == "replay" => {
            Space::open(Path::new(root))?.import_export(Path::new(folder))
        }
        [action, root] if action == "checkpoint" => Space::open(Path::new(root))?.checkpoint(),
        [action, root, confirm] if action == "rebuild" && confirm == "--confirm-empty" => {
            Space::rebuild(Path::new(root)).map(drop)
        }
        _ => Err(Fault::Invalid),
    }
}

fn main() -> Result<(), Fault> {
    run(&env::args_os().skip(1).collect::<Vec<_>>())?;
    println!("ok");
    Ok(())
}
