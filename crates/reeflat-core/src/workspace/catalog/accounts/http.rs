use super::{AccountRequest, AccountResponse, AccountTransport, ORIGIN};
use std::sync::Arc;
pub struct AccountHttp(ureq::Agent);
impl Default for AccountHttp {
    #[expect(deprecated)]
    fn default() -> Self {
        use base64::Engine;
        let roots = if reeflat_contract::account::PREVIEW {
            let der = super::B64
                .decode(option_env!("REEFLAT_PREVIEW_ROOT").unwrap_or_default())
                .unwrap_or_default();
            ureq::tls::RootCerts::Specific(Arc::new(vec![
                ureq::tls::Certificate::from_der(&der).to_owned(),
            ]))
        } else {
            ureq::tls::RootCerts::WebPki
        };
        let client = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .root_certs(roots)
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .proxy(None)
            .max_redirects(0)
            .build()
            .into();
        Self(client)
    }
}
impl AccountTransport for AccountHttp {
    fn send(&self, request: AccountRequest<'_>) -> std::io::Result<AccountResponse> {
        request.send_with(&self.0, &ORIGIN)
    }
}
impl AccountRequest<'_> {
    pub fn send_with(self, agent: &ureq::Agent, origin: &str) -> std::io::Result<AccountResponse> {
        if reeflat_contract::account::PREVIEW
            && !origin
                .strip_prefix("https://")
                .and_then(|host| host.parse::<std::net::SocketAddrV4>().ok())
                .is_some_and(|addr| addr.port() == 39827 && addr.ip().is_private())
        {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let request = self;
        let url = format!("{origin}{}", request.path);
        let mut builder = ureq::http::Request::builder()
            .uri(url)
            .method(if request.body.is_some() {
                "POST"
            } else {
                "GET"
            })
            .header("Accept", "application/json");
        if !request.access.is_empty() {
            builder = builder.header("Authorization", format!("Bearer {}", request.access))
        }
        if let Some(header) = request.installation {
            builder = builder.header("X-Reeflat-Installation", header)
        }
        if request.body.is_some_and(|v| !v.is_empty()) {
            builder = builder.header("Content-Type", "application/json; charset=utf-8")
        }
        let outbound = builder
            .body(request.body.unwrap_or_default())
            .map_err(std::io::Error::other)?;
        let outbound = agent
            .configure_request(outbound)
            .http_status_as_error(false)
            .timeout_global(Some(request.timeout))
            .build();
        let response = agent.run(outbound).map_err(std::io::Error::other)?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let retry_after = headers
            .get("Retry-After")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        if !headers
            .get("Content-Type")
            .and_then(|v| v.to_str().ok()?.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        {
            return Ok(AccountResponse {
                status,
                bytes: vec![],
                retry_after: None,
            });
        }
        let bytes = response
            .into_body()
            .into_with_config()
            .limit(1 << 20)
            .read_to_vec()
            .map_err(std::io::Error::other)?;
        Ok(AccountResponse {
            status,
            bytes,
            retry_after,
        })
    }
}
