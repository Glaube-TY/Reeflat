use super::*;
mod files;
mod mutations;
pub(in crate::workspace) use mutations::apply_replica;
mod scoped;

use files::*;
const ARG: Error = Error("invalid_argument");
const DENY: Error = Error("forbidden");
const MISS: Error = Error("not_found");
const CONFLICT: Error = Error("conflict");
const LIMIT: Error = Error("body_too_large");
const UNAVAILABLE: Error = Error("capability_unavailable");
const ASSETS: &str = "reeflat-attachments";
pub trait Authority: Send + Sync {
    fn current(&self) -> bool;
    fn reader(&self) -> (&str, &str) {
        ("", "")
    }
    fn record_indexes(&self) -> &[Value] {
        &[]
    }
    fn record_search(&self) -> &[Value] {
        &[]
    }
    fn record_index_kind(&self, _key: &str, _field: &str) -> &str {
        ""
    }
    fn reference(&self, _intent: &str, _fields: &Value, _creating: bool) -> bool {
        false
    }
    fn field(&self, _collection: &str, _field: &str, _write: bool) -> bool {
        true
    }
    fn open(&self, _path: &Path, _hash: &str, _size: u64) -> Result<()> {
        Err(UNAVAILABLE)
    }
}
pub struct Session<'a> {
    root: &'a Root,
    module: String,
    installation: String,
    read: bool,
    write: bool,
    authority: &'a dyn Authority,
    pub(in crate::workspace) file_reader: std::sync::OnceLock<Arc<file_cache::Reader>>,
    grants: Mutex<Map<Pin>>,
    #[cfg(test)]
    pub interrupt: Option<&'static str>,
}
impl Root {
    pub fn record_session<'a>(
        &'a self,
        module: &str,
        installation: &str,
        read: bool,
        write: bool,
        authority: &'a dyn Authority,
    ) -> Result<Session<'a>> {
        require(
            reeflat_contract::schema::plugin_key(module)
                && leaf(module)
                && is_id(installation)
                && authority.current(),
            DENY,
        )?;
        Ok(Session {
            root: self,
            module: module.into(),
            installation: installation.into(),
            read,
            write,
            authority,
            file_reader: Default::default(),
            grants: Mutex::new(Map::new()),
            #[cfg(test)]
            interrupt: None,
        })
    }
}
fn arguments(operation: &str, input: &[u8]) -> Result<(bool, Value)> {
    let (write, shape) = match operation {
        "data.attachment.read" => (false, "attachmentId versionId offset"),
        "data.attachment.write" => (
            true,
            "requestId expectedRevision manifest offset name mime ?predecessor ?contentBase64",
        ),
        "data.get" => (false, "typeKey entityId ?includeDeleted ?withHeads"),
        "data.search" => (false, "typeKey query ?field ?limit ?cursor"),
        "data.aggregate" => (
            false,
            "typeKey metrics ?groupBy ?filters ?deleted ?date ?limit ?cursor ?maxGroups ?maxRows",
        ),
        "data.list" => (
            false,
            "typeKey ?filters ?anyFilters ?deleted ?limit ?cursor ?descending ?orderBy ?around ?window ?grouped ?related",
        ),
        "data.import.hash" => (false, "chunk nextHash"),
        "data.import.status" => (false, "jobId"),
        "data.import.start" => (true, "jobId typeKey sourceHash"),
        "data.import.advance" => (true, "jobId offset chunk nextHash"),
        "data.import.resume" | "data.import.cancel" | "data.import.clear" => (true, "jobId"),
        "data.commit" => (true, "requestId mutations"),
        "data.pending" => (true, "null"),
        "data.create" => (true, "requestId typeKey entityId values"),
        "data.update" => (
            true,
            "requestId typeKey entityId expectedRevision values ?replace",
        ),
        "data.patch" => (true, "requestId typeKey entityId values readHeads"),
        "data.delete" => (true, "requestId typeKey entityId expectedRevision"),
        "data.restore" => (true, "requestId typeKey entityId expectedRevision"),
        "data.outcome" => (false, "requestId ?typeKey"),
        "data.forget" => (true, "requestId"),
        "files.conflicts.list" => (false, "?limit ?cursor"),
        "files.conflicts.versions" => (false, "fileId fingerprint ?limit ?cursor"),
        "files.conflicts.read" => (
            false,
            "fileId fingerprint ?transactionId ?base ?offset ?encoding ?readTicket",
        ),
        "files.conflicts.resolve" => (
            true,
            "requestId conflictFingerprint fileId transactionId ?action ?baseVersionId ?chunk ?offset ?upload ?finish ?candidate",
        ),
        "files.conflicts.outcome" => (false, "requestId conflictFingerprint fileId transactionId"),
        "files.lookup" => (false, "path ?logicalOnly"),
        "files.index.rebuild" => (false, "?cursor ?filter"),
        "files.search" => (false, "query ?limit ?cursor ?markdown ?literal ?filter"),
        "files.candidate.capture" => (true, "fileId requestId"),
        "files.materialize" => (true, "fileId revision ?path ?checkOnly"),
        "files.edit.prepare" => (
            true,
            "fileId requestId expectedRevision edits ?expectedVersionId ?expectedState",
        ),
        "files.upload.begin" => (
            true,
            "fileId requestId expectedRevision ?totalBytes ?expectedState ?fileExtension ?path ?mime ?attachment",
        ),
        "files.upload.append" => (true, "requestId revision offset ?text ?contentBase64"),
        "files.upload.state" => (true, "requestId"),
        "files.upload.read" => (true, "requestId ?offset ?revision ?encoding ?maxTextBytes"),
        "files.upload.commit" => (true, "requestId revision ?totalBytes"),
        "files.upload.discard" => (true, "requestId fileId revision"),
        "files.list" => (
            false,
            "?bodyQuery ?limit ?cursor ?deleted ?newestDeleted ?newestUpdated ?fileExtension ?createdFrom ?createdUntil ?pathPrefix ?filter ?projection ?dayBoundaries",
        ),
        "files.recent" => (
            false,
            "pathPrefix fileExtension limit ?offset ?sortBy ?ascendingWindow ?includeDisplay",
        ),
        "files.index.filtered" => (
            false,
            "pathPrefix fileExtension limit filter ?offset ?sortBy ?ascendingWindow ?includeDisplay",
        ),
        "files.index.branch" => (
            false,
            "parentId fileExtension mime limit ?state ?offset ?cursor ?around ?filter ?descending",
        ),
        "files.index.references" => (
            false,
            "pathPrefix referenceMime fileExtension fileMime sortBy sortOrder ?cursor ?filter",
        ),
        "files.index.summaries" => (false, "fileIds"),
        "files.index.displays" => (false, "items"),
        "files.read" => (false, "fileId ?revision ?encoding ?deleted"),
        "files.read.chunk" => (
            false,
            "fileId ?revision ?encoding ?deleted ?seek ?offset ?maxTextBytes ?attachment ?reuseTicket ?readTicket",
        ),
        "files.write" => (
            true,
            "fileId requestId expectedRevision ?fileExtension ?path ?mime ?expectedState ?text ?contentBase64 ?presentationPath",
        ),
        "files.delete" => (true, "fileId requestId expectedRevision ?expectedState"),
        "files.restore" => (true, "fileId requestId expectedRevision ?expectedState"),
        "files.pending" => (true, "null"),
        "files.reconcile" => (true, "fileId requestId expectedRevision"),
        "files.outcome" => (true, "requestId"),
        "files.grants.list" => (false, "?limit ?cursor"),
        "files.scoped.read" => (
            false,
            "path scope ?encoding ?offset ?expectedHash ?readProof",
        ),
        "files.scoped.begin" => (
            true,
            "path scope requestId totalBytes ?expectedHash ?delete",
        ),
        "files.scoped.append" => (true, "requestId revision offset ?text ?contentBase64"),
        "files.scoped.pending" => (false, "{}"),
        "files.scoped.commit" => (true, "requestId ?revision"),
        "files.scoped.outcome" => (false, "requestId ?revision"),
        "files.scoped.forget" => (true, "requestId ?revision"),
        "files.scoped.cancel" => (true, "requestId ?revision"),
        "files.scoped.reconcile" => (true, "requestId ?revision"),
        "system.files.open" => (true, "fileId revision name"),
        _ => return Err(UNAVAILABLE),
    };
    if matches!(shape, "null" | "{}") {
        require(input == shape.as_bytes(), ARG)?;
        return Ok((write, json!({})));
    }
    let scoped = operation.starts_with("files.scoped.");
    require(
        input.len()
            <= if scoped {
                if shape == "requestId ?revision" {
                    1024
                } else {
                    16384
                }
            } else {
                15872
            },
        if scoped { ARG } else { LIMIT },
    )?;
    let v = wire::decode_value(input).map_err(|_| ARG)?;
    let fields = v.as_object().ok_or(ARG)?;
    for k in shape.split_whitespace().filter(|k| !k.starts_with('?')) {
        require(fields.contains_key(k), ARG)?
    }
    for (k, item) in fields {
        require(
            shape
                .split_whitespace()
                .any(|s| s.trim_start_matches('?') == k),
            ARG,
        )?;
        if item.is_null()
            && (k == "cursor"
                && matches!(
                    operation,
                    "data.list" | "data.aggregate" | "data.search" | "files.grants.list"
                )
                || k == "mime" && operation.starts_with("files.")
                || scoped && k == "expectedHash")
        {
            continue;
        }
        require(
            match k.as_str() {
                "totalBytes" if v["attachment"].is_object() => item.as_str().is_some_and(|n| {
                    n.parse::<u64>().is_ok_and(|size| {
                        size > 0 && size <= i64::MAX as u64 && size.to_string() == n
                    })
                }),
                "attachment" if operation == "files.upload.begin" => item.is_object(),
                "candidate" if operation == "files.conflicts.resolve" => item.is_object(),
                "finish" if operation == "files.conflicts.resolve" => item.is_boolean(),
                "jobId" | "reuseTicket" | "entityId" | "fileId" | "requestId" | "versionId"
                | "attachmentId" | "transactionId" | "expectedVersionId" | "predecessor" => {
                    item.as_str().is_some_and(is_id)
                }
                "around" if operation == "files.index.branch" => item
                    .as_str()
                    .is_some_and(|name| !name.is_empty() && name.len() <= 256),
                "readTicket" | "around" => item.as_str().is_some_and(is_id),
                "window" | "grouped" => item.is_boolean(),
                "related" => item.is_object(),
                "offset" | "totalBytes"
                    if matches!(
                        operation,
                        "files.read.chunk"
                            | "files.conflicts.read"
                            | "files.conflicts.resolve"
                            | "files.upload.read"
                            | "files.upload.append"
                            | "files.upload.begin"
                            | "files.upload.commit"
                            | "files.scoped.read"
                            | "files.scoped.begin"
                            | "files.scoped.append"
                    ) =>
                {
                    attachment_length(item).is_ok()
                }
                "offset" if operation.starts_with("data.attachment.") => {
                    attachment_length(item).is_ok()
                }
                "revision" | "expectedRevision" | "offset" | "totalBytes" | "ascendingWindow" => {
                    item.as_i64().is_some_and(|n| n >= 0)
                }
                "limit" | "maxTextBytes" | "maxRows" | "maxGroups" => {
                    item.as_i64().is_some_and(|n| n > 0)
                }
                "metrics" | "groupBy" | "dayBoundaries" => item.is_array(),
                "projection" => item.is_object(),
                "date" => item.is_object(),
                "values" | "manifest" | "readHeads" | "filter" | "blob" => item.is_object(),
                "filters" | "anyFilters" | "mutations" | "edits" | "items" | "fileIds" => {
                    item.is_array()
                }
                "withHeads" | "includeDeleted" | "replace" | "deleted" | "descending"
                | "literal" | "markdown" | "base" | "logicalOnly" | "checkOnly"
                | "newestDeleted" | "newestUpdated" | "includeDisplay" | "delete" => {
                    item.is_boolean()
                }
                "encoding" => matches!(item.as_str(), Some("utf8" | "base64")),
                _ => item.is_string(),
            },
            ARG,
        )?
    }
    Ok((write, v))
}
fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn attachment_length(value: &Value) -> Result<i64> {
    if let Some(text) = value.as_str() {
        let length = text.parse::<i64>().map_err(|_| ARG)?;
        require(length >= 0 && text == length.to_string(), ARG)?;
        return Ok(length);
    }
    value
        .as_i64()
        .filter(|n| (0..=9_007_199_254_740_991).contains(n))
        .ok_or(ARG)
}
fn number(v: &Value, k: &str) -> i64 {
    if matches!(k, "offset" | "totalBytes") && v[k].is_string() {
        return attachment_length(&v[k]).unwrap_or_default();
    }
    v[k].as_i64().unwrap_or_default()
}
fn stamp(seconds: i64) -> Result<String> {
    time::OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(|_| BAD)?
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].000Z"
        ))
        .map_err(|_| BAD)
}
fn ids(db: &Connection, sql: &str, parameters: impl rusqlite::Params) -> Result<Vec<String>> {
    Ok(db
        .prepare(sql)?
        .query_map(parameters, |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn receipt(
    db: &Connection,
    device: &str,
    request: &str,
    module: &str,
    fingerprint: &str,
) -> Result<Option<Value>> {
    let row:Option<(String,String,String)>=db.query_row("SELECT owner_domain_key,request_fingerprint,result_json FROM local_command_receipts WHERE device_id=? AND request_id=?",params![device,request],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    if let Some((owner, proof, result)) = row {
        require(owner == module && proof == fingerprint, CONFLICT)?;
        return Ok(Some(recovery::receipt(&result)?));
    }
    Ok(None)
}
impl Session<'_> {
    fn check(&self, write: bool) -> Result<()> {
        if !self.authority.current() {
            if let Some(reader) = self.file_reader.get() {
                reader.detach(Some(&self.installation));
            }
            return Err(DENY);
        }
        require(
            self.file_reader.get().is_none_or(|reader| reader.current())
                && if write { self.write } else { self.read },
            DENY,
        )
    }
    fn checkpoint(&self, _phase: &str) -> Result<()> {
        #[cfg(test)]
        require(self.interrupt != Some(_phase), UNKNOWN)?;
        self.check(true)
    }
    pub fn record_page(&self, input: &[u8]) -> Result<Value> {
        let (_, query) = arguments("data.list", input)?;
        self.read_page(&query, "data.list", false)
    }
    pub fn execute(&self, operation: &str, input: &[u8]) -> Result<Value> {
        let (write, mut request) = arguments(operation, input)?;
        self.check(write)?;
        if matches!(
            operation,
            "data.get" | "data.list" | "data.aggregate" | "data.search"
        ) {
            return self.read_page(&request, operation, true);
        }
        if operation == "files.conflicts.resolve" {
            if let Some(reply) = self.merge_candidate(&mut request)? {
                self.check(true)?;
                return Ok(reply);
            }
        }
        if operation == "system.files.open" {
            return self.open_external(&request);
        }
        if operation.starts_with("data.attachment.") {
            return self.asset(&request, write);
        }
        if operation == "files.scoped.read" {
            return self.scoped_range(&request);
        }
        #[cfg(test)]
        let wait = std::time::Instant::now();
        let mut stores = if write {
            self.root.record_writer()
        } else {
            self.root.inner.lock().unwrap()
        };
        #[cfg(test)]
        let _held = {
            crate::workspace::tests::save_timing::record(0, wait.elapsed());
            crate::workspace::tests::save_timing::Held(std::time::Instant::now())
        };
        stores.check()?;
        self.check(write)?;
        let result = if operation.starts_with("data.") {
            self.records(&stores, operation, &request)
        } else if operation.starts_with("files.scoped.") || operation == "files.grants.list" {
            self.scoped(&stores, operation, &request)
        } else {
            if let Some(plan) = self.document_plan(&stores, operation, &request)? {
                drop(stores);
                #[cfg(test)]
                drop(_held);
                let result = self.execute_document(plan, operation, &request);
                self.check(write)
                    .map_err(|denied| if write { UNKNOWN } else { denied })?;
                return result;
            }
            let mut result = self.files(&stores, operation, &request);
            if matches!(
                operation,
                "files.index.rebuild" | "files.list" | "files.index.references"
            ) && let Ok(page) = &mut result
                && let Some(check) = page.as_object_mut().and_then(|o| o.remove("verifyBlock"))
            {
                drop(stores);
                #[cfg(test)]
                drop(_held);
                self.execute("files.read.chunk", &encode(&check)?)?;
                self.check(false)?;
                return result;
            }
            result
        };
        if write && !matches!(operation, "files.upload.read" | "files.pending") {
            stores.changed()
        }
        self.check(write)
            .map_err(|denied| if write { UNKNOWN } else { denied })?;
        result
    }
}
pub(in crate::workspace) fn validate_scoped_inputs(db: &Connection) -> Result<()> {
    require(db.query_row("SELECT count(*)<=4096 AND coalesce(sum(total_bytes),0)<=41943040 AND coalesce(max(length(body)),0)<=1048576 FROM plugin_scoped_file_requests",[],|row|row.get(0))?,BAD)?;
    require(!db.prepare("SELECT 1 FROM plugin_scoped_file_requests GROUP BY installation_id HAVING count(*)>128")?.exists([])?,BAD)?;
    require(!db.prepare("SELECT 1 FROM plugin_scoped_file_requests WHERE typeof(body)<>'blob' OR total_bytes NOT BETWEEN 1 AND 4096 OR length(body)<>total_bytes OR revision NOT BETWEEN 0 AND 9007199254740990 OR created_at NOT BETWEEN 0 AND 8640000000000 OR deleting NOT IN(0,1) OR phase NOT IN ('uploading','prepared','committed')")?.exists([])?,BAD)?;
    let mut stmt=db.prepare("SELECT request_id,installation_id,module_key,path,scope,expected_hash,body,deleting,phase FROM plugin_scoped_file_requests")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(3)?;
        let transfer = scoped::transfer(
            &row.get::<_, Vec<u8>>(6)?,
            row.get(7)?,
            &row.get::<_, String>(8)?,
        )?;
        require(transfer == (row.get::<_, String>(4)? == "external"), BAD)?;
        require(
            is_id(&row.get::<_, String>(0)?)
                && is_id(&row.get::<_, String>(1)?)
                && reeflat_contract::schema::plugin_key(&row.get::<_, String>(2)?)
                && match row.get::<_, String>(4)?.as_str() {
                    "device" => valid_path(&path).is_ok(),
                    "external" => path.len() <= 8192 && Path::new(&path).is_absolute(),
                    _ => false,
                }
                && row
                    .get::<_, Option<String>>(5)?
                    .as_deref()
                    .is_none_or(valid_digest),
            BAD,
        )?;
    }
    Ok(())
}
