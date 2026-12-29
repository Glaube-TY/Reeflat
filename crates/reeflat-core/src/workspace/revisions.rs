use super::{Value, attachments::hex_digest, json};
use ring::digest::{Context, SHA256};

pub(super) struct Revisions {
    metadata: Context,
    line: Context,
    prefix: Vec<u8>,
    line_size: u64,
    has_metadata: bool,
    body: Option<Context>,
    enabled: bool,
    starting: bool,
}
impl Revisions {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            metadata: Context::new(&SHA256),
            line: Context::new(&SHA256),
            prefix: Vec::new(),
            line_size: 0,
            has_metadata: false,
            body: None,
            enabled,
            starting: true,
        }
    }
    pub(super) fn update(&mut self, mut window: &[u8]) {
        if !self.enabled {
            return;
        }
        if self.starting {
            let Some(rest) = window
                .strip_prefix(b"\xef\xbb\xbf")
                .unwrap_or(window)
                .strip_prefix(b"---\n")
            else {
                self.enabled = false;
                return;
            };
            self.starting = false;
            window = rest;
        }
        while !window.is_empty() {
            if let Some(body) = &mut self.body {
                body.update(window);
                return;
            }
            let boundary = window.iter().position(|b| *b == b'\n');
            let bytes = &window[..boundary.unwrap_or(window.len())];
            self.line.update(bytes);
            self.line_size += bytes.len() as u64;
            for &byte in bytes {
                if self.prefix.len() >= 10 {
                    break;
                }
                if !self.prefix.is_empty() || !byte.is_ascii_whitespace() {
                    self.prefix.push(byte)
                }
            }
            let Some(index) = boundary else { return };
            window = &window[index + 1..];
            if self.line_size == 3 && self.prefix == b"---" {
                self.body = Some(Context::new(&SHA256));
                continue;
            }
            if self.prefix != b"\"updated\":" {
                self.metadata = self.line.clone();
                self.has_metadata = true;
            }
            self.line = self.metadata.clone();
            if self.has_metadata {
                self.line.update(b"\n")
            }
            self.prefix.clear();
            self.line_size = 0;
        }
    }
    pub(super) fn finish(self) -> Value {
        match self.body {
            Some(body) => {
                json!({"bodyRevision":hex_digest(body),"metadataRevision":hex_digest(self.metadata)})
            }
            None => json!({}),
        }
    }
}
