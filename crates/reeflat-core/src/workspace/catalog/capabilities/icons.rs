use super::*;
use image::{
    ImageEncoder, ImageFormat, ImageReader, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{io::Cursor, net::IpAddr};
use url::Url;
fn public(ip: &IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && !v.is_multicast()
                && !matches!(
                    v.octets(),
                    [0 | 240..=255, ..] | [100, 64..=127, ..] | [192, 0, 0, _] | [198, 18 | 19, ..]
                )
        }
        IpAddr::V6(v) => {
            !v.is_unspecified()
                && !v.is_loopback()
                && !v.is_multicast()
                && !v.is_unique_local()
                && !v.is_unicast_link_local()
                && !matches!(
                    v.segments(),
                    [0x2001, 0xdb8, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] | [0x2002, ..]
                )
        }
    }
}
fn valid(u: &Url) -> bool {
    u.as_str().len() <= 8192
        && matches!(u.scheme(), "http" | "https")
        && u.host_str().is_some()
        && u.username().is_empty()
        && u.password().is_none()
        && matches!(u.port(), None | Some(80 | 443))
}
fn fetch(p: &dyn Platform, mut url: Url, max: usize, deadline: Instant) -> Result<(Vec<u8>, Url)> {
    for _ in 0..3 {
        require(valid(&url), INVALID)?;
        require(Instant::now() < deadline, UNAVAILABLE)?;
        let addresses = p.resolve(url.host_str().ok_or(INVALID)?, deadline)?;
        require(
            !addresses.is_empty() && addresses.iter().all(public),
            INVALID,
        )?;
        let (bytes, redirect) = p.fetch(url.as_str(), &addresses, max, deadline)?;
        require(bytes.len() <= max, LARGE)?;
        require(Instant::now() < deadline, UNAVAILABLE)?;
        if let Some(next) = redirect {
            url = url.join(&next).map_err(|_| INVALID)?
        } else {
            return Ok((bytes, url));
        }
    }
    Err(INVALID)
}
fn attribute<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = s.split_once(key)?;
    let value = rest.trim_start().strip_prefix('=')?.trim_start();
    match value.chars().next()? {
        q @ ('\'' | '"') => value[1..].split(q).next(),
        _ => value.split_whitespace().next(),
    }
}
fn website(p: &dyn Platform, raw: &str) -> Result<Value> {
    let mut origin = Url::parse(raw).map_err(|_| INVALID)?;
    require(raw.len() <= 8192 && valid(&origin), INVALID)?;
    origin.set_query(None);
    origin.set_fragment(None);
    origin.set_path("/");
    let deadline = Instant::now() + Duration::from_millis(750);
    let mut candidates = vec![];
    if let Ok((body, base)) = fetch(p, origin.clone(), 512 << 10, deadline) {
        let page = String::from_utf8_lossy(&body);
        for tag in page
            .split('<')
            .filter_map(|v| v.split_once('>').map(|p| p.0))
            .filter(|s| {
                s.len() <= 16384
                    && s.split_whitespace()
                        .next()
                        .is_some_and(|x| x.eq_ignore_ascii_case("link"))
            })
        {
            if attribute(tag, "rel").is_some_and(|r| {
                r.split_whitespace().any(|part| {
                    part.eq_ignore_ascii_case("icon")
                        || part.eq_ignore_ascii_case("apple-touch-icon")
                })
            }) && let Some(href) = attribute(tag, "href")
                && let Ok(url) = base.join(href)
                && valid(&url)
            {
                candidates.push(url)
            }
            if candidates.len() == 4 {
                break;
            }
        }
    }
    origin.set_path("/favicon.ico");
    candidates.push(origin);
    for url in candidates {
        if let Ok((bytes, _)) = fetch(p, url, 128 << 10, deadline)
            && let Ok(icon) = normalize(&bytes)
        {
            return Ok(icon);
        }
    }
    Err(UNAVAILABLE)
}
pub(super) fn normalize(bytes: &[u8]) -> Result<Value> {
    require((4..=128 << 10).contains(&bytes.len()), INVALID)?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    let ico = reader.format() == Some(ImageFormat::Ico);
    require(
        matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Gif | ImageFormat::Jpeg | ImageFormat::Ico)
        ),
        INVALID,
    )?;
    if ico {
        require(
            bytes.len() >= 6 && (1..=64).contains(&u16::from_le_bytes([bytes[4], bytes[5]])),
            INVALID,
        )?
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(if ico { 256 } else { 2048 });
    limits.max_image_height = limits.max_image_width;
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let source = reader.decode().map_err(|_| INVALID)?.into_rgba8();
    let (w, h) = source.dimensions();
    require(w > 0 && h > 0, INVALID)?;
    for requested in [128, 96, 64, 48, 32, 24, 16] {
        let size = requested.min(w.max(h));
        let width = (size * w / w.max(h)).max(1);
        let height = (size * h / w.max(h)).max(1);
        let mut canvas = RgbaImage::new(size, size);
        for y in 0..height {
            for x in 0..width {
                canvas.put_pixel(
                    x + (size - width) / 2,
                    y + (size - height) / 2,
                    *source.get_pixel(x * w / width, y * h / height),
                )
            }
        }
        let mut output = vec![];
        PngEncoder::new_with_quality(&mut output, CompressionType::Best, FilterType::Adaptive)
            .write_image(&canvas, size, size, image::ExtendedColorType::Rgba8)
            .map_err(|_| INVALID)?;
        if output.len() <= 8192 {
            return Ok(json!({"pngBase64":STANDARD.encode(output)}));
        }
    }
    Err(LARGE)
}
impl Host {
    pub(in crate::workspace::catalog::capabilities) fn icon(
        &self,
        ctx: &Context,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let b = &caller(ctx)?.binding;
        require(b.current(), DENIED)?;
        if op == "system.icons.normalize" {
            let body = string(v, "pngBase64");
            require(shape(v, "pngBase64", "") && body.len() <= 10924, INVALID)?;
            normalize(&STANDARD.decode(body).map_err(|_| INVALID)?)
        } else {
            require(shape(v, "uri", ""), INVALID)?;
            let p = self
                .options
                .platform
                .as_ref()
                .filter(|p| p.supports(op) && self.options.capabilities.iter().any(|c| c == op))
                .ok_or(UNAVAILABLE)?;
            website(p.as_ref(), string(v, "uri"))
        }
    }
}
#[test]
fn network_and_image_limits() {
    for host in [
        "127.0.0.1",
        "::ffff:127.0.0.1",
        "2001:db8::2",
        "2001:db8::1",
        "100.64.0.1",
        "::1",
        "64:ff9b::1",
    ] {
        assert!(!public(&host.parse().unwrap()))
    }
    assert!(public(&"1.1.1.1".parse().unwrap()));
    let mut with_user = Url::parse("https://example.org/test").unwrap();
    with_user.set_username("user").unwrap();
    assert!(!valid(&with_user));
    assert_eq!(normalize(&[0; 131073]), Err(INVALID));
}
