use reeflat_contract::Fault;
use reeflat_core::update::{Update, VerifiedSetup};
use std::{fs::File, os::windows::fs::OpenOptionsExt, path::Path, process::Command};

#[cfg(test)]
mod tests;

pub fn download(
    update: &Update,
    folder: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    let url = format!(
        "https://github.com/Glaube-TY/Reeflat/releases/download/v{}/{}",
        update.version(),
        update.filename()
    );
    fetch(update, folder, &url, cancelled)
}

fn fetch(
    update: &Update,
    folder: &Path,
    url: &str,
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    if cancelled() {
        return Err(Fault::Busy);
    }
    let agent = crate::issuer::transport();
    let mut response = agent.get(url).call().map_err(|_| Fault::Storage)?;
    if response.status().is_redirection() {
        let location = response
            .headers()
            .get("location")
            .and_then(|header| header.to_str().ok())
            .filter(|location| {
                location.starts_with("https://release-assets.githubusercontent.com/")
            })
            .ok_or(Fault::Integrity)?;
        if cancelled() {
            return Err(Fault::Busy);
        }
        response = agent.get(location).call().map_err(|_| Fault::Storage)?;
    }
    if response.status() != 200 {
        return Err(Fault::Integrity);
    }
    update.stage(folder, response.body_mut().as_reader(), cancelled)
}

fn handoff(
    setup: &VerifiedSetup,
    folder: &Path,
    explicit: bool,
    launch: impl FnOnce(&Path) -> Result<(), Fault>,
) -> Result<(), Fault> {
    if !explicit {
        return Err(Fault::Invalid);
    }
    let reader = File::options()
        .read(true)
        .share_mode(1)
        .open(setup.path())
        .map_err(|_| Fault::Storage)?;
    setup.check(folder, &reader)?;
    launch(setup.path())
}

pub fn install(setup: &VerifiedSetup, folder: &Path, explicit: bool) -> Result<(), Fault> {
    handoff(setup, folder, explicit, |path| {
        setup.begin_update(folder)?;
        Command::new(path)
            .spawn()
            .map(|_| ())
            .map_err(|_| Fault::Storage)
    })
}
