mod view;
#[cfg(any(test, windows))]
mod vt;
#[cfg(windows)]
mod windows;
fn native_event(wait: std::time::Duration) -> std::io::Result<Option<crossterm::event::Event>> {
    if event::poll(wait)? {
        Ok(Some(event::read()?))
    } else {
        Ok(None)
    }
}
mod input;
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, Write, stdout},
    path::Path,
    time::Duration,
};
use taba_classic::{Preferences, Scene, Ui};

struct Restore {
    #[cfg(windows)]
    modes: [Option<u32>; 2],
}
#[cfg(windows)]
fn console_mode(index: usize, mode: Option<u32>) -> Option<u32> {
    use windows_sys::Win32::System::Console::*;
    let mut value = 0;
    unsafe {
        let handle = GetStdHandle(if index == 0 {
            STD_INPUT_HANDLE
        } else {
            STD_OUTPUT_HANDLE
        });
        if GetConsoleMode(handle, &mut value) == 0 {
            return None;
        }
        if let Some(m) = mode {
            SetConsoleMode(handle, m);
        }
    }
    Some(value)
}
impl Restore {
    fn new() -> Self {
        Self {
            #[cfg(windows)]
            modes: [console_mode(0, None), console_mode(1, None)],
        }
    }
    fn begin(&self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        execute!(
            stdout(),
            EnterAlternateScreen,
            Hide,
            EnableBracketedPaste,
            EnableFocusChange,
            EnableMouseCapture
        )?;
        Ok(())
    }
}
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            DisableMouseCapture,
            DisableFocusChange,
            DisableBracketedPaste,
            Show,
            LeaveAlternateScreen
        );
        let _ = stdout().flush();
        let _ = terminal::disable_raw_mode();
        #[cfg(windows)]
        for (index, &mode) in self.modes.iter().enumerate() {
            console_mode(index, mode);
        }
    }
}
pub fn run(path: &Path) -> io::Result<()> {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(|| with_restore(|| session(path)));
    std::panic::set_hook(previous);
    result.unwrap_or_else(|_| {
        Err(io::Error::other(
            "终端会话异常，已请求恢复原模式。请检查未完成任务。",
        ))
    })
}
fn with_restore(run: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let restore = Restore::new();
    restore.begin()?;
    run()
}
fn session(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let _close = crate::close::Guard::install()?;
    let mut term = Terminal::new(CrosstermBackend::new(stdout()))?;
    term.clear()?;
    let mut ui = Ui::new(path, true, Preferences::load());
    #[cfg(windows)]
    let mut reader = windows::Reader::new();
    let mut mouse = true;
    let mut redraw = true;
    let mut scene = Scene::build(&mut ui, 0, 0);
    while !ui.exit {
        #[cfg(windows)]
        if crate::close::lost() {
            // Ui::drop wakes paused / waiting jobs and joins each worker.
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "终端已断开，已请求停止未结束的任务",
            ));
        }
        if mouse != ui.mouse {
            mouse = ui.mouse;
            if mouse {
                execute!(stdout(), EnableMouseCapture)?
            } else {
                execute!(stdout(), DisableMouseCapture)?
            }
            #[cfg(windows)]
            reader.configure(mouse);
        }
        let changed = ui.poll();
        if redraw || changed {
            term.draw(|f| {
                let area = f.area();
                scene = Scene::build(&mut ui, area.width as i32, area.height as i32);
                view::draw(f, &scene, &mut ui);
            })?;
            redraw = false;
        }
        let wait = Duration::from_millis(if ui.is_loading() || ui.mapping_pending() {
            12
        } else if ui.busy() {
            65
        } else {
            125
        });
        #[cfg(windows)]
        let next = reader.next(wait)?;
        #[cfg(not(windows))]
        let next = native_event(wait)?;
        if let Some(e) = next {
            if matches!(e, event::Event::Resize(..)) {
                term.clear()?;
                redraw = true;
            }
            input::handle(&mut ui, &scene, e);
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "run via scripts/console_probes.py in an isolated Windows ConPTY"]
fn console_scope_restores_on_panic_and_error() {
    use std::panic::{catch_unwind, set_hook, take_hook};
    let modes = || {
        [
            console_mode(0, None).unwrap(),
            console_mode(1, None).unwrap(),
        ]
    };
    let before = modes();
    let err = with_restore(|| {
        assert_ne!(modes(), before);
        Err(io::Error::other("injected error"))
    });
    assert!(err.is_err());
    assert_eq!(modes(), before);
    let old = take_hook();
    set_hook(Box::new(|_| {}));
    let mut reached = false;
    let err = catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_restore(|| {
            let _reader = windows::Reader::new();
            reached = modes() != before;
            panic!("injected panic");
        })
    }));
    set_hook(old);
    assert!(reached && err.is_err());
    assert_eq!(modes(), before);
    eprintln!("Taba RESTORE PASS {before:?}");
}
