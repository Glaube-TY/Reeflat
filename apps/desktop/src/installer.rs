use reeflat_contract::Fault;
use reeflat_core::update::{Update, VerifiedSetup};
use std::{fs::File, os::windows::fs::OpenOptionsExt, path::Path, process::Command};

#[cfg(test)]
mod tests;
use reeflat_core::update::manifest;

pub fn response(
    address: &str,
    automatic: bool,
    route: &mut &'static str,
) -> Result<ureq::http::Response<ureq::Body>, Fault> {
    let mut url = address.to_owned();
    for _ in 0..4 {
        let response =
            crate::issuer::update_request(&url, automatic, route).map_err(|error| match error {
                ureq::Error::ConnectionFailed
                | ureq::Error::HostNotFound
                | ureq::Error::Timeout(_)
                | ureq::Error::StatusCode(404 | 410 | 500..=599) => Fault::Storage,
                ureq::Error::Io(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::NetworkUnreachable
                            | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    Fault::Storage
                }
                _ => Fault::Integrity,
            })?;
        match response.status().as_u16() {
            200 => return Ok(response),
            404 | 410 | 500..=599 => return Err(Fault::Storage),
            301 | 302 | 303 | 307 | 308 if address.starts_with(manifest::RELEASES) => {
                let target = response
                    .headers()
                    .get("location")
                    .and_then(|h| h.to_str().ok())
                    .ok_or(Fault::Integrity)?;
                let tagged = address == manifest::FALLBACK
                    && url == address
                    && target
                        .strip_prefix(&format!("{}/download/v", manifest::RELEASES))
                        .and_then(|path| path.strip_suffix("/latest.json"))
                        .is_some_and(|version| {
                            !version.is_empty()
                                && version.bytes().all(|n| n == b'.' || n.is_ascii_digit())
                        });
                if !tagged && !manifest::redirect(target) {
                    return Err(Fault::Integrity);
                }
                url = target.into();
            }
            _ => return Err(Fault::Integrity),
        }
    }
    Err(Fault::Integrity)
}

pub fn fetch_manifest(
    feeds: &[String],
    automatic: bool,
    route: &mut &'static str,
    source: &mut &'static str,
) -> Result<Vec<u8>, Fault> {
    for (index, feed) in feeds.iter().enumerate() {
        *source = if index == 0 { "r2" } else { "github" };
        *route = "direct";
        let mut reply = match response(feed, automatic, route) {
            Err(Fault::Storage) => continue,
            other => other?,
        };
        match reply.body_mut().with_config().limit(65536).read_to_vec() {
            Err(ureq::Error::Timeout(_)) => continue,
            Err(ureq::Error::Io(error)) if interrupted(&error) => continue,
            bytes => return bytes.map_err(|_| Fault::Integrity),
        }
    }
    Err(Fault::Storage)
}
pub fn download(
    update: &Update,
    folder: &Path,
    automatic: bool,
    route: &mut &'static str,
    source: &mut &'static str,
    progress: impl Fn(u64),
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    let github = format!(
        "{}/download/v{}/{}",
        manifest::RELEASES,
        update.version(),
        update.filename()
    );
    download_from(
        update,
        folder,
        [&update.mirror(), &github],
        (automatic, route, source),
        progress,
        cancelled,
    )
}

fn download_from(
    update: &Update,
    folder: &Path,
    origins: [&str; 2],
    network: (bool, &mut &'static str, &mut &'static str),
    progress: impl Fn(u64),
    cancelled: impl Fn() -> bool,
) -> Result<VerifiedSetup, Fault> {
    let (automatic, route, source) = network;
    for (i, url) in origins.into_iter().enumerate() {
        if cancelled() {
            return Err(Fault::Busy);
        }
        *route = "direct";
        *source = if i == 0 { "r2" } else { "github" };
        let mut response = match response(url, automatic, route) {
            Err(Fault::Storage) if i == 0 => continue,
            other => other?,
        };
        let mut retry = false;
        let staged = stream(
            update,
            folder,
            &mut response,
            &progress,
            &cancelled,
            &mut retry,
        );
        if !retry || i == 1 {
            return staged;
        }
    }
    Err(Fault::Storage)
}
fn interrupted(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
    )
}
fn stream(
    update: &Update,
    folder: &Path,
    response: &mut ureq::http::Response<ureq::Body>,
    progress: impl Fn(u64),
    cancelled: impl Fn() -> bool,
    retry: &mut bool,
) -> Result<VerifiedSetup, Fault> {
    struct Stream<'a, R, F>(R, F, u64, &'a mut bool);
    impl<R: std::io::Read, F: Fn(u64)> std::io::Read for Stream<'_, R, F> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = self
                .0
                .read(buf)
                .inspect_err(|error| *self.3 = interrupted(error))?;
            self.2 += size as u64;
            (self.1)(self.2);
            Ok(size)
        }
    }
    update.stage(
        folder,
        Stream(response.body_mut().as_reader(), progress, 0, retry),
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
