use super::*;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);

pub(super) struct Destination {
    pub action: u32,
    pub supervised: bool,
    pub install: Option<HostCall>,
}

impl Destination {
    pub fn deny(self) {
        if self.action == OPEN_REMINDER {
            notifications::next_click();
        }
        if self.supervised {
            crate::supervisor::report("denied");
        }
        if let Some(call) = self.install {
            call.resolve(
                serde_json::json!({"ok":false,"code":"update_shutdown_failed"})
                    .to_string()
                    .into(),
            );
        }
    }
}

struct Pending {
    id: String,
    deadline: Instant,
    answer: Option<bool>,
    destination: Destination,
}

#[derive(Default)]
pub(super) struct Retirement {
    ready: bool,
    sequence: u64,
    pending: Option<Pending>,
    install: Option<HostCall>,
    pub installing: bool,
}

impl Retirement {
    pub fn register(shared: &Arc<Mutex<Self>>, channel: &nsh_engine::HostChannel) {
        let state = shared.clone();
        channel.handle("window.retire", move |call| {
            let accepted = {
                let mut state = state.lock().unwrap();
                if call.data() == "ready" {
                    state.ready = true;
                    true
                } else {
                    state.reply(call.data(), Instant::now())
                }
            };
            if accepted {
                call.resolve(true.into());
                notify(RETIRE_REPLY);
            } else {
                call.reject("invalid_argument");
            }
        });
        let state = shared.clone();
        channel.handle("update.install", move |call| {
            let mut state = state.lock().unwrap();
            if !state.ready || state.busy() || state.install.is_some() {
                call.reject("busy");
            } else {
                state.install = Some(call);
                notify(INSTALL);
            }
        });
    }
    pub fn take_install(&mut self) -> Option<HostCall> {
        self.install.take()
    }
    pub fn hiding(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.destination.action == HIDE)
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.installing
    }
    fn start(&mut self, destination: Destination, now: Instant) -> String {
        self.sequence += 1;
        let id = self.sequence.to_string();
        self.pending = Some(Pending {
            id: id.clone(),
            deadline: now + LIMIT,
            answer: None,
            destination,
        });
        id
    }
    fn reply(&mut self, reply: &serde_json::Value, now: Instant) -> bool {
        let Some(pending) = self.pending.as_mut() else {
            return false;
        };
        if reply["requestId"] != pending.id || pending.answer.is_some() || now >= pending.deadline {
            return false;
        }
        pending.answer = reply["allowed"].as_bool();
        pending.answer.is_some()
    }
    pub fn finish(&mut self, cancel: bool, now: Instant) -> Option<(String, Destination, bool)> {
        let pending = self.pending.as_ref()?;
        if !cancel && now < pending.deadline && pending.answer.is_none() {
            return None;
        }
        let pending = self.pending.take()?;
        Some((
            pending.id,
            pending.destination,
            !cancel && now < pending.deadline && pending.answer == Some(true),
        ))
    }
}
impl Window {
    pub fn request_retirement(&self, destination: Destination) -> Option<Destination> {
        let Some(view) = &self.view else {
            return Some(destination);
        };
        let mut gate = self.retirement.lock().unwrap();
        if gate.busy() {
            drop(gate);
            destination.deny();
            return None;
        }
        if !gate.ready {
            return Some(destination);
        }
        let id = gate.start(destination, Instant::now());
        drop(gate);
        let _ = unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(view.0.hwnd(), false)
        };
        if view.0.host().send("retire", id.into()).is_err() {
            self.complete_retirement(true);
        }
        None
    }
    pub fn resume(&self, id: String) {
        if let Some(view) = &self.view {
            let _ = view.0.host().send("resume", id.into());
            unsafe {
                let _ =
                    windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(view.0.hwnd(), true);
                if IsIconic(self.parent).as_bool() || !IsWindowVisible(self.parent).as_bool() {
                    let _ = ShowWindow(self.parent, SW_RESTORE);
                }
                let _ = SetForegroundWindow(self.parent);
            }
        }
    }
    pub fn complete_retirement(&self, cancel: bool) -> Option<Destination> {
        let completed = self
            .retirement
            .lock()
            .unwrap()
            .finish(cancel, Instant::now());
        let (id, destination, allowed) = completed?;
        if allowed {
            return Some(destination);
        }
        destination.deny();
        self.resume(id);
        None
    }
}

#[test]
fn only_current_timely_retirement_reply_can_release_a_window() {
    let now = Instant::now();
    let mut gate = Retirement::default();
    let request = || Destination {
        action: HIDE,
        supervised: false,
        install: None,
    };
    let reply = |id: &str, allowed: bool| serde_json::json!({"requestId":id,"allowed":allowed});
    let first = gate.start(request(), now);
    assert!(gate.busy());
    assert!(gate.finish(false, now).is_none());
    assert!(!gate.finish(true, now).unwrap().2);
    let next = gate.start(request(), now);
    assert!(!gate.reply(&reply(&first, true), now));
    assert!(gate.reply(&reply(&next, false), now));
    assert!(!gate.reply(&reply(&next, true), now));
    assert!(!gate.finish(false, now).unwrap().2);
    let late = gate.start(request(), now);
    assert!(!gate.reply(&reply(&late, true), now + LIMIT));
    assert!(!gate.finish(false, now + LIMIT).unwrap().2);
    let current = gate.start(request(), now);
    assert!(gate.reply(&reply(&current, true), now));
    assert!(gate.finish(false, now).unwrap().2);
    assert!(!gate.busy());
}
