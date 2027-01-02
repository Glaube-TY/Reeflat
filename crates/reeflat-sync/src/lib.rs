use reeflat_core::workspace::{
    Error, Result, Root, SecretProtector,
    catalog::{AccountHttp, Host, Options, Platform},
};
use std::{path::Path, sync::Arc};
#[cfg(windows)]
mod credentials;
#[cfg(windows)]
pub use credentials::WindowsCredentials;
mod clients;
mod gateway;
mod key;
pub mod public;
#[cfg(test)]
mod tests;
pub use gateway::{
    Gateway,
    access::{Attempts, NativeAccess, NativePassword, Origins},
};
mod listener;
#[cfg(windows)]
mod remote;
mod secure;
pub use key::VolumeKey;
pub use listener::{BindingStatus, Listener, listen_local};
pub use secure::Secure;

pub fn open_host(
    root: Arc<Root>,
    settings: &Path,
    backend: &str,
    frontend: &str,
) -> Result<Arc<Host>> {
    platform_host(root, settings, backend, frontend, None)
}
pub fn platform_host(
    root: Arc<Root>,
    settings: &Path,
    backend: &str,
    frontend: &str,
    platform: Option<Arc<dyn Platform>>,
) -> Result<Arc<Host>> {
    let installation =
        reeflat_core::workspace::ApplicationSettings::open(settings)?.installation()?;
    Host::with_account(
        root,
        Options {
            settings: settings.into(),
            installation,
            backend: backend.into(),
            frontend: frontend.into(),
            capabilities: vec![],
            platform,
            force_safe: false,
        },
        reeflat_core::workspace::catalog::builtin_packages()?,
        Some(Arc::new(AccountHttp::default())),
    )
}
