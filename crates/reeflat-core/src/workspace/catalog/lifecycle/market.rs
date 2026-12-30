use super::*;
mod cache;
#[cfg(test)]
mod tests;
mod trust;
use trust::Index;

const PROOF: Error = Error("unverified_marketplace_release");
const REVOKED: Error = Error("revoked_marketplace_release");
const UNSET: Error = Error("marketplace_unconfigured");
const OFFLINE: Error = Error("marketplace_offline");
const DOMAIN: &str = "https://market.reeflat.cn";
const ROOT_KEY: Option<&str> = Some("X1R8skBEux3BnvUGEMpEqZKDG1DkxXJ6MrTKbSRs204=");
const MAX_CACHE: usize = 17 << 20;

#[derive(Clone)]
struct Origin {
    url: String,
    root: String,
    preview: bool,
}
fn configured() -> Option<Origin> {
    #[cfg(all(windows, debug_assertions))]
    if std::env::current_exe().ok()?.file_name()?.to_str()? == "ReeflatDev.exe"
        && let Ok(port) = std::env::var("REEFLAT_MARKET_PREVIEW_PORT")
    {
        let port = port.parse::<u16>().ok().filter(|p| *p > 0)?;
        return Some(Origin {
            url: format!("http://127.0.0.1:{port}"),
            root: std::env::var("REEFLAT_MARKET_PREVIEW_ROOT").ok()?,
            preview: true,
        });
    }
    ROOT_KEY.map(|key| Origin {
        url: DOMAIN.into(),
        root: key.into(),
        preview: false,
    })
}
#[derive(Default)]
pub(in crate::workspace::catalog) struct Market {
    index: Mutex<Option<Arc<Index>>>,
    assets: cache::Assets,
    client: Mutex<Option<(Option<ureq::Proxy>, ureq::Agent)>>,
    #[cfg(test)]
    endpoint: Mutex<Option<Origin>>,
}
fn limit(path: &str) -> Result<usize> {
    if matches!(path, "head.json" | "keys.json") {
        return Ok(256 << 10);
    }
    let (name, ext) = path.rsplit_once('.').ok_or(INVALID)?;
    let (dir, hash) = name.rsplit_once('/').ok_or(INVALID)?;
    require(
        valid_digest(hash)
            && hash
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')),
        INVALID,
    )?;
    match (dir, ext) {
        ("snapshots", "json") => Ok(16 << 20),
        ("assets", "md" | "png" | "webp" | "jpg" | "jpeg") => Ok(768 << 10),
        ("objects", "zip") => Ok(archives::MARKET_BYTES as usize),
        _ => Err(INVALID),
    }
}
fn valid_tag(s: &str) -> bool {
    let text = s.strip_prefix("W/").unwrap_or(s);
    (2..=256).contains(&text.len())
        && text.starts_with('"')
        && text.ends_with('"')
        && text[1..text.len() - 1]
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"')
}
impl Origin {
    fn slot(&self) -> String {
        format!(
            "marketplace/{}",
            digest(format!("{}:{}", self.url, self.root))
        )
    }
    #[expect(deprecated)]
    fn client(&self, h: &Host, proxy: Option<ureq::Proxy>) -> ureq::Agent {
        let mut pool = h.market.client.lock().unwrap();
        if let Some((active, client)) = pool.as_ref()
            && *active == proxy
        {
            return client.clone();
        }
        let client: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(proxy.clone())
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .root_certs(ureq::tls::RootCerts::WebPki)
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .build()
            .into();
        *pool = Some((proxy, client.clone()));
        client
    }
    fn request(
        &self,
        h: &Host,
        path: &str,
        validator: Option<&str>,
    ) -> Result<(Option<ureq::Body>, Option<String>)> {
        let max = limit(path)?;
        let local = cfg!(any(debug_assertions, test))
            && self
                .url
                .strip_prefix("http://127.0.0.1:")
                .is_some_and(|p| p.parse::<u16>().is_ok_and(|n| n != 0));
        require(local || self.url == DOMAIN, DENIED)?;
        let url = format!("{}/{path}", self.url);
        let proxy = if local
            || ApplicationSettings::open(&h.options.settings)?.network_proxy(None)? == "direct"
        {
            None
        } else if let Some(platform) = &h.options.platform {
            platform
                .provider_proxy(&url)?
                .map(|p| ureq::Proxy::new(&p).map_err(|_| OFFLINE))
                .transpose()?
        } else {
            ureq::Proxy::try_from_env()
        };
        let client = self.client(h, proxy);
        let mut request = client
            .get(&url)
            .config()
            .timeout_global(Some(Duration::from_secs(if path.ends_with(".zip") {
                180
            } else {
                12
            })))
            .build()
            .header("Accept-Encoding", "identity");
        if path == "head.json" {
            request = request.header("Cache-Control", "no-cache");
        }
        if let Some(tag) = validator {
            require(path == "head.json", INVALID)?;
            request = request.header("If-None-Match", tag);
        }
        let response = request.call().map_err(|_| OFFLINE)?;
        #[cfg(test)]
        if !local {
            println!(
                "MARKET_GET {path} status={} conditional={}",
                response.status().as_u16(),
                validator.is_some()
            );
        }
        let tag = response
            .headers()
            .get("etag")
            .and_then(|value| value.to_str().ok())
            .filter(|s| valid_tag(s))
            .map(str::to_owned);
        if response.status().as_u16() == 304 {
            require(
                validator.is_some() && (tag.is_none() || tag.as_deref() == validator),
                PROOF,
            )?;
            return Ok((None, tag));
        }
        let status = response.status();
        if status.is_server_error() || status.as_u16() == 429 {
            return Err(OFFLINE);
        }
        require(
            status.as_u16() == 200
                && response
                    .headers()
                    .get("content-encoding")
                    .is_none_or(|v| v == "identity"),
            PROOF,
        )?;
        if let Some(size) = response.body().content_length() {
            require(
                size <= max as u64,
                if path.ends_with(".zip") {
                    archives::QUOTA
                } else {
                    LARGE
                },
            )?;
        }
        Ok((Some(response.into_body()), tag))
    }
    fn response(&self, h: &Host, path: &str) -> Result<ureq::Body> {
        self.request(h, path, None)?.0.ok_or(PROOF)
    }
    fn get(&self, h: &Host, path: &str) -> Result<Vec<u8>> {
        self.read(path, self.response(h, path)?)
    }
    fn read(&self, path: &str, mut body: ureq::Body) -> Result<Vec<u8>> {
        require(!path.ends_with(".zip"), INVALID)?;
        let max = limit(path)?;
        let mut raw = Vec::new();
        body.as_reader()
            .take(max as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| OFFLINE)?;
        require(raw.len() <= max, LARGE)?;
        Ok(raw)
    }
    fn download(&self, h: &Host, head: Value) -> Result<Value> {
        let keys = trust::decode(&self.get(h, "keys.json")?)?;
        trust::header(&self.root, &keys, &head, elapsed().as_millis() as i64)?;
        let raw = self.get(h, string(&head, "snapshotPath"))?;
        require(head["snapshotSha256"] == digest(&raw), PROOF)?;
        let snapshot = trust::decode(&raw)?;
        Ok(json!({"head":head,"keys":keys,"snapshot":snapshot}))
    }
}
impl Host {
    fn market_source(&self) -> Result<Origin> {
        #[cfg(test)]
        let source = self.market.endpoint.lock().unwrap().clone();
        #[cfg(not(test))]
        let source = configured();
        source.ok_or(UNSET)
    }
    pub(super) fn load_market(&self) -> Result<()> {
        let source = self.market_source()?;
        let doc = ApplicationSettings::open(&self.options.settings)?.change(
            &source.slot(),
            MAX_CACHE,
            |raw| {
                if raw.is_empty() {
                    return Err(OFFLINE);
                }
                Ok((serde_json::from_slice::<Value>(raw)?, None))
            },
        )?;
        let index = Index::verify(&source.root, &doc, true)?;
        require(doc["floor"] == index.floor, PROOF)?;
        *self.market.index.lock().unwrap() = Some(Arc::new(index));
        Ok(())
    }
    fn catalog_index(&self) -> Result<Arc<Index>> {
        self.market.index.lock().unwrap().clone().ok_or(PROOF)
    }
    pub(in crate::workspace::catalog) fn admit_release(
        &self,
        key: &str,
        proof: &Value,
    ) -> Result<()> {
        let source = self.market_source().map_err(|_| PROOF)?;
        require(!source.preview, PROOF)?;
        self.catalog_index()?.admit(key, proof)
    }
    pub(super) fn confirm_catalog(&self, key: &str, proof: &Value, floor: &Value) -> Result<()> {
        let index = self.catalog_index()?;
        index.fresh()?;
        self.admit_release(key, proof)?;
        require(&index.floor == floor, CONFLICT)
    }
    fn refresh_catalog(self: &Arc<Self>, source: &Origin) -> Result<Arc<Index>> {
        let cached = self
            .catalog_index()
            .ok()
            .filter(|index| index.fresh().is_ok());
        let validator = cached
            .as_ref()
            .and_then(|index| index.etag.lock().unwrap().clone());
        let (response, etag) = source.request(self, "head.json", validator.as_deref())?;
        let head = match response {
            Some(body) => trust::decode(&source.read("head.json", body)?)?,
            None => cached.as_ref().ok_or(PROOF)?.head.clone(),
        };
        if let Some(index) = cached.filter(|index| index.head == head) {
            let _guard = self.mutation.lock().unwrap();
            require(self.catalog_index()?.floor == index.floor, CONFLICT)?;
            index.fresh()?;
            if etag.is_some() && validator != etag {
                ApplicationSettings::open(&self.options.settings)?.change(
                    &source.slot(),
                    MAX_CACHE,
                    |raw| {
                        let mut doc: Value = serde_json::from_slice(raw)?;
                        require(doc["floor"] == index.floor, CONFLICT)?;
                        doc["etag"] = json!(etag);
                        Ok(((), Some(serde_json::to_vec(&doc)?)))
                    },
                )?;
                *index.etag.lock().unwrap() = etag;
            }
            return Ok(index);
        }
        let mut doc = source.download(self, head)?;
        doc["etag"] = json!(etag);
        let index = Arc::new(Index::verify(&source.root, &doc, false)?);
        doc["floor"] = index.floor.clone();
        let encoded = serde_json::to_vec(&doc)?;
        let _guard = self.mutation.lock().unwrap();
        index.fresh()?;
        ApplicationSettings::open(&self.options.settings)?.change(
            &source.slot(),
            MAX_CACHE,
            |raw| {
                if !raw.is_empty() {
                    let previous: Value = serde_json::from_slice(raw)?;
                    trust::advance(&previous["floor"], &index.floor)?;
                    if previous["floor"] == index.floor {
                        return Ok(((), None));
                    }
                }
                Ok(((), Some(encoded)))
            },
        )?;
        let previous = self.market.index.lock().unwrap().replace(index.clone());
        if !source.preview && previous.is_none_or(|prior| prior.floor != index.floor) {
            let records = self.registry.lock().unwrap().clone();
            for (key, r) in records {
                if r["origin"] == "marketplace"
                    && let Err(error) = index.admit(&key, &r["proof"])
                {
                    self.hub
                        .lock()
                        .unwrap()
                        .issues
                        .insert(key, error.0.to_owned());
                }
            }
            self.retire();
            self.reconcile()?;
            self.refresh();
        }
        Ok(index)
    }
    fn market_page(
        &self,
        index: &Index,
        v: &Value,
        offline: bool,
        preview: bool,
        checked: bool,
    ) -> Result<Value> {
        index.fresh()?;
        let kind = string(v, "kind");
        let query = string(v, "query").trim().to_lowercase();
        let after = string(v, "after");
        let before = string(v, "before");
        require(
            matches!(kind, "plugin" | "theme")
                && query.len() <= 512
                && (before.is_empty() || after.is_empty())
                && ((before.is_empty() && after.is_empty())
                    || v["sequence"] == index.floor["sequence"]),
            INVALID,
        )?;
        let mut rows = Vec::new();
        let mut more = false;
        use std::ops::Bound::{Excluded, Unbounded};
        let entries: Box<dyn Iterator<Item = _> + '_> = if before.is_empty() {
            Box::new(index.rows.range::<str, _>((Excluded(after), Unbounded)))
        } else {
            Box::new(
                index
                    .rows
                    .range::<str, _>((Unbounded, Excluded(before)))
                    .rev(),
            )
        };
        for (key, row) in entries {
            if row["kind"] != kind {
                continue;
            }
            let m = &row["metadata"];
            if !query.is_empty()
                && ![
                    key.as_str(),
                    string(m, "author"),
                    string(&m["name"], "zh"),
                    string(&m["name"], "en"),
                    string(&m["description"], "zh"),
                    string(&m["description"], "en"),
                ]
                .iter()
                .any(|s| s.to_lowercase().contains(&query))
            {
                continue;
            }
            if rows.len() == 12 {
                more = true;
                break;
            }
            let old = self.previous(key);
            let prior = old.as_ref().unwrap_or(&Value::Null);
            let issue = if !row["release"].is_object() {
                Some("unavailable")
            } else if old.is_some()
                && (prior["origin"] != "marketplace"
                    || prior["proof"]["ownerId"] != row["ownerId"]
                    || prior["proof"]["repoId"] != row["repoId"])
            {
                Some("extension_origin_conflict")
            } else if m["requiredFeatures"].as_array().is_some_and(Vec::is_empty) {
                compatible(&json!({"minAppVersion":m["minAppVersion"]}))
                    .err()
                    .map(|e| e.0)
            } else {
                compatible(m).err().map(|e| e.0)
            };
            rows.push(json!({"key":key,"kind":kind,"health":row["health"],"repository":row["repository"],"metadata":m,"iconSha256":row["display"][string(m,"appIcon")]["sha256"],"sha256":row["release"]["sha256"],"version":row["release"]["version"],"issue":issue,"installed":prior["installed"]==true,"current":prior["installed"]==true&&prior["digest"]==row["release"]["sha256"],"expectedRevision":prior["revision"]}));
        }
        if !before.is_empty() {
            rows.reverse();
        }
        let next = if !before.is_empty() || more {
            rows.last().map(|row| &row["key"])
        } else {
            None
        };
        let previous = if !after.is_empty() || more && !before.is_empty() {
            rows.first().map(|row| &row["key"])
        } else {
            None
        };
        Ok(
            json!({"checked":checked,"items":rows,"next":next,"previous":previous,"context":self.context,"offline":offline,"preview":preview,"publishedAt":index.head["publishedAt"],"sequence":index.floor["sequence"]}),
        )
    }
    fn market_asset(&self, source: &Origin, v: &Value) -> Result<Value> {
        require(shape(v, "key sha256 name", ""), INVALID)?;
        let index = self.catalog_index()?;
        index.fresh()?;
        let row = index.rows.get(string(v, "key")).ok_or(MISSING)?;
        require(
            valid_digest(string(v, "sha256")) && row["release"]["sha256"] == v["sha256"],
            CONFLICT,
        )?;
        let file = &row["display"][string(v, "name")];
        let path = string(file, "path");
        let hash = string(file, "sha256");
        limit(path)?;
        let size = number(file, "size") as usize;
        let settings = &self.options.settings;
        let bytes = if let Some(bytes) = self.market.assets.read(settings, hash, size) {
            bytes
        } else {
            let bytes = source.get(self, path)?;
            require(bytes.len() == size && digest(&bytes) == hash, PROOF)?;
            self.market.assets.save(settings, hash, &bytes);
            bytes
        };
        require(
            bytes.len() == number(file, "size") as usize
                && self.catalog_index()?.floor == index.floor,
            CONFLICT,
        )?;
        if path.ends_with(".md") {
            Ok(json!({"text":String::from_utf8(bytes).map_err(|_|PROOF)?}))
        } else {
            let mime = match path.rsplit('.').next() {
                Some("png") => "image/png",
                Some("webp") => "image/webp",
                _ => "image/jpeg",
            };
            Ok(json!({"image":format!("data:{mime};base64,{}",STANDARD.encode(bytes))}))
        }
    }
    pub(in crate::workspace::catalog) fn marketplace(
        self: &Arc<Self>,
        ctx: &Context,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let write = op == "platform.marketplace.install";
        let docker = self.options.backend == "docker";
        require(
            allowed(ctx, docker, write) && (!write || !ctx.read_only),
            DENIED,
        )?;
        let source = self.market_source()?;
        match op {
            "platform.marketplace.catalog" => {
                require(
                    shape(v, "kind", "query after before sequence refresh"),
                    INVALID,
                )?;
                let checked = v["refresh"] == true
                    || self
                        .catalog_index()
                        .and_then(|index| index.fresh())
                        .is_err();
                let (index, offline) = if checked {
                    match self.refresh_catalog(&source) {
                        Ok(current) => (current, false),
                        Err(OFFLINE) => (self.catalog_index().map_err(|_| OFFLINE)?, true),
                        Err(e) => return Err(e),
                    }
                } else {
                    (self.catalog_index()?, false)
                };
                self.market_page(&index, v, offline, source.preview, checked)
            }
            "platform.marketplace.asset" => self.market_asset(&source, v),
            "platform.marketplace.install" => {
                require(!source.preview && self.permitted(), DENIED)?;
                require(
                    shape(v, "key sha256 expectedRevision context", "")
                        && v["context"] == self.context
                        && valid_digest(string(v, "sha256")),
                    INVALID,
                )?;
                let index = self.refresh_catalog(&source)?;
                let key = string(v, "key");
                let row = index.rows.get(key).ok_or(MISSING)?;
                require(row["health"] != "revoked", REVOKED)?;
                require(
                    row["health"] == "healthy" && row["release"]["sha256"] == v["sha256"],
                    CONFLICT,
                )?;
                let mut body =
                    source.response(self, &format!("objects/{}.zip", string(v, "sha256")))?;
                let upload = self.incoming(body.content_length(), body.as_reader(), true)?;
                require(upload.hash() == v["sha256"], PROOF)?;
                let verified = upload.verify(self, true)?;
                let package = &verified.package;
                require(
                    package.key() == key
                        && package.manifest["version"] == row["release"]["version"]
                        && (package.manifest["runtime"] == "static") == (row["kind"] == "theme"),
                    PROOF,
                )?;
                let current = self.refresh_catalog(&source)?;
                self.admit_release(key, &row["proof"])?;
                require(current.floor == index.floor, CONFLICT)?;
                let _extension = self.extension_control.lock().unwrap();
                require(allowed(ctx, docker, true) && self.permitted(), DENIED)?;
                let mut request = v.clone();
                request["enable"] = json!(true);
                request["floor"] = index.floor.clone();
                self.apply_package(
                    &verified,
                    ctx,
                    &request,
                    false,
                    Source::Market(row["proof"].clone()),
                )?;
                Ok(json!({"key":key,"sha256":v["sha256"]}))
            }
            _ => Err(INVALID),
        }
    }
}
