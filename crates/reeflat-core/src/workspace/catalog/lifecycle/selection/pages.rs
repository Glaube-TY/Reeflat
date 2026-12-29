use super::*;
use std::io::Write;

pub(super) const PAGE: usize = 16;
pub(super) const WINDOW: u64 = 1 << 20;
pub(super) const PAGED: &str = "extension-pages-v1";
pub(in crate::workspace::catalog::lifecycle) const WAITING: Error =
    Error("extension_parts_pending");

pub(super) fn length(selection: &Value) -> Result<u64> {
    let text = string(selection, "bytes");
    let n = text.parse::<u64>().map_err(|_| BAD)?;
    require(n <= i64::MAX as u64 && n.to_string() == text, BAD)?;
    Ok(n)
}
fn component(files: &records::Session<'_>, path: &str, content: &[u8]) -> Result<String> {
    let (file, _, stored) = match files.extension_file(path, None)? {
        Some(row) => row,
        None => files
            .extension_file(path, Some((content, 0)))?
            .ok_or(UNKNOWN)?,
    };
    require(stored == content, CHANGED)?;
    Ok(file)
}
pub(in crate::workspace::catalog::lifecycle) fn write(
    files: &records::Session<'_>,
    package: &Package,
    installed: bool,
    enabled: bool,
    proof: Option<&Value>,
) -> Result<Value> {
    let key = package.key();
    let hash = package.digest();
    let folder = format!("extensions/{key}/{hash}");
    let mut root = json!({"format":1,"origin":"local","key":key,"sha256":hash,"installed":installed,"enabled":enabled});
    if let Some(proof) = proof {
        root["origin"] = json!("marketplace");
        root["proof"] = proof.clone();
    }
    let count = package.len().div_ceil(WINDOW);
    let pages = count.div_ceil(PAGE as u64);
    let mut next = Value::Null;
    for page in (0..pages).rev() {
        let first = page * PAGE as u64;
        let mut chunks = Vec::with_capacity(PAGE);
        for index in first..count.min(first + PAGE as u64) {
            let offset = index * WINDOW;
            let part = package.read_at(offset, (package.len() - offset).min(WINDOW) as usize)?;
            let file = component(files, &format!("{folder}/{index}.bin"), &part)?;
            chunks.push(json!({"fileId":file,"hash":digest(&part),"size":part.len()}));
        }
        if pages == 1 {
            root["chunks"] = Value::Array(chunks);
            break;
        }
        let body = encode(
            &json!({"format":PAGED,"key":key,"origin":root["origin"],"sha256":hash,"bytes":package.len().to_string(),"page":page,"pages":pages,"chunks":chunks,"next":next}),
        )?;
        component(files, &format!("{folder}/page-{page}.json"), &body)?;
        next = json!(digest(&body));
    }
    if pages > 1 {
        root["format"] = json!(PAGED);
        root["bytes"] = json!(package.len().to_string());
        root["pages"] = json!(pages);
        root["firstPage"] = next;
    }
    Ok(root)
}

