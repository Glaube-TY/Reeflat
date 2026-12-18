use crate::windows_child::{self, Child};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc, Condvar, Mutex,
    },
    thread,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const PACKAGE_FRAME_LIMIT: usize = 6 * 1024 * 1024;
const CALL_LIMIT: usize = 32;

fn failure(id: &str, code: &str) -> Value {
    json!({"id": id, "ok": false, "code": code})
}

struct FrameWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for FrameWriter {
    fn write(&mut self, content: &[u8]) -> io::Result<usize> {
        if content.len() > self.limit - self.bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        self.bytes.extend_from_slice(content);
        Ok(content.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(frame: &Value, limit: usize) -> Result<Vec<u8>, serde_json::Error> {
    let mut writer = FrameWriter {
        bytes: Vec::new(),
        limit: limit - 1,
    };
    serde_json::to_writer(&mut writer, frame)?;
    writer.bytes.push(b'\n');
    Ok(writer.bytes)
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unterminated frame",
                ))
            };
        }
        let end = available.iter().position(|byte| *byte == b'\n');
        let count = end.unwrap_or(available.len());
        if count > FRAME_LIMIT - frame.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        frame.extend_from_slice(&available[..count]);
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(Some(frame));
        }
    }
}

struct Gate {
    accepting: bool,
    writes: Option<SyncSender<Vec<u8>>>,
    outstanding: HashMap<String, Option<oneshot::Sender<Value>>>,
    search_owners: HashMap<String, String>,
    claims: HashMap<String, oneshot::Sender<Value>>,
    native: Option<mpsc::Sender<Value>>,
    worker: bool,
    checkpoint: CloseCheckpoint,
    workspace_error: Option<&'static str>,
    reader_done: bool,
}

#[derive(Default)]
struct CloseCheckpoint {
    space: Option<String>,
    minimum: u64,
    invalid: bool,
    receipt: Option<Value>,
}

fn saved_at(value: &Value) -> Option<u64> {
    let digits = value.as_str()?;
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u64>()
        .ok()
        .filter(|stamp| *stamp <= i64::MAX as u64)
}

impl CloseCheckpoint {
    fn observe(&mut self, reply: &Value) {
        if reply.get("spaceId").is_none() && reply.get("savedAt").is_none() {
            return;
        }
        let Some(space) = reply["spaceId"]
            .as_str()
            .filter(|s| Uuid::parse_str(s).is_ok_and(|id| !id.is_nil() && id.to_string() == *s))
        else {
            self.invalid = true;
            return;
        };
        let Some(stamp) = saved_at(&reply["savedAt"]) else {
            self.invalid = true;
            return;
        };
        if self.space.get_or_insert_with(|| space.to_owned()).as_str() != space {
            self.invalid = true;
        }
        self.minimum = self.minimum.max(stamp);
    }
    fn clean(&self) -> bool {
        !self.invalid
            && self.space.is_some()
            && self.receipt.as_ref().is_some_and(|reply| {
                reply["ok"] == true
                    && reply["spaceId"].as_str() == self.space.as_deref()
                    && saved_at(&reply["savedAt"]).is_some_and(|stamp| stamp >= self.minimum)
            })
    }
}

struct PipeState {
    gate: Mutex<Gate>,
    drained: Condvar,
}

impl PipeState {
    fn retire(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.accepting = false;
        gate.writes.take();
        gate.native.take();
        gate.claims.clear();
        gate.search_owners.clear();
        for (id, waiting) in gate.outstanding.drain() {
            if let Some(waiting) = waiting {
                let _ = waiting.send(failure(&id, "unknown"));
            }
        }
        self.drained.notify_all();
    }

