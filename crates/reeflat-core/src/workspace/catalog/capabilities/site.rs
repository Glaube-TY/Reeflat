use super::*;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    struct Fixture {
        listener: TcpListener,
        reply: &'static str,
        requests: std::sync::atomic::AtomicUsize,
    }
    impl Fixture {
        fn new(reply: &'static str) -> Self {
            Self {
                listener: TcpListener::bind(("127.0.0.1", 0)).unwrap(),
                reply,
                requests: Default::default(),
            }
        }
        fn count(&self) -> usize {
            self.requests.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl Platform for Fixture {
        fn supports(&self, op: &str) -> bool {
            op == "system.links.icon"
        }
        fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
            unreachable!()
        }
        fn open_file(&self, _: &Path, _: &str, _: usize) -> Result<()> {
            unreachable!()
        }
        fn dispatch(&self, _: &str, _: &str, _: &Value) -> Result<Value> {
            unreachable!()
        }
        fn resolve(&self, name: &str, _: Instant) -> Result<Vec<IpAddr>> {
            Ok(match name {
                "fixture.test" => vec!["1.1.1.1".parse().unwrap()],
                "mixed.test" => vec!["1.1.1.1".parse().unwrap(), "10.0.0.1".parse().unwrap()],
                _ => vec!["127.0.0.1".parse().unwrap()],
            })
        }
        fn fetch(
            &self,
            url: &str,
            ips: &[IpAddr],
            limit: usize,
            end: Instant,
        ) -> Result<(Vec<u8>, Option<String>)> {
            assert_eq!(ips, &["1.1.1.1".parse::<IpAddr>().unwrap()]);
            self.requests
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let addr = self.listener.local_addr()?;
            let listener = self.listener.try_clone()?;
            let scenario = self.reply;
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0; 4096];
                let n = stream.read(&mut request).unwrap();
                let path = String::from_utf8_lossy(&request[..n]);
                assert!(!path.contains("hidden") && !path.contains("query"));
                if scenario == "timeout" {
                    std::thread::sleep(Duration::from_millis(120));
                    return;
                }
                let mut bytes = vec![];
                let mut status = "200 OK";
                let mime = if path.starts_with("GET / ") {
                    bytes = b"<link rel='icon' href='/icon'>".to_vec();
                    "text/html"
                } else {
                    if scenario == "redirect"
                        || scenario == "loop"
                        || scenario == "ok" && path.starts_with("GET /icon ")
                    {
                        status = match scenario {
                            "redirect" => "302 Found\r\nLocation: http://127.0.0.1/private",
                            "loop" => "302 Found\r\nLocation: /loop",
                            _ => "302 Found\r\nLocation: /final",
                        };
                    } else {
                        let mut body = std::io::Cursor::new(vec![]);
                        image::RgbaImage::new(12, 8)
                            .write_to(&mut body, image::ImageFormat::Png)
                            .unwrap();
                        bytes = match scenario {
                            "large" => vec![0; 131073],
                            "fake" => b"invalid".to_vec(),
                            _ => body.into_inner(),
                        };
                    }
                    if scenario == "mime" {
                        "text/plain"
                    } else {
                        "image/png"
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(&bytes);
            });
            let budget = if scenario == "timeout" {
                Instant::now() + Duration::from_millis(60)
            } else {
                end
            };
            let reply = read(url, Pinned(vec![addr]), limit, budget);
            server.join().unwrap();
            reply
        }
    }
    #[test]
    fn constrained_site_icons() {
        for (mode, count) in [
            ("ok", 3),
            ("large", 3),
            ("mime", 3),
            ("fake", 3),
            ("redirect", 3),
            ("loop", 7),
            ("timeout", 2),
        ] {
            let site = Fixture::new(mode);
            let response = icons::website(Some(&site), "http://fixture.test/hidden?query=1");
            assert_eq!(response.is_ok(), mode == "ok", "{mode}: {response:?}");
            assert_eq!(site.count(), count, "{mode}");
        }
        let denied = Fixture::new("none");
        for address in [
            "http://mixed.test",
            "http://localhost",
            "http://fixture.test:8888",
            "file://host/path",
            "javascript:void(0)",
            "data:,x",
            "https://user@fixture.test",
            "http://?empty",
            "https://invalid/%xz",
            "http://a\\b",
        ] {
            assert!(icons::website(Some(&denied), address).is_err());
        }
        assert_eq!(denied.count(), 0);
        for addr in [
            "127.0.0.1",
            "127.1",
            "0",
            "10.1.2.3",
            "192.168.10.1",
            "169.254.169.254",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[fc00::1]",
            "[2002:7f00:1::1]",
            "[64:ff9b::1]",
            "[2001:db8::1]",
        ] {
            assert!(icons::website(None, &format!("http://{addr}")).is_err());
        }
    }
}
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use ureq::unversioned::{
    resolver::{ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};

fn left(end: Instant) -> Result<Duration> {
    end.checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(UNAVAILABLE)
}

pub(super) fn resolve(host: &str, end: Instant) -> Result<Vec<IpAddr>> {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse() {
        return Ok(vec![ip]);
    }
    let name = host.trim_end_matches('.');
    require(
        name.contains('.')
            && ![".localhost", ".local", ".internal", ".home.arpa", ".onion"]
                .iter()
                .any(|suffix| name.ends_with(suffix)),
        INVALID,
    )?;
    static PENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    use std::sync::atomic::Ordering::Relaxed;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let wait = left(end)?;
    let fqdn = format!("{name}.");
    PENDING
        .try_update(Relaxed, Relaxed, |n| (n < 8).then_some(n + 1))
        .map_err(|_| BUSY)?;
    if std::thread::Builder::new()
        .spawn(move || {
            let result = (fqdn.as_str(), 0)
                .to_socket_addrs()
                .map(|rows| rows.map(|s| s.ip()).collect());
            PENDING.fetch_sub(1, Relaxed);
            let _ = send.send(result);
        })
        .is_err()
    {
        PENDING.fetch_sub(1, Relaxed);
        return Err(UNAVAILABLE);
    }
    receive
        .recv_timeout(wait)
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)
}

