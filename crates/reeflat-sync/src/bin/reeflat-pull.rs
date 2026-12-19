use reeflat_core::Space;
use reeflat_sync::{Config, Engine};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args_os()
        .nth(1)
        .ok_or("Provide a space directory")?;
    let config = Config::environment()?.ok_or("Configure a Hub")?;
    let engine = Engine::start(Space::open(root.as_ref())?, Some(config))?;
    loop {
        let status = engine.status("");
        if status["running"] != true {
            if status["phase"] != "Completed" {
                return Err("Sync failed".into());
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let space = engine.lock()?;
    println!(
        "business_hash={} conflicts={} generation={}",
        space.business_hash()?,
        space.conflicts()?.len(),
        space.manifest().active.id
    );
    Ok(())
}
