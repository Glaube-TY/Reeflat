use super::*;
use crate::workspace::attachments::hex_digest;
use ring::digest::{Context, SHA256};
use std::io::{Seek, SeekFrom};
mod editing;
mod publish;
mod ranges;
mod staging;
pub(super) use ranges::extend_revisions;
use staging::Stage;

const BLOCK: usize = 64 << 10;
const SPACE: Error = Error("insufficient_storage");
const UTF8: Error = Error("invalid_utf8");
const MISMATCH: Error = Error("external_change");

pub(super) fn quantity(bytes: u64) -> Value {
    if bytes > 9_007_199_254_740_991 {
        json!(bytes.to_string())
    } else {
        json!(bytes)
    }
}
struct Active<'a>(&'a Root, String);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0
            .file_cache
            .lock()
            .unwrap()
            .active_stages
            .remove(&self.1);
    }
}
pub(in crate::workspace::records::session) struct Plan {
    base: PathBuf,
    generation: String,
    target: Option<Control>,
    remote: Option<PathBuf>,
}

impl Session<'_> {
    fn guard_request(&self, key: &str) -> Result<Active<'_>> {
        require(is_id(key), ARG)?;
        require(
            self.root
                .file_cache
                .lock()
                .unwrap()
                .active_stages
                .insert(key.into()),
            Error("busy"),
        )?;
        Ok(Active(self.root, key.into()))
    }
    fn locked<T>(
        &self,
        base: &Path,
        write: bool,
        run: impl FnOnce(&Stores) -> Result<T>,
    ) -> Result<T> {
        let mut stores = if write {
            self.root.record_writer()
        } else {
            self.root.inner.lock().unwrap()
        };
        stores.check()?;
        require(stores.path == base, DENY)?;
        self.check(write)?;
        let result = run(&stores);
        if write {
            stores.changed()
        }
        result
    }
    pub(in crate::workspace::records::session) fn document_plan(
        &self,
        s: &Stores,
        op: &str,
        v: &Value,
    ) -> Result<Option<Plan>> {
        let request = string(v, "requestId");
        let file = string(v, "fileId");
        let plan = |target, remote| {
            Some(Plan {
                base: s.path.clone(),
                generation: s.g.generation.clone(),
                target,
                remote,
            })
        };
        if op == "files.read.chunk" && v["attachment"].is_null() || op == "files.conflicts.read" {
            let (c, path) = if op == "files.conflicts.read" {
                self.conflict_target(s, v)?
            } else {
                (self.file_version(s, file, v["revision"].as_i64())?, None)
            };
            if c.external() {
                return Ok(plan(Some(c), path));
            }
            require(v.get("readTicket").is_none(), DENY)?;
            return Ok(None);
        }
        if !request.is_empty()
            && s.db[3]
                .prepare_cached("SELECT 1 FROM document_stages WHERE request_id=?")?
                .exists([request])?
        {
            return Ok(plan(None, None));
        }
        if op == "files.upload.begin" && v["attachment"].is_null() {
            if v.get("totalBytes").is_none()
                || number(v, "totalBytes") as u64
                    > inline_budget(&self.module, string(v, "fileExtension"))
                || number(v, "expectedRevision") > 0
                    && self.current_file(s, file)?.is_some_and(|c| c.external())
                || !s.db[3].query_row(
                    "SELECT coalesce(sum(total_bytes),0)+?<=41943040 FROM plugin_file_uploads",
                    [number(v, "totalBytes")],
                    |r| r.get::<_, bool>(0),
                )?
            {
                if self.draft(s, request, true)?.is_none() {
                    return Ok(plan(None, None));
                }
            }
        }
        if matches!(
            op,
            "files.edit.prepare"
                | "files.candidate.capture"
                | "files.delete"
                | "files.restore"
                | "files.materialize"
                | "files.write"
        ) && v["checkOnly"] != true
        {
            if matches!(op, "files.delete" | "files.restore" | "files.write")
                && self.committed(s, request)?.is_some()
            {
                return Ok(None);
            }
            if let Some(c) = self.current_file(s, file)? {
                let added = v["edits"].as_array().map_or(0, |edits| {
                    edits.iter().map(|e| string(e, "text").len() as u64).sum()
                });
                if c.external()
                    || c.size.saturating_add(added) > inline_budget(&self.module, &c.extension)
                    || op == "files.candidate.capture"
                        && self
                            .base(s)
                            .join(location(&s.db[3], &c)?)
                            .symlink_metadata()
                            .is_ok_and(|m| m.len() > inline_budget(&self.module, &c.extension))
                {
                    return Ok(plan(Some(c), None));
                }
            }
        }
        Ok(None)
    }
    pub(in crate::workspace::records::session) fn execute_document(
        &self,
        plan: Plan,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let Plan {
            base,
            generation,
            target,
            remote,
        } = plan;
        if let Some(c) = target {
            if matches!(op, "files.read.chunk" | "files.conflicts.read") {
                return self.document_range(&base, &generation, c, remote, op, v);
            }
            if op == "files.materialize" {
                return self.project_document(&base, &c, v);
            }
            let _access = self.guard_request(string(v, "requestId"))?;
            return self.rewrite_document(&base, c, op, v, None);
        }
        let request = string(v, "requestId");
        let _access = self.guard_request(request)?;
        let current = self.locked(&base, true, |s| self.load_stage(s, request))?;
        if current.is_none() && op == "files.upload.begin" {
            let stage = self.begin_document(&base, v, None, false)?;
            return Ok(stage.progress());
        }
        let mut stage = current.ok_or(MISS)?;
        let derived = matches!(
            op,
            "files.delete"
                | "files.restore"
                | "files.write"
                | "files.edit.prepare"
                | "files.candidate.capture"
        );
        if derived {
            require(
                stage.operation.as_deref() == Some(&digest(canonical(&json!([op, v]))?)),
                CONFLICT,
            )?;
            if !stage.validated {
                let prior = self
                    .locked(&base, true, |s| self.parent(s, &stage))?
                    .ok_or(MISS)?;
                return self.rewrite_document(&base, prior, op, v, Some(stage));
            }
        }
        if let Some(c) = self.locked(&base, true, |s| self.committed(s, request))? {
            require(c.value() == stage.control.value(), CONFLICT)?;
            require(
                matches!(
                    op,
                    "files.outcome"
                        | "files.reconcile"
                        | "files.upload.state"
                        | "files.upload.commit"
                        | "files.delete"
                        | "files.restore"
                        | "files.write"
                ),
                CONFLICT,
            )?;
            if v.get("fileId").is_some() {
                require(
                    v["fileId"] == c.file && number(v, "expectedRevision") == c.expected_revision,
                    CONFLICT,
                )?;
            }
            if op == "files.write" {
                require(digest(frame(v)?) == c.content_hash, CONFLICT)?;
            }
            return self.finish_document(&base, &stage, true);
        }
        if op == "files.upload.discard" {
            require(
                !stage.intent
                    && v["fileId"] == stage.control.file
                    && v["revision"] == stage.revision,
                CONFLICT,
            )?;
            self.remove_stage(&base, &stage)?;
            return Ok(Value::Null);
        }
        if op == "files.reconcile" || op == "files.outcome" {
            let c = &stage.control;
            if op == "files.reconcile" {
                require(
                    v["fileId"] == c.file && number(v, "expectedRevision") == c.expected_revision,
                    CONFLICT,
                )?;
            }
            let mut report = stage.progress();
            report["status"] = json!("unknown");
            report["contentSize"] = quantity(c.size);
            report["fileExtension"] = json!(c.extension);
            report["mime"] = json!(c.mime);
            report["deleted"] = json!(c.content_deleted);
            return Ok(report);
        }
        if op == "files.upload.begin" {
            require(stage.matches_begin(v), CONFLICT)?;
        } else if op != "files.upload.append" {
            require(
                v["revision"].as_i64().is_none_or(|n| n == stage.revision),
                CONFLICT,
            )?;
        }
        self.locked(&base, true, |s| self.parent(s, &stage))?;
        match op {
            "files.upload.append" => self.append_document(&base, &mut stage, v),
            "files.upload.commit" => {
                if let Some(total) = v.get("totalBytes") {
                    require(attachment_length(total)? as u64 == stage.received, CONFLICT)?;
                }
                self.finish_document(&base, &stage, false)
            }
            "files.upload.read" => self.draft_range(&base, &stage, v),
            "files.upload.state"
            | "files.upload.begin"
            | "files.edit.prepare"
            | "files.candidate.capture" => {
                let _ = self.stage_prefix(&base, &stage)?;
                Ok(stage.progress())
            }
            "files.delete" | "files.restore" | "files.write" => {
                self.finish_document(&base, &stage, false)
            }
            _ => Err(CONFLICT),
        }
    }
}
