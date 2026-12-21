use super::*;
use flate2::read::GzDecoder;
use regex::Regex;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    io::Read,
    sync::LazyLock,
};

pub(super) struct Codec {
    ranks: HashMap<Vec<u8>, u32>,
    pattern: Regex,
    modern: bool,
}
const CLASSIC: &str = r"'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+";
static CL: LazyLock<Codec> = LazyLock::new(|| {
    Codec::new(
        include_bytes!("vocabulary/cl100k_base.gz"),
        r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+",
    )
});
static O: LazyLock<Codec> = LazyLock::new(|| {
    Codec::new(
        include_bytes!("vocabulary/o200k_base.gz"),
        r"[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n/]*|\s*[\r\n]+|\s+",
    )
});
static P: LazyLock<Codec> =
    LazyLock::new(|| Codec::new(include_bytes!("vocabulary/p50k_base.gz"), CLASSIC));
static R: LazyLock<Codec> =
    LazyLock::new(|| Codec::new(include_bytes!("vocabulary/r50k_base.gz"), CLASSIC));
pub(super) fn codec(model: &str) -> &'static Codec {
    let model = model
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match model.as_str() {
        "o1" | "o3" | "gpt-4.1" | "gpt-4o" => &O,
        s if [
            "o1-",
            "o3-",
            "o4-",
            "gpt-5",
            "gpt-6",
            "gpt-4o-",
            "chatgpt-4o-",
            "gpt-4.1-",
        ]
        .iter()
        .any(|p| s.starts_with(p)) =>
        {
            &O
        }
        "text-davinci-003"
        | "text-davinci-002"
        | "code-davinci-001"
        | "code-davinci-002"
        | "code-cushman-002"
        | "code-cushman-001"
        | "davinci-codex"
        | "cushman-codex"
        | "text-davinci-edit-001"
        | "code-davinci-edit-001" => &P,
        "text-davinci-001"
        | "text-curie-001"
        | "text-babbage-001"
        | "text-ada-001"
        | "davinci"
        | "curie"
        | "babbage"
        | "ada"
        | "text-similarity-davinci-001"
        | "text-similarity-curie-001"
        | "text-similarity-babbage-001"
        | "text-similarity-ada-001"
        | "text-search-davinci-doc-001"
        | "text-search-curie-doc-001"
        | "text-search-babbage-doc-001"
        | "text-search-ada-doc-001"
        | "code-search-babbage-code-001"
        | "code-search-ada-code-001" => &R,
        _ => &CL,
    }
}
impl Codec {
    fn new(blob: &[u8], source: &str) -> Self {
        let mut bytes = Vec::new();
        GzDecoder::new(blob).read_to_end(&mut bytes).unwrap();
        let mut ranks = HashMap::new();
        let mut entries = &bytes[..];
        let mut rank = 0;
        while let Some((&n, rest)) = entries.split_first() {
            let (token, remaining) = rest.split_at(n as usize);
            if n != 0 {
                ranks.insert(token.to_vec(), rank);
            }
            entries = remaining;
            rank += 1;
        }
        Self {
            ranks,
            pattern: Regex::new(&format!("^(?:{source})")).unwrap(),
            modern: source != CLASSIC,
        }
    }
    fn piece(&self, bytes: &[u8], tokens: &mut Vec<u32>) {
        if let Some(id) = self.ranks.get(bytes) {
            tokens.push(*id);
            return;
        }
        let n = bytes.len();
        let mut links = (0..=n)
            .map(|i| (i.wrapping_sub(1), i + 1))
            .collect::<Vec<_>>();
        let mut queue = BinaryHeap::new();
        let schedule = |i: usize, links: &[(usize, usize)], queue: &mut BinaryHeap<_>| {
            if i < n && links[i].1 < n {
                let end = links[links[i].1].1;
                if let Some(&rank) = self.ranks.get(&bytes[i..end]) {
                    queue.push(Reverse((rank, i, end)))
                }
            }
        };
        for i in 0..n {
            schedule(i, &links, &mut queue)
        }
        while let Some(Reverse((_, i, end))) = queue.pop() {
            let next = links[i].1;
            if next >= n || links[next].1 != end {
                continue;
            }
            links[i].1 = end;
            links[next].1 = n + 1;
            links[end].0 = i;
            schedule(links[i].0, &links, &mut queue);
            schedule(i, &links, &mut queue);
        }
        let mut i = 0;
        while i < n {
            let end = links[i].1;
            tokens.push(self.ranks[&bytes[i..end]]);
            i = end
        }
    }
    fn encode(&self, mut text: &str) -> Vec<u32> {
        let mut tokens = Vec::new();
        while !text.is_empty() {
            let part = self.pattern.find(text).unwrap().as_str();
            let mut end = part.len();
            if end < text.len()
                && part.chars().all(char::is_whitespace)
                && (!self.modern || !part.ends_with(['\r', '\n']))
            {
                let last = part.char_indices().next_back().unwrap().0;
                if last > 0 {
                    end = last
                }
            }
            self.piece(&text.as_bytes()[..end], &mut tokens);
            text = &text[end..];
        }
        tokens
    }
    pub(super) fn count(&self, text: &str) -> usize {
        self.encode(text).len()
    }
    pub(super) fn message(&self, m: &Value) -> usize {
        let mut n = 3
            + ["role", "name", "tool_call_id", "tool_name"]
                .iter()
                .map(|k| self.count(string(m, k)))
                .sum::<usize>()
            + self.count(string(m, "content"));
        for part in array(m, "content") {
            n += self.count(string(part, "text"))
                + match string(part, "type") {
                    "image_url" => image_tokens(&part["image_url"]),
                    "audio" | "video" | "file" => 1024,
                    _ => 0,
                };
        }
        for call in array(m, "tool_calls") {
            n += 3
                + self.count(string(call, "id"))
                + self.count(string(&call["function"], "name"))
                + self.count(string(&call["function"], "arguments"));
        }
        if !array(m, "tool_calls").is_empty() {
            n += self.count(string(m, "reasoning_content"));
        }
        n
    }
}
fn image_tokens(part: &Value) -> usize {
    if part["detail"] == "low" {
        return 85;
    }
    let Some((_, raw)) = string(part, "url").split_once(',') else {
        return 1024;
    };
    let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, raw) else {
        return 1024;
    };
    let Some((w, h)) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
    else {
        return 1024;
    };
    tiles(w as f64, h as f64)
}
fn tiles(w: f64, h: f64) -> usize {
    if w == 0.0 || h == 0.0 {
        return 1024;
    }
    let scale = (2048.0 / w.max(h)).min(1.0);
    let (w, h) = (w * scale, h * scale);
    let scale = (768.0 / w.min(h)).min(1.0);
    85 + 170 * (((w * scale) as usize).div_ceil(512) * ((h * scale) as usize).div_ceil(512)).max(1)
}
#[test]
fn vocabulary_and_image_token_boundaries() {
    for (model, tokens) in [
        ("gpt-4", vec![15339, 1917]),
        ("example/GPT-6", vec![24912, 2375]),
        ("text-davinci-002", vec![31373, 995]),
        ("davinci", vec![31373, 995]),
    ] {
        assert_eq!(codec(model).encode("hello world"), tokens)
    }
    assert_eq!(tiles(4096., 2048.), 1105);
    assert_eq!(tiles(512., 512.), 255);
    assert_eq!(image_tokens(&json!({"detail":"low"})), 85);
    assert_eq!(codec("gpt-4").encode(&"a".repeat(131072)).len(), 16384)
}
