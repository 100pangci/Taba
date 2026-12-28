//! Let Taba finish cooperative cancellation when the console host disappears.
//! Win32 normally ends the process on return from a CLOSE callback. The callback
//! must not touch stdout, an SDK stream or application locks.
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::{Console::*, Threading::Sleep};

pub static LOST: AtomicBool = AtomicBool::new(false);
static DRAINED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn notify(event: u32) -> i32 {
    if !matches!(
        event,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        return 0;
    }
    LOST.store(true, Ordering::Release);
    // A host can impose a shorter system timeout. Keep the wait bounded.
    for _ in 0..180 {
        if DRAINED.load(Ordering::Acquire) {
            break;
        }
        unsafe { Sleep(10) };
    }
    1
}
pub struct Guard;
impl Guard {
    pub fn install() -> std::io::Result<Self> {
        // Only a single foreground command or TUI session runs per process.
        if unsafe { SetConsoleCtrlHandler(Some(notify), 1) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        DRAINED.store(true, Ordering::Release);
        unsafe {
            SetConsoleCtrlHandler(Some(notify), 0);
        }
    }
}
#[cfg(feature = "tui")]
pub fn lost() -> bool {
    LOST.load(Ordering::Acquire)
}
