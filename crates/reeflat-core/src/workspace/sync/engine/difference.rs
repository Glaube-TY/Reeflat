use super::*;
use std::io::{Seek, SeekFrom};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const STAGED: &str = "database/sync-differences";
const ACCEPTED: &str = "files/.platform/sync-differences";
const LIMIT_BYTES: u64 = 256 << 20;
const CHUNK: usize = 8192;
const TOO_LARGE: Error = Error("body_too_large");

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: u8,
    space_id: String,
    epoch: String,
    device_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    decision_id: String,
    after: Sequence,
    requests: Option<Vec<Original>>,
    drafts: Option<Vec<Value>>,
    objects: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize)]
struct Original {
    id: String,
    status: String,
    sequence: Option<Sequence>,
    original: String,
}
#[derive(Default)]
struct Contents {
    bytes: u64,
    objects: BTreeMap<String, u64>,
    requests: BTreeMap<String, String>,
}
fn bounds(bytes: u64, requests: u64, objects: usize) -> Result<()> {
    require(
        bytes <= LIMIT_BYTES && requests <= 128 << 20 && objects <= 16384,
        TOO_LARGE,
    )
}
#[test]
fn maintenance_archive_limits() {
    assert!(bounds(256 << 20, 128 << 20, 16384).is_ok());
    for (disk, body, objects) in [
        ((256 << 20) + 1, 0, 0),
        (0, (128 << 20) + 1, 0),
        (0, 0, 16385),
    ] {
        assert_eq!(bounds(disk, body, objects), Err(TOO_LARGE));
    }
}
fn array(v: &Value) -> Result<&[Value]> {
    if v.is_null() {
        Ok(&[])
    } else {
        v.as_array().map(Vec::as_slice).ok_or(BAD)
    }
}
impl Contents {
    fn add(&mut self, epoch: &str, key: &str, raw: &[u8]) -> Result<()> {
        require(is_id(key) && raw.len() <= MAX_BATCH, BAD)?;
        self.bytes += raw.len() as u64;
        bounds(0, self.bytes, self.objects.len())?;
        let batch: Value = serde_json::from_slice(raw)?;
        let units = array(&batch["units"])?;
        require(
            batch["requestId"] == key && batch["epoch"] == epoch && !units.is_empty(),
            BAD,
        )?;
        require(
            self.requests.insert(key.to_owned(), digest(raw)).is_none(),
            CONFLICT,
        )?;
        let mut record = |v: &Value| -> Result<()> {
            let hash = text(v, "sha256");
            let size = serde_json::from_value::<Sequence>(v["bytes"].clone())?.0 as u64;
            require(
                hash_valid(hash)
                    && size <= MAX_OBJECT as u64
                    && self
                        .objects
                        .insert(hash.to_owned(), size)
                        .is_none_or(|old| old == size),
                BAD,
            )?;
            bounds(0, self.bytes, self.objects.len())
        };
        for unit in units {
            let blob = &unit["fileResolution"]["blob"];
            if !blob.is_null() {
                record(blob)?
            }
            for change in array(&unit["changes"])? {
                for b in array(&change["blobs"])? {
                    record(b)?
                }
            }
        }
        Ok(())
    }
}
fn message(bytes: &[u8]) -> Vec<u8> {
    format!(
        "reeflat-workspace-sync:2:offline-difference\n{}",
        digest(bytes)
    )
    .into_bytes()
}
fn drafts(db: &Connection) -> Result<Vec<Value>> {
    use rusqlite::types::ValueRef;
    let mut result = Vec::new();
    for query in [
        "SELECT * FROM editor_recovery_drafts ORDER BY draft_id",
        "SELECT * FROM plugin_dialog_drafts WHERE phase!='delivered' ORDER BY draft_id",
    ] {
        let mut stmt = db.prepare(query)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let mut draft = json!({});
            for (i, name) in row.as_ref().column_names().into_iter().enumerate() {
                draft[name] = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Text(t) => json!(std::str::from_utf8(t).map_err(|_| BAD)?),
                    ValueRef::Blob(b) => json!(STANDARD.encode(b)),
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                }
            }
            result.push(draft)
        }
    }
    Ok(result)
}
fn part(zip: &mut ZipArchive<&File>, index: usize, name: &str, limit: u64) -> Result<Vec<u8>> {
    let entry = zip.by_index(index)?;
    let size = entry.size();
    require(
        entry.name_raw() == name.as_bytes()
            && entry.is_file()
            && !entry.is_symlink()
            && size <= limit,
        BAD,
    )?;
    let mut bytes = Vec::new();
    entry.take(size + 1).read_to_end(&mut bytes)?;
    require(bytes.len() as u64 == size, BAD)?;
    Ok(bytes)
}
impl Stores {
    fn difference_path(&self, key: &str, dir: &str) -> Result<PathBuf> {
        require(is_id(key), INVALID)?;
        let path = self.path.join(dir).join(format!("{key}.zip"));
        ancestry(&path)?;
        Ok(path)
    }
    pub(in crate::workspace) fn difference_file(&self, key: &str) -> Result<File> {
        let staged = self.difference_path(key, STAGED)?;
        let file = if present(&staged)? {
            open_file(&staged)?
        } else {
            open_file(&self.difference_path(key, ACCEPTED)?)?
        };
        bounds(file.metadata()?.len(), 0, 0)?;
        Ok(file)
    }
    pub(in crate::workspace) fn read_difference(&self, key: &str, offset: u64) -> Result<Value> {
        let mut file = self.difference_file(key)?;
        let size = file.metadata()?.len();
        require(offset < size, INVALID)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut block = vec![0; CHUNK.min((size - offset) as usize)];
        file.read_exact(&mut block)?;
        Ok(json!({"chunk":STANDARD.encode(block),"size":size}))
    }
    pub(in crate::workspace) fn upload_difference(
        &self,
        epoch: &str,
        key: &str,
        offset: u64,
        piece: &[u8],
    ) -> Result<Value> {
        self.check()?;
        let binding = self.sync_binding()?;
        require(
            !self.offline && binding["role"] == "hub" && binding["epoch"] == epoch,
            DENIED,
        )?;
        require(
            !piece.is_empty() && piece.len() <= CHUNK && offset <= LIMIT_BYTES - piece.len() as u64,
            TOO_LARGE,
        )?;
        let new = key.is_empty();
        let key = if new {
            require(offset == 0, INVALID)?;
            self.administrator(epoch)?;
            backup::ensure_dir(&self.path.join(STAGED))?;
            id()?
        } else {
            key.to_owned()
        };
        let path = self.difference_path(&key, STAGED)?;
        let prior = if new { None } else { Some(file_id(&path)?) };
        let mut file = File::options().append(true).create_new(new).open(&path)?;
        let token = identity(&file)?;
        require(
            prior.is_none_or(|p| p == token)
                && file_id(&path)? == token
                && file.metadata()?.len() == offset,
            CONFLICT,
        )?;
        file.write_all(piece)?;
        Ok(json!({"id":key,"offset":offset+piece.len() as u64}))
    }
    pub(in crate::workspace) fn export_difference(&self, epoch: &str) -> Result<Value> {
        self.check()?;
        let binding = self.sync_binding()?;
        require(
            !self.offline && binding["role"] == "client" && binding["epoch"] == epoch,
            DENIED,
        )?;
        let db = &self.db[1];
        let d = decision(db, epoch, "client")?;
        let after = cursor(db, &self.g.space_id, epoch)?.2;
        let cut = if d["stage"] == "pending" {
            after
        } else {
            after.min(serde_json::from_value::<Sequence>(d["sealSeq"].clone())?.0)
        };
        let mut contents = Contents::default();
        let mut requests = Vec::new();
        let mut stmt=db.prepare("SELECT request_id,status,server_seq,body,body_sha256 FROM sync_outbox WHERE epoch=? AND (status<>'terminal' OR server_seq IS NULL OR server_seq>?) ORDER BY local_order")?;
        let mut rows = stmt.query(params![epoch, cut])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let raw: Vec<u8> = row.get(3)?;
            contents.add(epoch, &key, &raw)?;
            require(
                contents.requests[&key] == row.get::<_, String>(4)?,
                INTEGRITY,
            )?;
            requests.push(Original {
                id: key,
                status: row.get(1)?,
                sequence: row.get::<_, Option<i64>>(2)?.map(Sequence),
                original: STANDARD.encode(raw),
            });
        }
        let archive = Manifest {
            format: 1,
            space_id: self.g.space_id.clone(),
            epoch: epoch.into(),
            device_id: self.g.device_id.clone(),
            decision_id: text(&d, "decisionId").into(),
            after: Sequence(after),
            requests: Some(requests),
            drafts: Some(drafts(&self.db[3])?),
            objects: contents.objects,
        };
        let body = serde_json::to_vec(&archive)?;
        bounds(
            body.len() as u64 + archive.objects.values().sum::<u64>(),
            contents.bytes,
            archive.objects.len(),
        )?;
        let signature = self.sync_key()?.sign(&message(&body)).to_bytes();
        let key = id()?;
        backup::ensure_dir(&self.path.join(STAGED))?;
        let path = self.difference_path(&key, STAGED)?;
        let file = File::create_new(&path)?;
        let token = identity(&file)?;
        let result = (|| -> Result<Value> {
            let mut zip = ZipWriter::new(file);
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("manifest.json", options)?;
            zip.write_all(&body)?;
            zip.start_file("signature", options)?;
            zip.write_all(&signature)?;
            for (hash, size) in archive.objects {
                let source = open_file(&object(&self.path, &hash)?)?;
                let mut bytes = Vec::new();
                source.take(size + 1).read_to_end(&mut bytes)?;
                require(
                    bytes.len() as u64 == size && digest(&bytes) == hash,
                    INTEGRITY,
                )?;
                zip.start_file(format!("objects/{hash}"), options)?;
                zip.write_all(&bytes)?;
            }
            let file = zip.finish()?;
            file.sync_all()?;
            let size = file.metadata()?.len();
            bounds(size, 0, 0)?;
            require(file_id(&path)? == token, CHANGED)?;
            Ok(json!({"id":key,"size":size,"path":format!("{STAGED}/{key}.zip")}))
        })();
        if result.is_err() && file_id(&path).is_ok_and(|p| p == token) {
            let _ = fs::remove_file(path);
        }
        result
    }
    fn verify_difference(&self, file: &File, d: &Value) -> Result<(Manifest, String, Contents)> {
        let mut trailer = [0; 22];
        let mut reader = file;
        reader.seek(SeekFrom::End(-22))?;
        reader.read_exact(&mut trailer)?;
        let count = u16::from_le_bytes([trailer[10], trailer[11]]) as usize;
        require(
            trailer.starts_with(b"PK\x05\x06") && (2..=16386).contains(&count),
            BAD,
        )?;
        let mut zip = ZipArchive::new(file)?;
        require(
            zip.len() == count && zip.offset() == 0 && !zip.has_overlapping_files()?,
            BAD,
        )?;
        let body = part(&mut zip, 0, "manifest.json", LIMIT_BYTES)?;
        let signature = part(&mut zip, 1, "signature", 64)?;
        let archive: Manifest = serde_json::from_slice(&body)?;
        require(
            archive.format == 1
                && archive.space_id == self.g.space_id
                && archive.epoch == d["epoch"]
                && (archive.decision_id.is_empty() || archive.decision_id == d["decisionId"])
                && is_id(&archive.device_id),
            BAD,
        )?;
        let member = hub::member(&self.db[0], &archive.epoch, &archive.device_id)?.ok_or(DENIED)?;
        require(
            !member.revoked
                && array(&d["members"])?.iter().any(|m| {
                    m["state"] == "retired"
                        && m["deviceId"] == archive.device_id
                        && m["generation"] == member.generation
                }),
            DENIED,
        )?;
        verify_signature(
            &B64.decode(member.public_key).map_err(|_| DENIED)?,
            &message(&body),
            &signature,
        )?;
        let mut required = Contents::default();
        for request in archive.requests.iter().flatten() {
            required.add(&archive.epoch, &request.id, &decode(&request.original)?)?;
        }
        require(
            required.objects == archive.objects && zip.len() == 2 + required.objects.len(),
            BAD,
        )?;
        bounds(
            body.len() as u64 + required.objects.values().sum::<u64>(),
            required.bytes,
            required.objects.len(),
        )?;
        for (index, (hash, size)) in required.objects.iter().enumerate() {
            let bytes = part(&mut zip, index + 2, &format!("objects/{hash}"), *size)?;
            require(
                bytes.len() as u64 == *size && digest(bytes) == *hash,
                INTEGRITY,
            )?;
        }
        Ok((archive, digest(body), required))
    }
    pub(in crate::workspace) fn import_difference(
        &self,
        epoch: &str,
        decision_id: &str,
        key: &str,
    ) -> Result<()> {
        self.mutate_decision(epoch,"hub",|d,_|{
 require(d["stage"]=="active"&&d["decisionId"]==decision_id,DENIED)?;
 self.administrator(epoch)?;
 let file=self.difference_file(key)?;
 let (archive,hash,contents)=self.verify_difference(&file,d)?;
 let imports=d["imports"].as_array_mut().ok_or(BAD)?;
 if imports.iter().any(|item|item["hash"]==hash){return Ok(())}
 let device=archive.device_id;
 let mut count=archive.drafts.map_or(0,|drafts|drafts.len());
 let db=&self.db[1];
 for (request,digest) in contents.requests{
 let name=format!("sync-return:{epoch}:{device}:{request}");
 let previous:Option<String>=db.query_row("SELECT body_sha256 FROM hub_sync_receipts WHERE writer_id=? AND request_id=? UNION ALL SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",[&device,&request,&name],|r|r.get(0)).optional()?;
 if let Some(old)=previous{require(old==digest,CONFLICT)?;continue}
 db.execute("INSERT INTO plugin_metadata VALUES('platform',?,?)",[name,digest])?;
 count+=1;
 }
 let dir=self.path.join(ACCEPTED);
 backup::ensure_dir(&dir)?;
 let pin=Pin::new(&dir)?;
 let staged=self.difference_path(key,STAGED)?;
 let accepted=self.difference_path(key,ACCEPTED)?;
 if !present(&accepted)?{
 require(file_id(&staged)?==identity(&file)?,CHANGED)?;
 fs::rename(&staged,&accepted)?;
 }else{require(!present(&staged)?,CONFLICT)?;}
 require(file_id(&accepted)?==identity(&file)?,CHANGED)?;
 pin.sync()?;
 imports.push(json!({"id":key,"deviceId":device,"count":count,"hash":hash}));
 Ok(())
 })?;
        Ok(())
    }
}
