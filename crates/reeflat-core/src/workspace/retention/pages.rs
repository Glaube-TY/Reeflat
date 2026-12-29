use super::*;
use ring::digest::{Context, SHA256};
use std::io::Write;

pub(super) const PAGES: &str = "maintenance-pages";
const FORMAT: &str = "retention-pages-1";
const ENTRY: usize = 32 + 8;
const PAGE: usize = ENTRY * 1024;

#[derive(Serialize, Deserialize)]
struct Seal {
    format: String,
    workspace: String,
    cut: String,
    count: u64,
    pages: u64,
    digest: String,
    wall: i64,
}

#[derive(Default)]
pub(super) struct Prior {
    pub wall: i64,
    stamp: String,
    file: Option<File>,
    bytes: u64,
}

impl Prior {
    pub(super) fn verify(&self, folder: &Path) -> Result<()> {
        let file = self.file.as_ref().ok_or(CHANGED)?;
        let pages = folder.join(PAGES);
        require(
            file.metadata()?.len() == self.bytes
                && identity(file)? == file_id(&pages)?
                && Pin::new(folder)?.placement_key(&pages)? == self.stamp,
            CHANGED,
        )
    }
}

pub(super) fn claim(root: &Root) -> Result<Vec<u8>> {
    let path = {
        let stores = root.inner.lock().unwrap();
        stores.check()?;
        stores.g.directory(&stores.path).join(LEDGER)
    };
    if !present(&path)? {
        return Ok(vec![]);
    }
    let sealed = read(&path, 16 << 10).unwrap_or_default();
    replace(&path, &[])?;
    Ok(sealed)
}

fn commit_page(chain: &mut Context, page: &[u8]) {
    chain.update(ring::digest::digest(&SHA256, page).as_ref());
}

pub(super) struct Writer {
    file: File,
    page: Vec<u8>,
    chain: Context,
    count: u64,
}

impl Writer {
    pub(super) fn new(folder: &Path) -> Result<Self> {
        Ok(Self {
            file: File::create_new(folder.join(PAGES))?,
            page: Vec::with_capacity(PAGE),
            chain: Context::new(&SHA256),
            count: 0,
        })
    }

    pub(super) fn append(&mut self, fingerprint: &[u8; 32], age: i64) -> Result<()> {
        self.page.extend_from_slice(fingerprint);
        self.page.extend_from_slice(&age.to_le_bytes());
        self.count += 1;
        if self.page.len() == PAGE {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if !self.page.is_empty() {
            commit_page(&mut self.chain, &self.page);
            self.file.write_all(&self.page)?;
            self.page.clear();
        }
        Ok(())
    }

    pub(super) fn publish(mut self, cut: &Cut, wall: i64) -> Result<()> {
        self.flush()?;
        self.file.sync_all()?;
        let folder = cut.generation.directory(&cut.base);
        let pin = Pin::new(&folder)?;
        let pages = folder.join(PAGES);
        if present(&pages)? {
            open_file(&pages)?;
        }
        let source = cut.stage.path.join(PAGES);
        require(identity(&self.file)? == file_id(&source)?, CHANGED)?;
        drop(self.file);
        fs::rename(source, pages)?;
        pin.sync()?;
        let seal = Seal {
            format: FORMAT.into(),
            workspace: cut.basis.clone(),
            cut: cut.checkpoint(),
            count: self.count,
            pages: self.count.div_ceil((PAGE / ENTRY) as u64),
            digest: attachments::hex_digest(self.chain),
            wall,
        };
        cut.save(LEDGER, &seal)
    }
}

impl Cut {
    pub(super) fn basis(&self) -> Result<String> {
        let mut hash = Context::new(&SHA256);
        hash.update(&serde_json::to_vec(&self.generation)?);
        let mut settings = self.readers[0].0.prepare(
            "SELECT setting_key,json_extract(value_json,'$.epoch'),json_extract(value_json,'$.role')
             FROM app_settings WHERE scope=? AND setting_key IN ('sync-v1-binding','bucket-binding')
             AND value_json<>'null' ORDER BY setting_key",
        )?;
        let mut bindings = settings.query([format!("device:{}", self.generation.device_id)])?;
        while let Some(binding) = bindings.next()? {
            let epoch = binding.get::<_, Option<String>>(1)?.ok_or(BAD)?;
            let marker = self.readers[1].0.query_row(
                "SELECT json_extract(value,'$.decisionId'),json_extract(value,'$.memberGeneration')
                 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
                [format!("sync-maintenance:{epoch}")],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
            ).optional()?;
            hash.update(&serde_json::to_vec(&(
                binding.get::<_, String>(0)?,
                epoch,
                binding.get::<_, Option<String>>(2)?,
                marker,
            ))?);
        }
        Ok(attachments::hex_digest(hash))
    }