    fn receive(&self, reply: Value) -> bool {
        let Some(fields) = reply.as_object() else {
            return false;
        };
        if let Some(frame) = fields
            .get("nativeCall")
            .or_else(|| fields.get("nativeCancel"))
            .or_else(|| fields.get("nativeClaimResult"))
        {
            let Some(id) = frame["id"]
                .as_str()
                .filter(|id| Uuid::parse_str(id).is_ok())
            else {
                return false;
            };
            if fields.len() != 2 || fields.get("format") != Some(&json!(1)) {
                return false;
            }
            let mut gate = self.gate.lock().unwrap();
            if fields.contains_key("nativeClaimResult") {
                if !frame["ok"].is_boolean() {
                    return false;
                }
                if let Some(waiter) = gate.claims.remove(id) {
                    let _ = waiter.send(frame.clone());
                }
                return true;
            }
            if gate
                .native
                .as_ref()
                .is_some_and(|native| native.try_send(reply.clone()).is_ok())
            {
                return true;
            }
            return !fields.contains_key("nativeCall")
                || gate
                    .send(&json!({"format":1,"nativeReply":failure(id,"capability_unavailable")}));
        }
        let Some(id) = fields.get("id").and_then(Value::as_str) else {
            return false;
        };
        if fields.get("ok").and_then(Value::as_bool).is_none() {
            return false;
        }
        let mut gate = self.gate.lock().unwrap();
        if id == "workspace-open-error" && reply["ok"] == false {
            gate.workspace_error = Some(match reply["code"].as_str() {
                Some("directory_confirmation_required") => "directory_confirmation_required",
                Some("insufficient_storage") => "insufficient_storage",
                Some("workspace_upgrade_failed") => "workspace_upgrade_failed",
                Some("workspace_identity_lost") => "workspace_identity_lost",
                Some("workspace_group_unproven") => "workspace_group_unproven",
                Some("workspace_name_conflict") => "workspace_name_conflict",
                Some("workspace_changed") => "workspace_changed",
                Some("unsupported_format") => "unsupported_format",
                Some("workspace_incomplete") => "workspace_incomplete",
                Some("root_in_use") => "root_in_use",
                Some("unsafe_path") => "unsafe_path",
                _ => "workspace_unavailable",
            });
            return true;
        }
        if id == "workspace-final-save" {
            if gate.checkpoint.receipt.replace(reply).is_some() {
                gate.checkpoint.invalid = true;
            }
            return true;
        }
        if gate.outstanding.contains_key(id) {
            gate.checkpoint.observe(&reply);
        }
        gate.search_owners.remove(id);
        if let Some(Some(waiting)) = gate.outstanding.remove(id) {
            let _ = waiting.send(reply);
        }
        if gate.outstanding.is_empty() {
            self.drained.notify_all();
        }
        true
    }
}

impl Gate {
    fn cancel_search(&mut self, owner: Option<&str>, id: &str) -> bool {
        if self
            .search_owners
            .get(id)
            .is_some_and(|key| owner.is_none_or(|owner| owner == key))
            && self.send(&json!({"format":1,"brokerCancel":{"id":id}}))
        {
            self.search_owners.remove(id);
            return true;
        }
        false
    }

    fn send(&self, message: &Value) -> bool {
        self.writes.as_ref().is_some_and(|writes| {
            encode(message, FRAME_LIMIT).is_ok_and(|frame| writes.try_send(frame).is_ok())
        })
    }
}

struct Waiting<'a> {
    id: String,
    state: &'a PipeState,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut gate = self.state.gate.lock().unwrap();
        if let Some(waiting) = gate.outstanding.get_mut(&self.id) {
            waiting.take();
            if gate.worker {
                gate.send(&json!({"format":1,"workerCancel":{"id":self.id}}));
            } else {
                gate.cancel_search(None, &self.id);
            }
        }
    }
}

pub struct Sidecar {
    state: Arc<PipeState>,
    child: Child,
    frames: Mutex<Option<mpsc::Receiver<Value>>>,
}

