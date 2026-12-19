use reeflat_contract::account::ISSUER;
pub use reeflat_sync::WindowsCredentials;
use std::time::Duration;
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

#[cfg(test)]
mod tests;

use reeflat_core::workspace::catalog::{AccountRequest, AccountResponse, AccountTransport};

pub struct AccountHttp {
    agent: Agent,
    #[cfg(test)]
    loopback: Option<String>,
}
impl Default for AccountHttp {
    fn default() -> Self {
        Self {
            agent: transport(),
            #[cfg(test)]
            loopback: None,
        }
    }
}
impl AccountTransport for AccountHttp {
    fn send(&self, request: AccountRequest<'_>) -> std::io::Result<AccountResponse> {
        let origin = format!("https://{ISSUER}");
        #[cfg(test)]
        let origin = self.loopback.clone().unwrap_or(origin);
        request.send_with(&self.agent, &origin)
    }
}

pub fn transport() -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .build()
        .into()
}
