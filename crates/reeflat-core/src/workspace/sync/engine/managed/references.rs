use super::*;
use std::io::{BufRead, BufReader};

const PAGE: usize = 128;
const FIELD: &str = "assetReferencePages";
const PREFIX: &str = "platform:managed-file/";

pub(super) fn scan(file: &mut Value, source: impl Read, blob: &Blob) -> Result<()> {
    let assets = extract(file, source, blob)?;
    file["assetReferences"] = json!(assets);
    Ok(())
}

fn extract(file: &mut Value, mut source: impl Read, blob: &Blob) -> Result<BTreeSet<String>> {
    const TOKEN: usize = b"rf-asset:".len() + 36;
    let mut buffer = vec![0; blob.bytes.0.clamp(1, BLOCK_BYTES as i64) as usize + TOKEN - 1];
    let mut retained = 0;
    let mut remaining = u64::try_from(blob.bytes.0).map_err(|_| INTEGRITY)?;
    let mut assets = BTreeSet::new();
    let mut revisions = revisions::Revisions::new(true);
    let mut checksum = ring::digest::Context::new(&ring::digest::SHA256);
    while remaining > 0 {
        let count = remaining.min(BLOCK_BYTES as u64) as usize;
        let end = retained + count;
        source.read_exact(&mut buffer[retained..end])?;
        checksum.update(&buffer[retained..end]);
        revisions.update(&buffer[retained..end]);
        for rest in buffer[..end].split(|byte| *byte == b'r').skip(1) {
            if let Some(raw) = rest
                .strip_prefix(b"f-asset:")
                .and_then(|tail| tail.get(..36))
                && let Ok(asset) = std::str::from_utf8(raw)
                && is_id(asset)
                && !assets.contains(asset)
            {
                assets.insert(asset.to_owned());
            }
        }
        retained = end.min(TOKEN - 1);
        buffer.copy_within(end - retained..end, 0);
        remaining -= count as u64;
    }
    require(
        source.read(&mut buffer[..1])? == 0 && attachments::hex_digest(checksum) == blob.sha256,
        INTEGRITY,
    )?;
    let result = revisions.finish();
    for field in ["bodyRevision", "metadataRevision"] {
        if let Some(value) = result.get(field) {
            file[field] = value.clone();
        }
    }
    Ok(assets)
}

#[derive(Default)]
struct AssetDigest(Sha256);
impl AssetDigest {
    fn add(&mut self, asset: &str) -> Result<()> {
        require(is_id(asset), INTEGRITY)?;
        self.0.update(asset.as_bytes());
        Ok(())
    }
    fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

fn fingerprint(source: impl Read, blob: &Blob) -> Result<String> {
    let mut digest = AssetDigest::default();
    for id in extract(&mut json!({}), source, blob)? {
        digest.add(&id)?;
    }
    Ok(digest.finish())
}
static PROOFS: Mutex<BTreeMap<String, (windows::FileProof, String)>> = Mutex::new(BTreeMap::new());

fn body_digest(path: &Path, blob: &Blob) -> Result<String> {
    let name = object(path, &blob.sha256)?;
    let source = open_file(&name)?;
    source.try_lock_shared().map_err(|_| IN_USE)?;
    let witness = windows::proof(&source)?;
    require(source.metadata()?.len() == blob.bytes.0 as u64, INTEGRITY)?;
    if let Some((verified, ids)) = PROOFS.lock().unwrap().get(&blob.sha256)
        && *verified == witness
    {
        return Ok(ids.clone());
    }
    let ids = fingerprint(&source, blob)?;
    require(
        windows::proof(&source)? == witness && file_id(&name)? == identity(&source)?,
        CHANGED,
    )?;
    let mut proofs = PROOFS.lock().unwrap();
    if proofs.len() >= 1024 {
        proofs.pop_first();
    }
    proofs.insert(blob.sha256.clone(), (witness, ids.clone()));
    Ok(ids)
}

pub(in crate::workspace::sync) fn preflight(path: &Path, unit: &Unit) -> Result<()> {
    if unit.changes.iter().any(|change| {
        change.domain == "platform"
            && change.kind == "managed-file"
            && (change.fields.contains_key("assetReferences")
                || change.fields.contains_key("bodyRevision")
                || change
                    .fields
                    .get("fileExtension")
                    .is_some_and(|f| f.value == "md"))
    }) {
        for change in unit.changes.iter().filter(|c| {
            c.domain == "platform"
                && c.kind == "file-object"
                && c.fields
                    .get("relativePath")
                    .and_then(|f| f.value.as_str())
                    .is_some_and(|s| s.starts_with("notes/.reeflat/versions/"))
        }) {
            for blob in &change.blobs {
                body_digest(path, blob)?;
            }
        }
    }
    Ok(())
}

fn field<'a>(change: &'a Change, name: &str) -> &'a Value {
    change
        .fields
        .get(name)
        .map_or(&Value::Null, |field| &field.value)
}
fn inline(assets: &Value) -> Result<String> {
    let mut digest = AssetDigest::default();
    let mut prior = "";
    if !assets.is_null() {
        for asset in assets.as_array().ok_or(INTEGRITY)? {
            let id = asset.as_str().ok_or(INTEGRITY)?;
            require(id > prior, INTEGRITY)?;
            digest.add(id)?;
            prior = id;
        }
    }
    Ok(digest.finish())
}
fn verify_recorded_targets(db: &Connection, source: impl Read, blob: &Blob) -> Result<()> {
    for asset in extract(&mut json!({}), source, blob)? {
        require(baseline_target(db, &asset)?, MISSING)?;
    }
    Ok(())
}

