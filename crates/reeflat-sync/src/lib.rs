mod network;
pub use network::Config;
use network::Hub;
use reeflat_contract::Fault;
use reeflat_core::Space;
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

#[derive(PartialEq, Debug, Clone, Copy)]
enum Phase {
    Local,
    Running,
    Publishing,
    Completed,
    Failed,
    Cancelled,
}

struct Gate {
    start: Instant,
    phase: Phase,
    released: bool,
    abort: bool,
}

impl Gate {
    fn running(&self) -> bool {
        matches!(self.phase, Phase::Running | Phase::Publishing)
    }
    fn advance(&mut self, command: &str, elapsed: Duration) -> Value {
        let seconds = elapsed.as_secs();
        let skip = seconds >= 1 && !self.released;
        let cancel = seconds >= 30 && self.phase == Phase::Running;
        if command == "cancel" && cancel {
            self.abort = true
        }
        if !self.released && (!self.running() || seconds >= 5 || skip && command == "skip") {
            self.released = true;
            println!(
                "gate-release phase={:?} elapsed_ms={} manual={}",
                self.phase,
                elapsed.as_millis(),
                command == "skip"
            );
        }
        json!({"open":self.released,"skip":skip && !self.released,"cancel":cancel && !self.abort,"slow":self.running() && seconds>=10,
        "running":self.running(),"phase":format!("{:?}",self.phase)})
    }
}

pub struct Engine {
    space: Mutex<Space>,
    hub: Option<Hub>,
    gate: Mutex<Gate>,
}

impl Engine {
    pub fn start(space: Space, config: Option<Config>) -> Result<Arc<Self>, Fault> {
        let hub = config.map(Hub::new).transpose()?;
        let engine = Arc::new(Self {
            space: Mutex::new(space),
            hub,
            gate: Mutex::new(Gate {
                phase: Phase::Local,
                start: Instant::now(),
                released: false,
                abort: false,
            }),
        });
        engine.launch();
        Ok(engine)
    }

    fn launch(self: &Arc<Self>) {
        if self.hub.is_none() {
            return;
        }
        let mut gate = self.gate.lock().unwrap();
        if gate.running() {
            return;
        }
        gate.phase = Phase::Running;
        gate.abort = false;
        gate.start = Instant::now();
        let engine = self.clone();
        thread::spawn(move || {
            let hub = engine.hub.as_ref().unwrap();
            let mut attempt = 0;
            let outcome = loop {
                if engine.check().is_err() {
                    break Phase::Cancelled;
                }
                match hub.sync(&engine) {
                    Ok(()) => break Phase::Completed,
                    Err(Fault::Busy) if attempt < 45 => {
                        attempt += 1;
                        thread::sleep(Duration::from_millis(800));
                    }
                    Err(failure) => {
                        eprintln!("sync failed {failure}");
                        break Phase::Failed;
                    }
                }
            };
            let mut gate = engine.gate.lock().unwrap();
            gate.phase = if gate.abort && gate.phase != Phase::Publishing {
                Phase::Cancelled
            } else {
                outcome
            };
            let elapsed = gate.start.elapsed();
            gate.advance("", elapsed);
            println!(
                "sync-finish phase={:?} elapsed_ms={}",
                gate.phase,
                elapsed.as_millis()
            );
        });
    }

    pub fn lock(&self) -> Result<MutexGuard<'_, Space>, Fault> {
        self.space.lock().map_err(|_| Fault::Storage)
    }

    fn check(&self) -> Result<(), Fault> {
        if self.gate.lock().unwrap().abort {
            Err(Fault::Busy)
        } else {
            Ok(())
        }
    }

    fn begin_publish(&self) -> Result<(), Fault> {
        let mut gate = self.gate.lock().unwrap();
        if gate.abort {
            return Err(Fault::Busy);
        }
        gate.phase = Phase::Publishing;
        Ok(())
    }

    pub fn status(&self, command: &str) -> Value {
        let mut gate = self.gate.lock().unwrap();
        let elapsed = gate.start.elapsed();
        gate.advance(command, elapsed)
    }

    pub fn ready(&self) -> bool {
        self.status("")["open"] == true
    }

    pub fn shutdown(&self) {
        loop {
            {
                let mut gate = self.gate.lock().unwrap();
                if !gate.running() {
                    return;
                }
                if gate.phase == Phase::Running {
                    gate.abort = true
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn import(self: &Arc<Self>, reader: impl Read) -> Result<String, Fault> {
        if !self.ready() {
            return Err(Fault::Busy);
        }
        let objects = self.lock()?.objects()?;
        let blob = objects.import(reader)?;
        self.lock()?.attach(&blob)?;
        self.launch();
        Ok(blob.digest)
    }

    pub fn dispatch(self: &Arc<Self>, message: &str) -> String {
        if let Some(command) = message.strip_prefix("sync:") {
            if command == "start" && self.ready() {
                self.launch()
            }
            return self.status(command).to_string();
        }
        if !self.ready() {
            return r#"{"Err":"busy"}"#.into();
        }
        match self.lock() {
            Ok(mut space) => space.dispatch(message),
            Err(_) => r#"{"Err":"storage"}"#.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting() -> Gate {
        Gate {
            phase: Phase::Running,
            start: Instant::now(),
            released: false,
            abort: false,
        }
    }

    #[test]
    fn normal_release_and_manual_skip_only_after_one_second() {
        let mut gate = waiting();
        assert_eq!(
            gate.advance("skip", Duration::from_millis(999))["open"],
            false
        );
        assert_eq!(gate.advance("", Duration::from_secs(1))["skip"], true);
        assert_eq!(gate.advance("skip", Duration::from_secs(1))["open"], true);
        assert!(gate.running() && !gate.abort);
        let mut normal = waiting();
        normal.phase = Phase::Completed;
        assert_eq!(normal.advance("", Duration::ZERO)["open"], true);
    }

    #[test]
    fn automatic_local_slow_warning_and_cancellation_boundary() {
        let mut gate = waiting();
        for seconds in [4, 5, 9, 10, 29, 30] {
            let status = gate.advance("", Duration::from_secs(seconds));
            assert_eq!(status["open"], seconds >= 5);
            assert_eq!(status["slow"], seconds >= 10);
            assert_eq!(status["cancel"], seconds >= 30);
            assert!(!gate.abort);
        }
        gate.advance("cancel", Duration::from_secs(30));
        assert!(gate.abort);
        let folder = tempfile::tempdir().unwrap();
        let engine = Engine::start(Space::open(folder.path()).unwrap(), None).unwrap();
        *engine.gate.lock().unwrap() = gate;
        assert_eq!(engine.begin_publish(), Err(Fault::Busy));
        *engine.gate.lock().unwrap() = waiting();
        assert!(!engine.ready());
        assert!(engine.dispatch("{}").contains("busy"));
        engine.begin_publish().unwrap();
        let status = engine
            .gate
            .lock()
            .unwrap()
            .advance("cancel", Duration::from_secs(31));
        assert_eq!(status["cancel"], false);
        engine.check().unwrap();
    }
}
