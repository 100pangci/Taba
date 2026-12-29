//! Let Taba finish cooperative cancellation when the console host disappears.
//! Win32 normally ends the process on return from a CLOSE callback. On Unix the
//! shell or terminal delivers SIGHUP/SIGTERM. Signal handlers only publish an
//! atomic flag; the main loop restores the terminal and drains owned resources.
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

pub static LOST: AtomicBool = AtomicBool::new(false);
static DRAINED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::System::{Console::*, Threading::Sleep};

    unsafe extern "system" fn notify(event: u32) -> i32 {
        if !matches!(
            event,
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
        ) {
            return 0;
        }
        super::LOST.store(true, Ordering::Release);
        // A host can impose a shorter system timeout. Keep the wait bounded.
        for _ in 0..180 {
            if super::DRAINED.load(Ordering::Acquire) {
                break;
            }
            unsafe { Sleep(10) };
        }
        1
    }

    pub struct PlatformGuard;
    impl PlatformGuard {
        pub fn install() -> io::Result<Self> {
            // Only a single foreground command or TUI session runs per process.
            if unsafe { SetConsoleCtrlHandler(Some(notify), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self)
        }
    }
    impl Drop for PlatformGuard {
        fn drop(&mut self) {
            unsafe {
                SetConsoleCtrlHandler(Some(notify), 0);
            }
        }
    }
}

#[cfg(all(unix, feature = "tui"))]
pub use platform::EditorSignals;
#[cfg(unix)]
mod platform {
    use super::*;

    #[cfg(feature = "tui")]
    const SIGINT: i32 = 2;
    const SIGHUP: i32 = 1;
    const SIGTERM: i32 = 15;
    const SIG_ERR: usize = usize::MAX;
    const SIGNALS: [i32; 2] = [SIGHUP, SIGTERM];

    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }

    // The handler is deliberately async-signal-safe: one lock-free store.
    // The TUI loop notices it within one poll interval and unwinds through
    // Restore, which writes the terminal teardown sequences and restores raw mode.
    // A cooked TTY sends SIGINT to the whole foreground process group.
    // The child gets the default disposition at exec. Its parent must live
    // long enough to reclaim raw mode and report unsaved documents.
    #[cfg(feature = "tui")]
    pub struct EditorSignals(usize);
    #[cfg(feature = "tui")]
    impl EditorSignals {
        pub fn new() -> io::Result<Self> {
            unsafe extern "C" fn during_editor(_: i32) {}
            let old = unsafe { signal(SIGINT, during_editor as *const () as usize) };
            if old == SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(old))
        }
    }
    #[cfg(feature = "tui")]
    impl Drop for EditorSignals {
        fn drop(&mut self) {
            unsafe {
                signal(SIGINT, self.0);
            }
        }
    }
    unsafe extern "C" fn notify(_signal: i32) {
        super::LOST.store(true, Ordering::Release);
    }

    pub struct PlatformGuard {
        previous: [usize; SIGNALS.len()],
    }

    impl PlatformGuard {
        pub fn install() -> io::Result<Self> {
            let handler = notify as unsafe extern "C" fn(i32) as usize;
            let mut previous = [SIG_ERR; SIGNALS.len()];
            for (index, &sig) in SIGNALS.iter().enumerate() {
                let old = unsafe { signal(sig, handler) };
                if old == SIG_ERR {
                    let error = io::Error::last_os_error();
                    for (restore, &old_sig) in SIGNALS.iter().take(index).enumerate() {
                        if previous[restore] != SIG_ERR {
                            unsafe {
                                signal(old_sig, previous[restore]);
                            }
                        }
                    }
                    return Err(error);
                }
                previous[index] = old;
            }
            Ok(Self { previous })
        }
    }

    impl Drop for PlatformGuard {
        fn drop(&mut self) {
            for (index, &sig) in SIGNALS.iter().enumerate() {
                if self.previous[index] != SIG_ERR {
                    unsafe {
                        signal(sig, self.previous[index]);
                    }
                }
            }
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    use super::*;
    pub struct PlatformGuard;
    impl PlatformGuard {
        pub fn install() -> io::Result<Self> {
            Ok(Self)
        }
    }
    impl Drop for PlatformGuard {
        fn drop(&mut self) {}
    }
}

pub struct Guard(platform::PlatformGuard);

impl Guard {
    pub fn install() -> io::Result<Self> {
        platform::PlatformGuard::install().map(Self)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        DRAINED.store(true, Ordering::Release);
        let _ = &self.0;
    }
}

#[cfg(feature = "tui")]
pub fn lost() -> bool {
    LOST.load(Ordering::Acquire)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn raise(signal: i32) -> i32;
    }

    #[test]
    fn unix_terminal_signals_set_the_lost_flag_and_restore_handlers() {
        let previous = LOST.swap(false, Ordering::SeqCst);
        {
            let guard = Guard::install().unwrap();
            for signal in [1, 15] {
                LOST.store(false, Ordering::SeqCst);
                assert_eq!(unsafe { raise(signal) }, 0);
                assert!(LOST.load(Ordering::SeqCst), "signal {signal}");
            }
            drop(guard);
        }
        // After dropping the guard, SIGHUP/SIGTERM are restored to their
        // inherited dispositions; do not send them again in this process.
        LOST.store(previous, Ordering::SeqCst);
    }
}
