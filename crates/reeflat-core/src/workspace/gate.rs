use super::*;
use reeflat_contract::broker::{Context, UpdateGate as Admission};
use std::sync::Condvar;

#[derive(Clone, Default)]
pub struct UpdateGate(Arc<(Mutex<State>, Condvar)>);
#[derive(Default)]
struct State {
    draining: bool,
    next: u64,
    calls: BTreeMap<u64, Option<Context>>,
}
struct Guard(UpdateGate, u64);
impl Drop for Guard {
    fn drop(&mut self) {
        let (state, notify) = self.0.0.as_ref();
        let mut state = state.lock().unwrap();
        if let Some(Some(ctx)) = state.calls.remove(&self.1) {
            ctx.cancel()
        }
        notify.notify_all()
    }
}
impl Admission for UpdateGate {
    fn enter(&self, context: &Context, interruptible: bool) -> Option<(Context, Box<dyn Send>)> {
        let mut state = self.0.0.lock().unwrap();
        if state.draining {
            return None;
        }
        let ctx = if interruptible {
            context.child()
        } else {
            context.clone()
        };
        state.next += 1;
        let key = state.next;
        state.calls.insert(key, interruptible.then(|| ctx.clone()));
        Some((ctx, Box::new(Guard(self.clone(), key))))
    }
}
#[derive(Serialize)]
pub struct UpdateActivity {
    pub cancellable: usize,
    pub wait_only: usize,
}
impl UpdateGate {
    pub fn inspect(&self) -> UpdateActivity {
        let state = self.0.0.lock().unwrap();
        let cancellable = state.calls.values().flatten().count();
        UpdateActivity {
            cancellable,
            wait_only: state.calls.len() - cancellable,
        }
    }
    pub fn await_admission(&self, ctx: &Context) -> Option<Box<dyn Send>> {
        while !ctx.cancelled() {
            if let Some((_, guard)) = self.enter(ctx, false) {
                return Some(guard);
            }
            let (state, notify) = self.0.as_ref();
            drop(
                notify
                    .wait_timeout_while(state.lock().unwrap(), Duration::from_millis(20), |s| {
                        s.draining
                    })
                    .unwrap(),
            );
        }
        None
    }
    pub fn drain(&self, ctx: &Context) -> Result<()> {
        let (state, notify) = self.0.as_ref();
        let mut state = state.lock().unwrap();
        require(!state.draining, CONFLICT)?;
        state.draining = true;
        for call in state.calls.values().flatten() {
            call.cancel()
        }
        while !state.calls.is_empty() && !ctx.cancelled() {
            state = notify
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap()
                .0
        }
        if ctx.cancelled() {
            drop(state);
            self.release();
            return Err(Error("cancelled"));
        }
        Ok(())
    }
    pub fn release(&self) {
        self.0.0.lock().unwrap().draining = false;
        self.0.1.notify_all()
    }
}
