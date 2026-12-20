use reeflat_contract::Fault;
use reeflat_core::update::{Update, VerifiedSetup};
use std::{fs::File, os::windows::fs::OpenOptionsExt, path::Path, process::Command};

#[cfg(test)]
mod tests;

pub fn download(
    update: &Update,
    folder: &Path,
    automatic: bool,
    route: &mut &'static str,
    progress: impl Fn(u64),
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    let url = format!(
        "https://github.com/Glaube-TY/Reeflat/releases/download/v{}/{}",
        update.version(),
        update.filename()
    );
    fetch(update, folder, &url, automatic, route, progress, cancelled)
}

fn fetch(
    update: &Update,
    folder: &Path,
    url: &str,
    automatic: bool,
    route: &mut &'static str,
    progress: impl Fn(u64),
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    if cancelled() {
        return Err(Fault::Busy);
    }

    let mut response =
        crate::issuer::update_request(url, automatic, route).map_err(|_| Fault::Storage)?;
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
        response = crate::issuer::update_request(location, automatic, route)
            .map_err(|_| Fault::Storage)?;
    }
    if response.status() != 200 {
        return Err(Fault::Integrity);
    }
    struct Stream<R, F>(R, F, u64);
    impl<R: std::io::Read, F: Fn(u64)> std::io::Read for Stream<R, F> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = self.0.read(buf)?;
            self.2 += size as u64;
            (self.1)(self.2);
            Ok(size)
        }
    }
    update.stage(
        folder,
        Stream(response.body_mut().as_reader(), progress, 0),
        cancelled,
    )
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
