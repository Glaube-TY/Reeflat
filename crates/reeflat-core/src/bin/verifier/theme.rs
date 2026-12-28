use super::*;
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

static TOKENS: LazyLock<BTreeSet<&str>> = LazyLock::new(|| {
    include_str!("../../../../../themes/kestrel-web/tokens.css")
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
pub(super) fn validate(p: &Package) -> Checked<()> {
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../../../themes/kestrel-web/icons/catalog.json"
    ))
    .unwrap();
    let a = &p.descriptor()["appearance"];
    let mut loaded = a["entry"]
        .as_str()
        .and_then(|path| p.resource(path))
        .map_or(0, <[u8]>::len);
    for (key, path) in a["icons"].as_object().unwrap() {
        check(
            catalog["icons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|icon| icon["name"] == *key),
            "unknown_icon",
            key,
        )?;
        loaded += p.resource(path.as_str().unwrap()).unwrap().len();
        check(loaded <= 4 << 20, "appearance_budget", key)?;
    }
    for path in a["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
    {
        let bytes = p.resource(path).unwrap();
        match path.rsplit('.').next().unwrap() {
            "css" => check(
                std::str::from_utf8(bytes).is_ok_and(css),
                "invalid_style",
                path,
            )?,
            "svg" => check(
                std::str::from_utf8(bytes).is_ok_and(svg),
                "invalid_svg",
                path,
            )?,
            "woff2" => {}
            _ => {
                check(
                    image::guess_format(bytes).ok() == image::ImageFormat::from_path(path).ok(),
                    "invalid_image",
                    path,
                )?;
                picture::dimensions(bytes, false).map_err(|code| (code, path.to_owned()))?;
            }
        }
    }
    Ok(())
}