#[derive(Debug)]
struct Pinned(Vec<SocketAddr>);
impl Resolver for Pinned {
    fn resolve(
        &self,
        _: &ureq::http::Uri,
        _: &ureq::config::Config,
        _: NextTimeout,
    ) -> std::result::Result<ResolvedSocketAddrs, ureq::Error> {
        let mut result = self.empty();
        for target in self.0.iter().take(16) {
            result.push(*target);
        }
        Ok(result)
    }
}

pub(super) fn fetch(
    raw: &str,
    addresses: &[IpAddr],
    limit: usize,
    end: Instant,
) -> Result<(Vec<u8>, Option<String>)> {
    let url = link(raw)?;
    let port = url.port_or_known_default().ok_or(INVALID)?;
    require(
        matches!(port, 80 | 443) && !addresses.is_empty() && addresses.iter().all(icons::public),
        INVALID,
    )?;
    read(
        raw,
        Pinned(
            addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, port))
                .collect(),
        ),
        limit,
        end,
    )
}

#[expect(deprecated)]
fn read(
    raw: &str,
    pinned: Pinned,
    limit: usize,
    end: Instant,
) -> Result<(Vec<u8>, Option<String>)> {
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .root_certs(ureq::tls::RootCerts::WebPki)
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .build(),
        )
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(left(end)?))
        .build();
    let client = ureq::Agent::with_parts(config, DefaultConnector::default(), pinned);
    let mut response = client.get(raw).call().map_err(|_| UNAVAILABLE)?;
    let header = |key: &str| {
        response
            .headers()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        let target = header("location");
        require(
            (1..=8192).contains(&target.len()) && !target.contains('\\'),
            INVALID,
        )?;
        return Ok((vec![], Some(target.into())));
    }
    require(
        response.status().as_u16() == 200 && matches!(header("content-encoding"), "" | "identity"),
        INVALID,
    )?;
    let mime = header("content-type")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    require(
        header("content-length").is_empty()
            || header("content-length")
                .parse::<usize>()
                .is_ok_and(|n| n <= limit),
        LARGE,
    )?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(limit as u64 + 1)
        .read_to_vec()
        .map_err(|_| UNAVAILABLE)?;
    require(bytes.len() <= limit, LARGE)?;
    left(end)?;
    let content = if limit == 512 << 10 {
        matches!(mime.as_str(), "text/html" | "application/xhtml+xml")
    } else {
        matches!(
            (mime.as_str(), image::guess_format(&bytes)),
            ("image/png", Ok(image::ImageFormat::Png))
                | ("image/jpeg", Ok(image::ImageFormat::Jpeg))
                | ("image/gif", Ok(image::ImageFormat::Gif))
                | (
                    "image/vnd.microsoft.icon" | "image/x-icon",
                    Ok(image::ImageFormat::Ico)
                )
        )
    };
    require(content, INVALID)?;
    Ok((bytes, None))
}