fn verify_document(
    path: &Path,
    db: &Connection,
    unit: &Unit,
    file: &Change,
    version: &Change,
    expected: Option<String>,
) -> Result<()> {
    let object = unit
        .changes
        .iter()
        .find(|c| {
            c.domain == "platform"
                && c.kind == "file-object"
                && field(version, "objectId").as_str() == Some(c.entity_id.as_str())
        })
        .ok_or(INTEGRITY)?;
    let notes = match db.prepare_cached("SELECT module_key='notes' AND file_extension='md' AND logical_path NOT LIKE 'attachments/%' FROM managed_files WHERE file_id=?")?.query_row([&file.entity_id],|row|row.get::<_,bool>(0)).optional()? {
        Some(markdown)=>markdown,
        None=>field(file,"moduleKey")=="notes" && field(file,"fileExtension")=="md" && !field(file,"path").as_str().is_some_and(|s|s.starts_with("attachments/")),
    };
    if !notes {
        return require(!version.fields.contains_key(FIELD), INTEGRITY);
    }
    let blob = Blob {
        sha256: field(object, "contentHash")
            .as_str()
            .ok_or(INTEGRITY)?
            .into(),
        bytes: Sequence(field(object, "size").as_i64().ok_or(INTEGRITY)?),
    };
    require(
        file.fields
            .get("body")
            .is_none_or(|body| body.value == json!(blob)),
        INTEGRITY,
    )?;
    let actual = if let Some(contents) = field(object, "packedContent").as_str() {
        require(
            contents.len() <= 87384 && object.blobs.is_empty(),
            INTEGRITY,
        )?;
        let bytes = B64.decode(contents).map_err(|_| INTEGRITY)?;
        if expected.is_none() {
            return verify_recorded_targets(db, bytes.as_slice(), &blob);
        }
        fingerprint(bytes.as_slice(), &blob)?
    } else {
        require(
            object.blobs.as_slice() == std::slice::from_ref(&blob),
            INTEGRITY,
        )?;
        if expected.is_none() {
            return verify_recorded_targets(db, verified_object(path, &blob)?, &blob);
        }
        body_digest(path, &blob)?
    };
    require(Some(actual) == expected, INTEGRITY)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    file_id: String,
    version_id: String,
    number: Sequence,
    previous: String,
    entries: Vec<(String, String)>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Directory {
    format: String,
    file_id: String,
    version_id: String,
    count: Sequence,
    pages: Sequence,
    last: String,
    blob: Blob,
}

fn write(
    base: &Path,
    file: &str,
    version: &str,
    ids: &[Value],
    heads: &BTreeMap<&str, &str>,
) -> Result<Directory> {
    let stage = Staging::new(&base.join("files/.platform/transfers"))?;
    let name = stage.path.join("pages");
    let mut sink = File::create_new(&name)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut previous = String::new();
    for (number, chunk) in ids.chunks(PAGE).enumerate() {
        let mut entries = Vec::with_capacity(chunk.len());
        for id in chunk {
            let asset = id.as_str().filter(|asset| is_id(asset)).ok_or(INVALID)?;
            let head = *heads
                .get(asset)
                .filter(|head| head.is_empty() || hash_valid(head))
                .ok_or(MISSING)?;
            entries.push((asset.into(), head.into()));
        }
        let page = Page {
            file_id: file.into(),
            version_id: version.into(),
            number: Sequence(number as i64),
            previous,
            entries,
        };
        let mut bytes = encode(&page)?;
        bytes.push(b'\n');
        previous = digest(&bytes);
        hash.update(&bytes);
        sink.write_all(&bytes)?;
    }
    let blob = Blob {
        sha256: attachments::hex_digest(hash),
        bytes: Sequence(i64::try_from(sink.metadata()?.len()).map_err(|_| LIMIT)?),
    };
    let dest = transfer_path(base, &blob.sha256)?;
    if present(&dest)? {
        verify_object(base, &blob)?;
    } else {
        sink.sync_all()?;
        drop(sink);
        fs::rename(name, dest)?;
    }
    Ok(Directory {
        format: FILE_PAGES.into(),
        file_id: file.into(),
        version_id: version.into(),
        count: Sequence(ids.len() as i64),
        pages: Sequence(ids.len().div_ceil(PAGE) as i64),
        last: previous,
        blob,
    })
}

pub(in crate::workspace::sync::engine) fn seal(
    base: &Path,
    unit: &mut Unit,
) -> Result<Vec<Dependency>> {
    let mut groups = BTreeMap::new();
    for change in &mut unit.changes {
        if change.domain == "platform"
            && change.kind == "managed-file"
            && let Some(field) = change.fields.get_mut("assetReferences")
            && field.value.as_array().ok_or(INVALID)?.len() > PAGE
        {
            let ids = std::mem::take(field.value.as_array_mut().ok_or(INVALID)?);
            groups.insert(change.entity_id.clone(), ids);
        }
    }
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let deps = &mut unit.transaction.dependencies;
    let heads: BTreeMap<_, _> = deps
        .iter()
        .filter(|dep| !dep.write)
        .filter_map(|dep| Some((dep.key.strip_prefix(PREFIX)?, dep.head.as_str())))
        .collect();
    let mut paged = BTreeSet::new();
    for change in &mut unit.changes {
        if change.domain == "platform" && change.kind == "managed-file-version" {
            let file = change
                .fields
                .get("fileId")
                .and_then(|field| field.value.as_str())
                .ok_or(INVALID)?;
            if let Some(ids) = groups.remove(file) {
                let root = write(base, file, &change.entity_id, &ids, &heads)?;
                for id in ids {
                    paged.insert(format!("{PREFIX}{}", id.as_str().ok_or(INVALID)?));
                }
                let clock = change.fields.get("versionId").ok_or(INVALID)?.clock;
                change.fields.insert(
                    FIELD.into(),
                    FieldChange {
                        clock,
                        base: None,
                        value: json!(root),
                    },
                );
                change.blobs.push(root.blob);
            }
        }
    }
    require(groups.is_empty(), INVALID)?;
    let (pages, remaining) = std::mem::take(deps)
        .into_iter()
        .partition(|dep| paged.contains(&dep.key));
    *deps = remaining;
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_markdown_requires_intact_body_and_live_attachment_at_replay() -> Result<()> {
        let (_dir, _proof, root) = crate::workspace::tests::create()?;
        let state = root.inner.lock().unwrap();
        let db = &state.db[1];
        let asset = id()?;
        let bytes = format!("rf-asset:{asset}");
        let blob = Blob {
            sha256: digest(&bytes),
            bytes: Sequence(bytes.len() as i64),
        };
        let verify = || verify_recorded_targets(db, bytes.as_bytes(), &blob);
        assert_eq!(verify(), Err(MISSING));
        let mut target = read_entity(db, "platform", "managed-file", &asset)?;
        target["revision"] = json!("1");
        target["fields"] =
            json!({"moduleKey":{"value":"notes"},"path":{"value":"attachments/a.csv"}});
        store_entity(db, &target)?;
        verify()?;
        assert_eq!(
            verify_recorded_targets(db, vec![0; bytes.len()].as_slice(), &blob),
            Err(INTEGRITY)
        );
        target["deleted"] = json!(true);
        store_entity(db, &target)?;
        assert_eq!(verify(), Err(MISSING));
        Ok(())
    }

    #[test]
    fn markdown_513_duplicates_do_not_hide_a_split_reference() -> Result<()> {
        let first = id()?;
        let last = id()?;
        let mut input = format!(
            "---\n\"title\": \"🚢\"\n\"updated\": 0\n---\n{}",
            format!("rf-asset:{first}\n").repeat(513)
        )
        .into_bytes();
        input.resize(BLOCK_BYTES - 4, b' ');
        input.extend_from_slice(format!("rf-asset:{last}\n").as_bytes());
        let mut info = json!({"fileExtension":"md"});
        let mut expected = info.clone();
        note_revisions(&mut expected, &input);
        scan(
            &mut info,
            input.as_slice(),
            &Blob {
                bytes: Sequence(input.len() as i64),
                sha256: digest(&input),
            },
        )?;
        assert_eq!(
            info["assetReferences"],
            json!(BTreeSet::from([first, last]))
        );
        assert_eq!(info["bodyRevision"], expected["bodyRevision"]);
        assert_eq!(info["metadataRevision"], expected["metadataRevision"]);
        eprintln!(
            "L3_REFERENCE_BOUNDARY {}",
            json!({"duplicates":513,"distinct":2,"splitAfter":4,"revisionMatch":true})
        );
        Ok(())
    }

    #[test]
    fn markdown_reference_pages_reject_truncation_swaps_duplicates_and_rebinding() -> Result<()> {
        let (_folder, _proof, root) = crate::workspace::tests::create()?;
        let path = root.inner.lock().unwrap().path.clone();
        let ids = (0..513).map(|_| id()).collect::<Result<BTreeSet<_>>>()?;
        let hash = digest("author");
        let heads = ids.iter().map(|id| (id.as_str(), hash.as_str())).collect();
        let values = ids.iter().map(|id| json!(id)).collect::<Vec<_>>();
        let mut directory = write(&path, &id()?, &id()?, &values, &heads)?;
        let original = read(&transfer_path(&path, &directory.blob.sha256)?, 1 << 20)?;
        let mut valid = BTreeMap::new();
        read_pages(original.as_slice(), &directory, &mut valid)?;
        assert_eq!(valid.len(), ids.len());
        let mut pages = original
            .split_inclusive(|b| *b == b'\n')
            .collect::<Vec<_>>();
        for broken in [
            pages[..4].concat(),
            [pages[0], pages[0], pages[2], pages[3], pages[4]].concat(),
        ] {
            assert!(read_pages(broken.as_slice(), &directory, &mut BTreeMap::new()).is_err());
        }
        pages.swap(0, 1);
        assert!(read_pages(pages.concat().as_slice(), &directory, &mut BTreeMap::new()).is_err());
        directory.version_id = id()?;
        assert!(read_pages(original.as_slice(), &directory, &mut BTreeMap::new()).is_err());
        eprintln!(
            "L3_REFERENCES_REJECT {}",
            json!({"missing":true,"duplicate":true,"swapped":true,"versionMismatch":true})
        );
        Ok(())
    }
}

fn read_pages(
    source: impl Read,
    root: &Directory,
    heads: &mut BTreeMap<String, String>,
) -> Result<String> {
    let mut digest_ids = AssetDigest::default();
    let mut input = BufReader::new(source);
    let mut previous = String::new();
    let mut prior = String::new();
    let count = u64::try_from(root.count.0).map_err(|_| INTEGRITY)?;
    require(
        count > PAGE as u64 && root.pages.0 == count.div_ceil(PAGE as u64) as i64,
        INTEGRITY,
    )?;
    let mut bytes = Vec::new();
    for number in 0..root.pages.0 {
        bytes.clear();
        (&mut input).take(32768).read_until(b'\n', &mut bytes)?;
        require(bytes.last() == Some(&b'\n'), INTEGRITY)?;
        let page: Page = serde_json::from_slice(&bytes).map_err(|_| INTEGRITY)?;
        let left = count - number as u64 * PAGE as u64;
        require(
            page.file_id == root.file_id
                && page.version_id == root.version_id
                && page.number.0 == number
                && page.previous == previous
                && page.entries.len() == left.min(PAGE as u64) as usize,
            INTEGRITY,
        )?;
        previous = digest(&bytes);
        for (asset, head) in page.entries {
            require(
                is_id(&asset) && asset > prior && (head.is_empty() || hash_valid(&head)),
                INTEGRITY,
            )?;
            digest_ids.add(&asset)?;
            let key = format!("{PREFIX}{asset}");
            require(heads.get(&key).is_none_or(|old| *old == head), INTEGRITY)?;
            heads.insert(key, head);
            prior = asset;
        }
    }
    require(
        input.fill_buf()?.is_empty() && previous == root.last,
        INTEGRITY,
    )?;
    Ok(digest_ids.finish())
}

pub(in crate::workspace::sync::engine) fn checkpoint_asset(
    db: &Connection,
    id: &str,
) -> Result<bool> {
    Ok(db.prepare_cached("SELECT 1 FROM hub_sync_checkpoint c
        JOIN managed_files f ON f.file_id=c.entity_id
        JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision
        JOIN file_objects o ON o.object_id=v.object_id
        WHERE c.checkpoint_seq=1 AND c.domain='platform' AND c.type='managed-file' AND c.entity_id=?
          AND f.module_key='notes' AND f.deleted_at IS NULL AND (f.logical_path LIKE 'attachments/%' OR f.logical_path LIKE 'images/%')
          AND CAST(c.body AS TEXT)->>'$.fields.body.value.sha256'=o.content_hash
          AND CAST(c.body AS TEXT)->>'$.fields.body.value.bytes'=CAST(o.size AS TEXT)
          AND CAST(c.body AS TEXT)->>'$.fields.revision.value'=f.revision")?.exists([id])?)
}
pub(super) fn check_version(
    db: &Connection,
    base: &Path,
    file: &Value,
    version: &Value,
    blob: &Blob,
    packed: Option<&[u8]>,
    current: bool,
) -> Result<()> {
    if current {
        require(file["body"] == json!(blob), INTEGRITY)?;
    }
    let markdown = file["moduleKey"] == "notes"
        && file["fileExtension"] == "md"
        && !text(file, "path").starts_with("attachments/");
    let version_id = text(version, "versionId");
    let blobs = read_entity(db, "platform", "managed-file-version", version_id)?["blobs"].take();
    let expected = if let Some(descriptor) = version.get(FIELD) {
        let root: Directory = serde_json::from_value(descriptor.clone())?;
        require(
            markdown
                && root.format == FILE_PAGES
                && root.version_id == version_id
                && root.file_id == file["fileId"]
                && (!current || file["assetReferences"] == json!([]))
                && blobs == json!([root.blob]),
            INTEGRITY,
        )?;
        let mut heads = BTreeMap::new();
        let expected = read_pages(verified_object(base, &root.blob)?, &root, &mut heads)?;
        if current {
            for key in heads.keys() {
                require(baseline_target(db, &key[PREFIX.len()..])?, MISSING)?;
            }
        }
        expected
    } else {
        require(blobs == json!([]), INTEGRITY)?;
        if !markdown || !current {
            return Ok(());
        }
        let assets = &file["assetReferences"];
        let expected = inline(assets)?;
        if let Some(ids) = assets.as_array() {
            for id in ids {
                require(baseline_target(db, id.as_str().ok_or(INTEGRITY)?)?, MISSING)?;
            }
        }
        expected
    };
    let actual = match packed {
        Some(content) => fingerprint(content, blob)?,
        None => body_digest(base, blob)?,
    };
    require(actual == expected, INTEGRITY)
}

fn baseline_target(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.prepare_cached("SELECT 1 FROM sync_entity_clock WHERE domain='platform' AND type='managed-file' AND entity_id=? AND deleted=0
        AND CAST(fields AS TEXT)->>'$.moduleKey.value'='notes' AND CAST(fields AS TEXT)->>'$.deletedAt.value' IS NULL
        AND (CAST(fields AS TEXT)->>'$.path.value' LIKE 'attachments/%' OR CAST(fields AS TEXT)->>'$.path.value' LIKE 'images/%')")?.exists([id])?)
}

pub(in crate::workspace::sync::engine) fn load(
    path: &Path,
    db: &Connection,
    unit: &Unit,
    committed: bool,
) -> Result<Vec<Dependency>> {
    let mut heads = BTreeMap::new();
    let mut paired = BTreeSet::new();
    for change in &unit.changes {
        if change.domain != "platform" {
            continue;
        }
        if change.kind != "managed-file-version" {
            require(!change.fields.contains_key(FIELD), INTEGRITY)?;
            continue;
        }
        let file = unit
            .changes
            .iter()
            .find(|c| {
                c.domain == "platform"
                    && c.kind == "managed-file"
                    && field(change, "fileId").as_str() == Some(c.entity_id.as_str())
            })
            .ok_or(INTEGRITY)?;
        require(paired.insert(file.entity_id.as_str()), INTEGRITY)?;
        let assets = field(file, "assetReferences");
        let expected = if let Some(descriptor) = change.fields.get(FIELD) {
            let root: Directory = serde_json::from_value(descriptor.value.clone())?;
            require(
                root.format == FILE_PAGES
                    && root.version_id == change.entity_id
                    && root.file_id == file.entity_id
                    && assets.as_array().is_some_and(Vec::is_empty)
                    && change.blobs.as_slice() == std::slice::from_ref(&root.blob),
                INTEGRITY,
            )?;
            Some(read_pages(
                verified_object(path, &root.blob)?,
                &root,
                &mut heads,
            )?)
        } else {
            require(change.blobs.is_empty(), INTEGRITY)?;
            if committed && !file.fields.contains_key("assetReferences") {
                None
            } else {
                Some(inline(assets)?)
            }
        };
        verify_document(path, db, unit, file, change, expected)?;
    }
    let deps = &unit.transaction.dependencies;
    for change in &unit.changes {
        if change.domain != "platform" || change.kind != "managed-file" {
            continue;
        }
        if !paired.contains(change.entity_id.as_str())
            && (change.fields.contains_key("body") || change.fields.contains_key("assetReferences"))
        {
            require(
                unit.file_resolution.is_some()
                    && unit.changes.len() == 1
                    && change.fields.len() == 1
                    && change.fields.contains_key("body")
                    && read_entity(db, "platform", "managed-file", &change.entity_id)?["fields"]["body"]
                        ["value"]
                        == *field(change, "body"),
                INTEGRITY,
            )?;
        }
        if let Some(assets) = change.fields.get("assetReferences") {
            for value in assets.value.as_array().ok_or(INVALID)? {
                let asset = value.as_str().filter(|id| is_id(id)).ok_or(INVALID)?;
                let key = format!("{PREFIX}{asset}");
                if !heads.contains_key(&key) {
                    let index = deps
                        .binary_search_by(|dep| dep.key.cmp(&key))
                        .map_err(|_| MISSING)?;
                    require(
                        !deps[index].write
                            && (deps[index].head.is_empty() || hash_valid(&deps[index].head)),
                        MISSING,
                    )?;
                }
            }
        }
    }
    let mut pages = Vec::with_capacity(heads.len());
    for (key, head) in heads {
        require(
            deps.binary_search_by(|dep| dep.key.cmp(&key)).is_err(),
            INTEGRITY,
        )?;
        pages.push(Dependency {
            key,
            head,
            write: false,
            readers: vec![],
        });
    }
    for dep in deps
        .iter()
        .chain(&pages)
        .filter(|dep| !dep.write && dep.key.starts_with(PREFIX))
    {
        let id = &dep.key[PREFIX.len()..];
        let current =
            graph_value(db, &head_name(&unit.transaction.epoch, &dep.key))?.unwrap_or_default();
        require(text(&current, "Writer") == dep.head, MISSING)?;
        if dep.head.is_empty() {
            require(checkpoint_asset(db, id)?, MISSING)?;
            continue;
        }
        require(db.prepare_cached("SELECT 1 FROM managed_files WHERE file_id=? AND module_key='notes' AND deleted_at IS NULL AND (logical_path LIKE 'attachments/%' OR logical_path LIKE 'images/%')")?.exists([id])?, MISSING)?;
    }
    Ok(pages)
}
