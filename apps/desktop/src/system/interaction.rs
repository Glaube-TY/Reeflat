use super::*;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::core::BOOL;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

static EPOCH: AtomicU64 = AtomicU64::new(0);
pub fn cancel_interaction() {
    EPOCH.fetch_add(1, Ordering::AcqRel);
}

pub(super) struct Owner(pub HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
pub(super) fn owner() -> windows::core::Result<Owner> {
    unsafe {
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("ReeflatMenu"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?;
        let _ = SetForegroundWindow(window);
        Ok(Owner(window))
    }
}

unsafe extern "system" fn dismiss(window: HWND, _: LPARAM) -> BOOL {
    unsafe {
        let mut class = [0u16; 32];
        let length = GetClassNameW(window, &mut class) as usize;
        let name = String::from_utf16_lossy(&class[..length]);
        if name == "#32770" || name.eq_ignore_ascii_case("static") {
            let message = if name == "#32770" {
                WM_CLOSE
            } else {
                WM_CANCELMODE
            };
            let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
        }
    }
    true.into()
}

pub(super) fn watch(
    current: &(dyn Fn() -> bool + Sync),
    run: impl FnOnce(&dyn Fn() -> bool) -> Result<Value>,
) -> Result<Value> {
    let epoch = EPOCH.load(Ordering::Acquire);
    let valid = || epoch == EPOCH.load(Ordering::Acquire) && current();
    if !valid() {
        return Err(DENIED);
    }
    let thread = unsafe { GetCurrentThreadId() };
    std::thread::scope(|scope| {
        let (done, closed) = std::sync::mpsc::channel::<()>();
        let check = &valid;
        scope.spawn(move || {
            while matches!(
                closed.recv_timeout(Duration::from_millis(60)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                if !check() {
                    unsafe {
                        let _ = EnumThreadWindows(thread, Some(dismiss), LPARAM(0));
                    }
                }
            }
        });
        let reply = run(&valid);
        drop(done);
        if valid() {
            reply
        } else {
            Err(Error("unknown"))
        }
    })
}

#[test]
fn invalidation_and_cancel_retire_the_watcher() {
    use std::sync::atomic::AtomicBool;
    let live = AtomicBool::new(true);
    assert_eq!(
        watch(&|| live.load(Ordering::Acquire), |check| {
            assert!(check());
            live.store(false, Ordering::Release);
            assert!(!check());
            Ok(Value::Null)
        }),
        Err(Error("unknown"))
    );
    assert_eq!(watch(&|| false, |_| panic!()), Err(DENIED));
    assert_eq!(
        watch(&|| true, |check| {
            cancel_interaction();
            assert!(!check());
            Ok(Value::Null)
        }),
        Err(Error("unknown"))
    );
    assert_eq!(
        watch(&|| true, |_| Ok(json!({"cancelled":true}))),
        Ok(json!({"cancelled":true}))
    );
}