pub(in crate::workspace::catalog::lifecycle) struct Partial {
    root_hash: String,
    generation: String,
    directory: Staging,
    page: u64,
    next: Value,
    written: u64,
    hash: ring::digest::Context,
}
#[cfg(test)]
impl Host {
    pub(in crate::workspace::catalog) fn partial_size(&self, key: &str) -> Option<u64> {
        self.archives
            .resumes
            .lock()
            .unwrap()
            .get(key)
            .map(|part| part.written)
    }
}
impl Partial {
    fn append(
        &mut self,
        files: &records::Session<'_>,
        v: &Value,
        folder: &str,
        output: &mut File,
    ) -> Result<()> {
        let paged = v["format"] == PAGED;
        let pages = if paged {
            v["pages"].as_u64().ok_or(BAD)?
        } else {
            1
        };
        while self.page < pages {
            let i = self.page;
            let page = if paged {
                let (_, _, body) = files
                    .extension_file(&format!("{folder}/page-{i}.json"), None)?
                    .ok_or(WAITING)?;
                require(digest(&body) == self.next, CHANGED)?;
                let page = wire::decode_value(&body).map_err(|_| BAD)?;
                require(
                    shape(
                        &page,
                        "format key origin sha256 bytes page pages chunks next",
                        "",
                    ) && ["format", "key", "origin", "sha256", "bytes", "pages"]
                        .iter()
                        .all(|field| page[*field] == v[*field])
                        && page["page"] == i
                        && (if i + 1 == pages {
                            page["next"].is_null()
                        } else {
                            valid_digest(string(&page, "next"))
                        }),
                    BAD,
                )?;
                page
            } else {
                v.clone()
            };
            let chunks = array(&page, "chunks");
            let first = i * PAGE as u64;
            let length = if paged {
                length(v)?
            } else {
                first * WINDOW
                    + (chunks.len() as u64 - 1) * WINDOW
                    + chunks.last().ok_or(BAD)?["size"].as_u64().ok_or(BAD)?
            };
            require(
                chunks.len() == (length.div_ceil(WINDOW) - first).min(PAGE as u64) as usize,
                BAD,
            )?;
            validate_chunks(chunks)?;
            for (slot, c) in chunks.iter().enumerate() {
                let index = first + slot as u64;
                if index * WINDOW < self.written {
                    continue;
                }
                let (file, _, bytes) = files
                    .extension_file(&format!("{folder}/{index}.bin"), None)?
                    .ok_or(WAITING)?;
                require(
                    self.written == index * WINDOW
                        && c["fileId"] == file
                        && c["hash"] == digest(&bytes)
                        && c["size"] == bytes.len()
                        && bytes.len() as u64 == WINDOW.min(length - self.written),
                    CHANGED,
                )?;
                output.write_all(&bytes)?;
                self.hash.update(&bytes);
                self.written += bytes.len() as u64;
            }
            self.page += 1;
            self.next = page["next"].clone();
        }
        Ok(())
    }
}
pub(in crate::workspace::catalog::lifecycle) fn receive(
    host: &Host,
    files: &records::Session<'_>,
    v: &Value,
) -> Result<Verified> {
    let key = string(v, "key");
    let hash = string(v, "sha256");
    let market = v["origin"] == "marketplace";
    let folder = format!("extensions/{key}/{hash}");
    let (parent, generation) = host.extension_folder()?;
    let root_hash = digest(encode(v)?);
    let prior = host.archives.resumes.lock().unwrap().remove(key);
    let mut state = if let Some(part) =
        prior.filter(|p| p.root_hash == root_hash && p.generation == generation)
    {
        part
    } else {
        Partial {
            root_hash,
            generation,
            directory: Staging::new(&parent)?,
            page: 0,
            next: v["firstPage"].clone(),
            written: 0,
            hash: ring::digest::Context::new(&ring::digest::SHA256),
        }
    };
    let path = state.directory.path.join("archive");
    let mut output = if present(&path)? {
        let old = file_id(&path)?;
        let destination = File::options().append(true).open(&path)?;
        require(
            paths::identity(&destination)? == old && destination.metadata()?.len() == state.written,
            CHANGED,
        )?;
        destination
    } else {
        require(state.written == 0, CHANGED)?;
        File::create_new(&path)?
    };
    if v["format"] == PAGED {
        let size = length(v)?;
        require(!market || size <= archives::MARKET_BYTES, archives::QUOTA)?;
        require(
            snapshots::available(&parent)?.1.saturating_sub(16 << 20)
                >= size.saturating_sub(state.written),
            Error("insufficient_space"),
        )?;
    }
    if let Err(error) = state.append(files, v, &folder, &mut output) {
        if error == WAITING {
            output.sync_data()?;
            host.archives
                .resumes
                .lock()
                .unwrap()
                .insert(key.to_owned(), state);
        }
        return Err(error);
    }
    output.sync_all()?;
    drop(output);
    require(attachments::hex_digest(state.hash) == hash, CHANGED)?;
    archives::Incoming::rebuilt(state.directory, state.generation, hash)?.verify(host, market)
}