    fn checkpoint(&self) -> String {
        let mut hash = Context::new(&SHA256);
        for revision in self.revisions {
            hash.update(&revision.to_le_bytes());
        }
        for (_, _, identity, version) in &self.readers {
            hash.update(format!("{identity:?}").as_bytes());
            hash.update(&version.to_le_bytes());
        }
        attachments::hex_digest(hash)
    }

    pub(super) fn resume(&self, sealed: &[u8]) -> Result<Prior> {
        if !sealed.is_empty()
            && let Ok(prior) = self.load_prior(sealed, &self.basis)
        {
            return Ok(prior);
        }
        self.survey.execute("DELETE FROM prior", [])?;
        Ok(Prior::default())
    }

    fn load_prior(&self, sealed: &[u8], basis: &str) -> Result<Prior> {
        let seal: Seal = serde_json::from_slice(
            &self
                .protection
                .unprotect(&scope(&self.generation, LEDGER), sealed)?,
        )?;
        require(
            seal.format == FORMAT
                && seal.workspace == basis
                && valid_digest(&seal.cut)
                && seal.pages == seal.count.div_ceil((PAGE / ENTRY) as u64),
            BAD,
        )?;
        let folder = self.generation.directory(&self.base);
        let pages = folder.join(PAGES);
        let mut file = open_file(&pages)?;
        file.try_lock_shared().map_err(|_| IN_USE)?;
        let stamp = Pin::new(&folder)?.placement_key(&pages)?;
        let bytes = seal.count.checked_mul(ENTRY as u64).ok_or(BAD)?;
        require(file.metadata()?.len() == bytes, BAD)?;
        let mut remaining = bytes;
        let mut page = vec![0; PAGE];
        let mut chain = Context::new(&SHA256);
        let mut last = None;
        let mut select = self
            .survey
            .prepare("SELECT fingerprint FROM candidates ORDER BY fingerprint")?;
        let mut candidates = select.query_map([], |r| r.get::<_, [u8; 32]>(0))?;
        let mut current = candidates.next().transpose()?;
        let mut insert = self.survey.prepare("INSERT INTO prior VALUES(?,?)")?;
        while remaining != 0 {
            let length = remaining.min(PAGE as u64) as usize;
            file.read_exact(&mut page[..length])?;
            remaining -= length as u64;
            commit_page(&mut chain, &page[..length]);
            for record in page[..length].chunks_exact(ENTRY) {
                let fingerprint: [u8; 32] = record[..32].try_into().map_err(|_| BAD)?;
                let age = i64::from_le_bytes(record[32..].try_into().map_err(|_| BAD)?);
                require(age >= 0 && last.is_none_or(|id| id < fingerprint), BAD)?;
                last = Some(fingerprint);
                while current.is_some_and(|id| id < fingerprint) {
                    current = candidates.next().transpose()?;
                }
                if current == last {
                    insert.execute(params![fingerprint, age])?;
                }
            }
        }
        require(attachments::hex_digest(chain) == seal.digest, BAD)?;
        let prior = Prior {
            wall: seal.wall,
            stamp,
            file: Some(file),
            bytes,
        };
        prior.verify(&folder)?;
        Ok(prior)
    }
}
