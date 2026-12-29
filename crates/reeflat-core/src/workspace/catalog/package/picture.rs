use image::{ImageFormat, ImageReader};
use std::{collections::BTreeSet, io::Cursor};

fn metadata(bytes: &[u8]) -> Option<()> {
    let tiff = bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes);
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |b: &[u8]| {
        if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let offset = |b: &[u8]| {
        if little {
            u32::from_le_bytes(b.try_into().unwrap())
        } else {
            u32::from_be_bytes(b.try_into().unwrap())
        }
    };
    let mut pending = vec![offset(tiff.get(4..8)?)];
    let mut seen = BTreeSet::new();
    let mut remaining = tiff.len() / 12;
    while let Some(start) = pending.pop() {
        if start == 0 {
            continue;
        }
        if !seen.insert(start) {
            return None;
        }
        let table = tiff.get(start as usize..)?;
        let count = short(table.get(..2)?) as usize;
        remaining = remaining.checked_sub(count)?;
        let end = 2 + 12 * count;
        for field in table.get(2..end)?.as_chunks::<12>().0 {
            match short(field) {
                0x8825 => return None,
                0x8769 | 0xa005 | 0x014a => pending.push(offset(&field[8..])),
                _ => {}
            }
        }
        pending.push(offset(table.get(end..end + 4)?));
    }
    Some(())
}
fn chunks(mut bytes: &[u8], webp: bool) -> Option<()> {
    if webp {
        if u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize != bytes.len() - 8 {
            return None;
        }
        bytes = bytes.get(12..)?;
    } else {
        bytes = bytes.get(8..)?;
    }
    while !bytes.is_empty() {
        let (name, len) = if webp {
            (
                bytes.get(..4)?,
                u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?),
            )
        } else {
            (
                bytes.get(4..8)?,
                u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?),
            )
        };
        let len = len as usize;
        let payload = bytes.get(8..)?.get(..len)?;
        match name {
            b"acTL" | b"fcTL" | b"fdAT" | b"ANIM" | b"ANMF" => return None,
            b"VP8X" if payload.first()? & 2 != 0 => return None,
            b"EXIF" | b"eXIf" => metadata(payload)?,
            b"IEND" if !webp => return (len == 0 && bytes.len() == 12).then_some(()),
            _ => {}
        }
        bytes = bytes.get(8 + len + if webp { len % 2 } else { 4 }..)?;
    }
    webp.then_some(())
}
fn jpeg(mut bytes: &[u8]) -> Option<()> {
    while let Some(marker) = bytes.iter().position(|&byte| byte == 255) {
        bytes = &bytes[marker + 1..];
        while bytes.first() == Some(&255) {
            bytes = &bytes[1..];
        }
        let (&code, rest) = bytes.split_first()?;
        bytes = rest;
        match code {
            0xd9 => return bytes.is_empty().then_some(()),
            0 | 1 | 0xd0..=0xd8 => continue,
            _ => {}
        }
        let size = u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?) as usize;
        let segment = bytes.get(2..size)?;
        if code == 0xe1 && segment.starts_with(b"Exif") {
            metadata(segment)?;
        }
        bytes = &bytes[size..];
    }
    None
}
pub(super) fn dimensions(bytes: &[u8], icon: bool) -> Result<(u32, u32), &'static str> {
    let invalid = "invalid_image";
    let format = image::guess_format(bytes).map_err(|_| invalid)?;
    match format {
        ImageFormat::Png => chunks(bytes, false),
        ImageFormat::WebP => chunks(bytes, true),
        ImageFormat::Jpeg if !icon => jpeg(bytes),
        _ => None,
    }
    .ok_or("unsafe_image")?;
    let reader = || {
        let mut decoder = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2048);
        limits.max_image_height = Some(2048);
        limits.max_alloc = Some(64 << 20);
        decoder.limits(limits);
        decoder
    };
    let (w, h) = reader().into_dimensions().map_err(|_| "image_dimensions")?;
    if w.max(h) > 2048 || w * h > 3_000_000 || icon && (w != h || !(128..=512).contains(&w)) {
        return Err("image_dimensions");
    }
    let mut bounded = reader();
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(64 << 20);
    bounded.limits(limits);
    bounded.decode().map_err(|_| invalid)?;
    Ok((w, h))
}
