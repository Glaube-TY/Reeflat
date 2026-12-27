use super::*;
use std::io::{BufReader, BufWriter, Write};
const PAGE: usize = 128 << 10;

fn visit(
    source: File,
    mut consume: impl FnMut(String, Vec<Change>, &mut BufReader<File>) -> Result<()>,
) -> Result<()> {
    let mut input = BufReader::new(source);
    let mut count = 0u64;
    loop {
        let mut encoded = Vec::new();
        loop {
            let mut header = [0; 4];
            input.read_exact(&mut header)?;
            let size = u32::from_be_bytes(header) as usize;
            if size == 0 {
                break;
            }
            let start = encoded.len();
            require(size <= PAGE && start + size <= sync::MAX_BATCH, INVALID)?;
            encoded.resize(start + size, 0);
            input.read_exact(&mut encoded[start..])?;
        }
        if encoded.is_empty() {
            break;
        }
        let (request, changes): (String, Vec<Change>) = serde_json::from_slice(&encoded)?;
        require(
            is_id(&request) && (1..=512).contains(&changes.len()),
            INVALID,
        )?;
        consume(request, changes, &mut input)?;
        count = count.checked_add(1).ok_or(INVALID)?;
    }
    require(count > 0 && input.read(&mut [0])? == 0, INVALID)
}

pub(super) fn build(root: &Root, space: &str, folder: &Path) -> Result<(sync::Blob, File)> {
    let path = folder.join("manifest");
    let mut output = BufWriter::new(File::create_new(&path)?);
    let stores = root.inner.lock().unwrap();
    stores.check()?;
    let base = stores.path.clone();
    let generation = stores.g.clone();
    drop(stores);
    let db = database::read_state(&base, &generation)?;
    let snapshot = db.unchecked_transaction()?;
    database::verify_generation(&snapshot, 1, &generation)?;
    let mut count = 0u64;
    Stores::visit_migration(&snapshot, &base, &generation, space, |request, changes| {
        let bytes = serde_json::to_vec(&(&request, &changes))?;
        require(
            bytes.len() <= sync::MAX_BATCH && (1..=512).contains(&changes.len()),
            INVALID,
        )?;
        for chunk in bytes.chunks(PAGE) {
            output.write_all(&(chunk.len() as u32).to_be_bytes())?;
            output.write_all(chunk)?;
        }
        output.write_all(&[0; 4])?;
        for blob in changes
            .iter()
            .flat_map(|change| &change.blobs)
            .filter(|b| b.bytes.0 <= 65536)
        {
            let mut object = sync::verified_object(&base, blob)?;
            require(
                std::io::copy(&mut object, &mut output)? == blob.bytes.0 as u64,
                CONFLICT,
            )?;
        }
        count = count.checked_add(1).ok_or(INVALID)?;
        Ok(())
    })?;
    snapshot.commit()?;
    require(root.generation() == generation, CONFLICT)?;
    require(count > 0, CONFLICT)?;
    output.write_all(&[0; 4])?;
    output.flush()?;
    drop(output);
    let (size, sha256) = recovery::hash_file(&path)?;
    Ok((
        sync::Blob {
            sha256,
            bytes: sync::Sequence(i64::try_from(size).map_err(|_| INVALID)?),
        },
        open_file(&path)?,
    ))
}

pub(super) fn contents(
    source: File,
    mut send: impl FnMut(&sync::Blob) -> Result<()>,
) -> Result<()> {
    visit(source, |_, changes, input| {
        for blob in changes.iter().flat_map(|change| &change.blobs) {
            if blob.bytes.0 > 65536 {
                send(blob)?
            } else {
                let mut content = vec![0; blob.bytes.0 as usize];
                input.read_exact(&mut content)?;
                require(digest(content) == blob.sha256, CONFLICT)?;
            }
        }
        Ok(())
    })
}

pub(super) struct Rollback<'a> {
    pub folder: &'a Path,
    pub candidate: &'a Path,
    pub manifest: &'a sync::Blob,
    pub committed: bool,
}

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if !self.committed
            && let Ok(source) = sync::verified_object(self.folder, self.manifest)
        {
            let _ = contents(source, |blob| {
                let _ = sync::relocate_object(self.candidate, self.folder, blob);
                Ok(())
            });
        }
    }
}

pub(super) fn install(
    root: &Root,
    folder: &Path,
    manifest: &sync::Blob,
    binding: &Value,
    mut flush: impl FnMut() -> Result<()>,
) -> Result<()> {
    let source = sync::verified_object(folder, manifest)?;
    let destination = root.inner.lock().unwrap().path.clone();
    visit(source, |request, changes, input| {
        for blob in changes.iter().flat_map(|change| &change.blobs) {
            if blob.bytes.0 > 65536 {
                sync::relocate_object(folder, &destination, blob)?;
            } else {
                let mut content = vec![0; blob.bytes.0 as usize];
                input.read_exact(&mut content)?;
                require(digest(&content) == blob.sha256, CONFLICT)?;
                root.store_sync_object(blob, content.as_slice())?;
            }
        }
        apply_import(root, binding, vec![(request, changes)], &mut flush)
    })
}