impl Sidecar {
    pub fn spawn(executable: &Path, arguments: &[&OsStr]) -> io::Result<Self> {
        let windows_child::Spawned {
            child,
            mut stdin,
            stdout,
            mut stderr,
        } = windows_child::spawn(executable, arguments)?;
        if !arguments.contains(&OsStr::new("--system-worker")) {
            crate::supervisor::report(&format!("child {}", child.id()));
        }
        let (write, frames) = sync_channel::<Vec<u8>>(2 * CALL_LIMIT + 1);
        let (native, calls) = mpsc::channel(32);
        let state = Arc::new(PipeState {
            gate: Mutex::new(Gate {
                accepting: true,
                writes: Some(write),
                outstanding: HashMap::new(),
                search_owners: HashMap::new(),
                claims: HashMap::new(),
                native: Some(native),
                worker: arguments.contains(&OsStr::new("--system-worker")),
                checkpoint: CloseCheckpoint::default(),
                workspace_error: None,
                reader_done: false,
            }),
            drained: Condvar::new(),
        });
        let reader_state = state.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(frame)) = read_frame(&mut reader) {
                let Ok(reply) = serde_json::from_slice(&frame) else {
                    break;
                };
                if !reader_state.receive(reply) {
                    break;
                }
            }
            reader_state.retire();
            reader_state.gate.lock().unwrap().reader_done = true;
            reader_state.drained.notify_all();
        });
        let writer_state = state.clone();
        thread::spawn(move || {
            for frame in frames {
                if stdin.write_all(&frame).is_err() {
                    writer_state.retire();
                    break;
                }
            }
        });
        thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(size) = stderr.read(&mut chunk) {
                if size == 0 {
                    break;
                }
            }
        });
        Ok(Self {
            state,
            child,
            frames: Mutex::new(Some(calls)),
        })
    }

    pub fn workspace_error(&self) -> Option<&'static str> {
        self.state.gate.lock().unwrap().workspace_error
    }

    pub fn native_frames(&self) -> Option<mpsc::Receiver<Value>> {
        self.frames.lock().unwrap().take()
    }

    pub fn control(&self, message: &Value) -> bool {
        self.state.gate.lock().unwrap().send(message)
    }

    pub fn pending(&self, id: &str) -> bool {
        self.state
            .gate
            .lock()
            .unwrap()
            .outstanding
            .get(id)
            .is_some_and(Option::is_some)
    }

    pub async fn claim(&self, id: &str) -> Value {
        let (waiter, reply) = oneshot::channel();
        {
            let mut gate = self.state.gate.lock().unwrap();
            if !gate.accepting
                || gate.claims.len() >= 16
                || gate.claims.contains_key(id)
                || !gate.send(&json!({"format":1,"nativeClaim":{"id":id}}))
            {
                return failure(id, "capability_unavailable");
            }
            gate.claims.insert(id.to_owned(), waiter);
        }
        if let Ok(Ok(response)) = timeout(Duration::from_secs(4), reply).await {
            return response;
        }
        self.state.gate.lock().unwrap().claims.remove(id);
        failure(id, "plugin_outcome_unknown")
    }

    pub fn cancel_search(&self, owner: &str, id: &str) -> bool {
        self.state
            .gate
            .lock()
            .unwrap()
            .cancel_search(Some(owner), id)
    }

    pub async fn invoke(&self, operation: &str, input: Value) -> Value {
        self.invoke_owned(operation, input, None).await
    }

    pub async fn invoke_owned(
        &self,
        operation: &str,
        input: Value,
        search: Option<(&str, &str)>,
    ) -> Value {
        let id = match search {
            Some((_, id))
                if operation == "platform.search.query"
                    && Uuid::parse_str(id).is_ok_and(|uuid| {
                        uuid.get_version_num() == 7 && uuid.to_string() == id
                    }) =>
            {
                id.to_owned()
            }
            Some(_) => return failure("", "invalid_argument"),
            None => Uuid::new_v4().to_string(),
        };
        let limit = match operation {
            "platform.plugins.inspect" | "platform.plugins.install" => PACKAGE_FRAME_LIMIT,
            _ => FRAME_LIMIT,
        };
        let frame = json!({"format": 1, "id": id, "operationId": operation, "input": input});
        self.exchange(id, frame, limit, operation, search).await
    }

    pub async fn prepare_update(&self, target: &str) -> Result<(), &'static str> {
        let id = Uuid::new_v4().to_string();
        let frame = json!({"format":1,"id":id,"nativeUpdate":"prepare","target":target});
        let reply = self
            .exchange(id, frame, FRAME_LIMIT, "nativeUpdate", None)
            .await;
        if reply["ok"] == true {
            let gate = self.state.gate.lock().unwrap();
            if !gate.checkpoint.invalid && gate.checkpoint.space.is_some() {
                return Ok(());
            }
        }
        Err(match reply["code"].as_str() {
            Some("insufficient_storage") => "insufficient_storage",
            Some("update_drain_timeout") => "update_drain_timeout",
            _ => "update_snapshot_failed",
        })
    }

    pub async fn confirm_update(&self, target: &str) -> Value {
        let id = Uuid::new_v4().to_string();
        let frame = json!({"format":1,"id":id,"nativeUpdate":"confirm","target":target});
        self.exchange(id, frame, FRAME_LIMIT, "nativeUpdate", None)
            .await
    }

    pub fn release_update(&self) {
        let frame = json!({"format":1,"id":Uuid::new_v4().to_string(),"nativeUpdate":"release","target":""});
        let writer = self.state.gate.lock().unwrap().writes.clone();
        if let (Some(writer), Ok(packet)) = (writer, encode(&frame, FRAME_LIMIT)) {
            let _ = writer.send(packet);
        }
    }

    async fn exchange(
        &self,
        id: String,
        frame: Value,
        limit: usize,
        operation: &str,
        search: Option<(&str, &str)>,
    ) -> Value {
        let Ok(frame) = encode(&frame, limit) else {
            return failure(&id, "invalid_argument");
        };
        let (waiting, response) = oneshot::channel();
        {
            let mut gate = self.state.gate.lock().unwrap();
            if !gate.accepting
                || gate.outstanding.len() >= CALL_LIMIT
                || gate.outstanding.contains_key(&id)
            {
                return failure(&id, "capability_unavailable");
            }
            if !gate
                .writes
                .as_ref()
                .is_some_and(|writes| writes.try_send(frame).is_ok())
            {
                return failure(&id, "capability_unavailable");
            }
            if let Some((owner, _)) = search {
                gate.search_owners.insert(id.clone(), owner.to_owned());
            }
            gate.outstanding.insert(id.clone(), Some(waiting));
        }
        let waiting = Waiting {
            id,
            state: &self.state,
        };
        let duration = match operation {
            "nativeUpdate" => 960,
            "platform.views.invoke" | "platform.views.menu.invoke" => 135,
            "native.programs.choose" | "native.resources.choose" | "native.resources.menu" => 125,
            "platform.storage.describe" | "platform.backup.recover" => 900,
            "platform.workspaces.read"
            | "platform.backup.snapshots"
            | "platform.safety.heartbeat" => 60,
            _ => 15,
        };
        match timeout(Duration::from_secs(duration), response).await {
            Ok(Ok(reply)) => reply,
            _ => failure(&waiting.id, "unknown"),
        }
    }

    pub async fn background(&self) {
        let id = Uuid::new_v4().to_string();
        let frame = json!({"format":1,"id":id,"nativeUpdate":"background","target":""});
        let _ = self
            .exchange(id, frame, FRAME_LIMIT, "background", None)
            .await;
        let _ = self.invoke("native.desktop.background", json!({})).await;
    }

    pub fn exited(&self) -> bool {
        self.child.wait(Duration::ZERO).unwrap_or(true)
    }

    pub fn stop_accepting(&self) {
        self.state.gate.lock().unwrap().accepting = false;
    }

    pub fn shutdown(&self) -> io::Result<()> {
        self.stop_accepting();
        {
            let gate = self.state.gate.lock().unwrap();
            let (mut gate, _) = self
                .state
                .drained
                .wait_timeout_while(gate, Duration::from_secs(5), |gate| {
                    !gate.outstanding.is_empty()
                })
                .unwrap();
            gate.writes.take();
        }
        if self.child.wait(Duration::from_secs(5))? {
            return Ok(());
        }
        self.child.terminate()?;
        if self.child.wait(Duration::from_secs(4))? {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "sidecar did not exit",
            ))
        }
    }

    pub fn shutdown_clean(&self, require_root: bool) -> io::Result<()> {
        let mut gate = self.state.gate.lock().unwrap();
        gate.accepting = false;
        if require_root {
            gate.send(&json!({"format":1,"nativeExit":true}));
        }
        gate.writes.take();
        drop(gate);
        if !self.child.wait(Duration::from_secs(50))? || self.child.exit_code()? != 0 {
            return Err(io::Error::other("kernel did not exit cleanly"));
        }
        if require_root {
            let gate = self.state.gate.lock().unwrap();
            let (gate, _) = self
                .state
                .drained
                .wait_timeout_while(gate, Duration::from_secs(5), |gate| !gate.reader_done)
                .unwrap();
            if !gate.reader_done || !gate.checkpoint.clean() {
                return Err(io::Error::other("workspace close receipt missing"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    #[test]
    fn requires_consistent_save() {
        let space = Uuid::new_v4().to_string();
        let mut checkpoint = CloseCheckpoint::default();
        checkpoint.observe(&json!({"spaceId":space,"savedAt":"42"}));
        assert!(!checkpoint.clean());
        for stamp in [
            json!("41"),
            json!("-1"),
            json!(1.5),
            json!(null),
            json!("+43"),
            json!("18446744073709551615"),
        ] {
            checkpoint.receipt = Some(json!({"ok":true,"spaceId":space,"savedAt":stamp}));
            assert!(!checkpoint.clean());
        }
        checkpoint.receipt = Some(json!({"ok":true,"spaceId":Uuid::new_v4(),"savedAt":"43"}));
        assert!(!checkpoint.clean());
        checkpoint.receipt = Some(json!({"ok":false,"spaceId":space,"savedAt":"43"}));
        assert!(!checkpoint.clean());
        checkpoint.receipt = Some(json!({"ok":true,"spaceId":space,"savedAt":"42"}));
        assert!(checkpoint.clean());
    }
}
