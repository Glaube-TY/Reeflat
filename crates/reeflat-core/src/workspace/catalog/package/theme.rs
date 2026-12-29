use super::*;
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

static TOKENS: LazyLock<BTreeSet<&str>> = LazyLock::new(|| {
    include_str!("../../../../../../themes/kestrel-web/tokens.css")
        .lines()
        .filter_map(|line| {
            line.trim()
                .split_once(':')
                .map(|(name, _)| name)
                .filter(|name| name.starts_with("--rf-"))
        })
        .collect()
});
static MEDIA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@media\s*\(\s*prefers-color-scheme\s*:\s*(light|dark)\s*\)$").unwrap()
});

fn style(mut source: &str, nested: bool, remaining: &mut usize) -> Option<()> {
    while !source.trim().is_empty() {
        *remaining = remaining.checked_sub(1)?;
        let (selector, tail) = source.split_once('{')?;
        let mut depth = 1;
        let closing = tail.char_indices().find_map(|(i, c)| {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(i)
        })?;
        let body = &tail[..closing];
        source = &tail[closing + 1..];
        if !nested && MEDIA.is_match(selector.trim()) {
            style(body, true, remaining)?;
            continue;
        }
        if !selector.split(',').all(|s| {
            matches!(
                s.trim(),
                ":root"
                    | ":where(:root)"
                    | ":root[data-rf-mode=light]"
                    | ":root[data-rf-mode=dark]"
                    | ":where(:root[data-rf-mode=light])"
                    | ":where(:root[data-rf-mode=dark])"
                    | ":where(:root:not([data-rf-mode=light]))"
            )
        }) {
            return None;
        }
        for declaration in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (key, value) = declaration.split_once(':')?;
            if !TOKENS.contains(key.trim()) || value.trim().is_empty() || value.contains(['{', '}'])
            {
                return None;
            }
        }
    }
    Some(())
}
fn css(source: &str) -> bool {
    static COMMENTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
    static IMPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)@import\b").unwrap());
    if source.encode_utf16().count() > 262144 {
        return false;
    }
    let clean = COMMENTS.replace_all(source, "");
    !IMPORT.is_match(&clean) && style(&clean, false, &mut 512).is_some()
}
fn svg(source: &str) -> bool {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)<!|<script|foreignobject|javascript:|\bhref\s*=|\bon\w+\s*=|url\s*\(|@import",
        )
        .unwrap()
    });
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:<\?xml[^>]*>\s*)?<svg\b").unwrap());
    let source = source.trim();
    START.is_match(source)
        && (source.ends_with("</svg>") || source.ends_with("/>"))
        && !UNSAFE.is_match(source)
        && roxmltree::Document::parse(source.trim())
            .is_ok_and(|doc| doc.root_element().tag_name().name() == "svg")
}
pub(super) fn keys(appearance: &Value) -> Result<()> {
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../../../../themes/kestrel-web/icons/catalog.json"
    ))
    .unwrap();
    for key in appearance["icons"].as_object().ok_or(DECL)?.keys() {
        require(
            catalog["icons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|icon| icon["name"] == *key),
            Error("unknown_icon"),
        )?;
    }
    Ok(())
}

pub(super) fn validate(path: &str, bytes: &[u8]) -> Result<()> {
    match path.rsplit('.').next().unwrap() {
        "css" => require(
            std::str::from_utf8(bytes).is_ok_and(css),
            Error("invalid_style"),
        ),
        "svg" => require(
            std::str::from_utf8(bytes).is_ok_and(svg),
            Error("invalid_svg"),
        ),
        "woff2" => Ok(()),
        _ => {
            require(
                image::guess_format(bytes).ok() == image::ImageFormat::from_path(path).ok(),
                Error("invalid_image"),
            )?;
            picture::dimensions(bytes, false).map_err(Error)?;
            Ok(())
        }
    }
}
