use reeflat_contract::account::account_origin;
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
        if reeflat_contract::account::PREVIEW {
            return reeflat_core::workspace::catalog::AccountHttp::default().send(request);
        }
        let origin = account_origin();
        #[cfg(test)]
        let origin = self.loopback.clone().unwrap_or(origin);
        request.send_with(&self.agent, &origin)
    }
}

pub fn transport() -> Agent {
    routed(None)
}
fn routed(proxy: Option<ureq::Proxy>) -> Agent {
    Agent::config_builder()
        .proxy(proxy)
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

fn proxy_for(host: &str, servers: &str, bypass: &str) -> Option<ureq::Proxy> {
    if bypass.split([';', ',', ' ']).any(|rule| {
        let rule = rule.trim().to_ascii_lowercase();
        rule == "*"
            || rule == host
            || host.starts_with('[') && rule == host.trim_matches(['[', ']'])
            || rule
                .strip_prefix("*.")
                .is_some_and(|domain| host.ends_with(&format!(".{domain}")))
    }) {
        return None;
    }
    let mut candidates = servers.split([';', ' ']).filter(|part| !part.is_empty());
    let server = candidates
        .clone()
        .find_map(|entry| entry.strip_prefix("https="))
        .or_else(|| candidates.find(|entry| !entry.contains('=')))?;
    let address = if server.contains("://") {
        server.to_owned()
    } else {
        format!("http://{server}")
    };
    ureq::Proxy::new(&address).ok()
}

fn system_proxy(url: &str) -> Option<ureq::Proxy> {
    let host = url.strip_prefix("https://")?.split('/').next()?;
    if !matches!(
        host,
        "dl.reeflat.cn" | "github.com" | "release-assets.githubusercontent.com"
    ) {
        return None;
    }
    resolve_system_proxy(url, host)
}

fn provider_host(url: &str) -> Option<String> {
    let uri = url.parse::<ureq::http::Uri>().ok()?;
    if uri.scheme_str()? != "https" {
        return None;
    }
    Some(uri.host()?.to_ascii_lowercase())
}

pub fn provider_proxy(url: &str) -> Option<String> {
    resolve_system_proxy(url, &provider_host(url)?).map(|proxy| proxy.uri().to_string())
}

fn resolve_system_proxy(url: &str, host: &str) -> Option<ureq::Proxy> {
    use std::ptr::null;
    use windows_sys::Win32::{Foundation::GlobalFree, Networking::WinHttp::*};
    let target: Vec<u16> = url.encode_utf16().chain([0]).collect();
    unsafe {
        let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            return None;
        }
        let mut info = WINHTTP_PROXY_INFO::default();
        let mut automatic = false;
        if config.fAutoDetect != 0 || !config.lpszAutoConfigUrl.is_null() {
            let session = WinHttpOpen(null(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0);
            if !session.is_null() {
                let mut options = WINHTTP_AUTOPROXY_OPTIONS {
                    dwFlags: if config.lpszAutoConfigUrl.is_null() {
                        WINHTTP_AUTOPROXY_AUTO_DETECT
                    } else {
                        WINHTTP_AUTOPROXY_CONFIG_URL
                    },
                    dwAutoDetectFlags: WINHTTP_AUTO_DETECT_TYPE_DHCP
                        | WINHTTP_AUTO_DETECT_TYPE_DNS_A,
                    lpszAutoConfigUrl: config.lpszAutoConfigUrl,
                    ..Default::default()
                };
                automatic =
                    WinHttpGetProxyForUrl(session, target.as_ptr(), &mut options, &mut info) != 0;
                WinHttpCloseHandle(session);
            }
        }
        let (proxy, bypass) = if automatic {
            (info.lpszProxy, info.lpszProxyBypass)
        } else {
            (config.lpszProxy, config.lpszProxyBypass)
        };
        let read = |ptr: *mut u16| {
            if ptr.is_null() {
                String::new()
            } else {
                windows::core::PCWSTR(ptr).to_string().unwrap_or_default()
            }
        };
        let result = proxy_for(host, &read(proxy), &read(bypass));
        for ptr in [
            info.lpszProxy,
            info.lpszProxyBypass,
            config.lpszProxy,
            config.lpszProxyBypass,
            config.lpszAutoConfigUrl,
        ] {
            if !ptr.is_null() {
                GlobalFree(ptr.cast());
            }
        }
        result
    }
}

pub fn update_request(
    url: &str,
    automatic: bool,
    route: &mut &'static str,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    match transport().get(url).call() {
        Err(error)
            if automatic
                && match &error {
                    ureq::Error::ConnectionFailed
                    | ureq::Error::HostNotFound
                    | ureq::Error::Timeout(_) => true,
                    ureq::Error::Io(cause) => matches!(
                        cause.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::NetworkUnreachable
                            | std::io::ErrorKind::TimedOut
                    ),
                    _ => false,
                } =>
        {
            let proxy = system_proxy(url).ok_or(error)?;
            *route = "proxy";
            routed(Some(proxy)).get(url).call()
        }
        result => result,
    }
}

#[test]
fn provider_proxy_obeys_bypass_without_ports() {
    let server = "https=127.0.0.1:8000";
    for (url, rule) in [
        ("https://api.example.com:8443/v1", "api.example.com"),
        ("https://API.Example.com/v1", "api.example.com"),
        ("https://API.Example.com:8443/v1", "*.example.com"),
        ("https://[::1]:8443/v1", "[::1]"),
        ("https://[::1]:8443/v1", "::1"),
        ("https://[2001:DB8::AB]:8443/v1", "[2001:db8::ab]"),
    ] {
        let host = provider_host(url).unwrap();
        assert!(proxy_for(&host, server, rule).is_none());
        assert!(proxy_for(&host, server, "*.other.invalid").is_some());
    }
    assert!(provider_host("http://127.0.0.1:8080").is_none());
}

#[test]
fn update_proxy_obeys_bypass() {
    assert!(proxy_for("github.com", "https=127.0.0.1:8000", "github.com").is_none());
    assert!(proxy_for("dl.reeflat.cn", "127.0.0.1:8000", "*.reeflat.cn").is_none());
    assert!(proxy_for("github.com", "http=127.0.0.1:123;https=127.0.0.1:8000", "").is_some());
}
