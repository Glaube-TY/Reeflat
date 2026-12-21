use super::*;
use std::cell::Cell;

const MAX_WAIT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy)]
struct Budget {
    remaining: Duration,
    deadline: Instant,
}

thread_local! {
    static CURRENT: Cell<Option<Budget>> = const { Cell::new(None) };
}

pub(super) struct Invocation(Option<Budget>);

impl Invocation {
    pub(super) fn start(deadline: Instant) -> Self {
        Self(CURRENT.replace(Some(Budget {
            remaining: MAX_WAIT,
            deadline,
        })))
    }

    pub(super) fn deadline(&self) -> Instant {
        CURRENT.get().unwrap().deadline
    }
}

impl Drop for Invocation {
    fn drop(&mut self) {
        CURRENT.set(self.0)
    }
}

pub fn wait_for_interaction<T>(wait: impl FnOnce(Instant) -> T) -> Option<T> {
    let Some(mut budget) = CURRENT.get() else {
        let end = Instant::now() + MAX_WAIT;
        let result = wait(end);
        return (Instant::now() < end).then_some(result);
    };
    let start = Instant::now();
    if start >= budget.deadline || budget.remaining.is_zero() {
        return None;
    }
    CURRENT.set(Some(Budget {
        remaining: Duration::ZERO,
        deadline: start,
    }));
    let result = wait(start + budget.remaining);
    let elapsed = start.elapsed().min(budget.remaining);
    budget.deadline += elapsed;
    budget.remaining -= elapsed;
    CURRENT.set(Some(budget));
    (!budget.remaining.is_zero()).then_some(result)
}

#[test]
fn cumulative_interaction_stops_and_restores() {
    assert!(wait_for_interaction(|_| ()).is_some());
    let original = Instant::now() + Duration::from_secs(5);
    let scope = Invocation::start(original);
    assert_eq!(
        wait_for_interaction(|end| {
            assert!(end.duration_since(Instant::now()) > Duration::from_secs(119));
            assert!(wait_for_interaction(|_| ()).is_none());
            1
        }),
        Some(1)
    );
    let first = scope.deadline();
    assert!(first >= original);
    let mut budget = CURRENT.get().unwrap();
    assert!(budget.remaining <= MAX_WAIT);
    budget.remaining = Duration::from_millis(5);
    CURRENT.set(Some(budget));
    assert!(wait_for_interaction(|_| std::thread::sleep(Duration::from_millis(10))).is_none());
    assert_eq!(scope.deadline(), first + Duration::from_millis(5));
    assert!(wait_for_interaction(|_| panic!()).is_none());
    drop(scope);
    assert!(CURRENT.get().is_none());
}
