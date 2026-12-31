mod view;
#[cfg(any(test, windows))]
mod vt;
#[cfg(windows)]
mod windows;
// 终端挂断时 Crossterm 可能在 EPOLLHUP 后持续读到 EOF，无法返回主循环。
// 单次 CLI 会话只有一个输入线程；让界面线程始终能看到信号并恢复终端。
#[cfg(not(windows))]
struct Pause(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
#[cfg(not(windows))]
struct InputEvents {
    events: std::sync::mpsc::Receiver<io::Result<event::Event>>,
    pause: std::sync::mpsc::Sender<Pause>,
}
#[cfg(not(windows))]
impl InputEvents {
    // Acknowledge between event polls. Dropping the resume sender wakes the
    // same reader once the terminal has been restored.
    fn suspend(&self) -> io::Result<std::sync::mpsc::Sender<()>> {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        self.pause
            .send(Pause(tx, wait))
            .map_err(|_| io::Error::other("input closed"))?;
        let start = std::time::Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(()) => return Ok(resume),
                Err(mpsc::RecvTimeoutError::Timeout)
                    if start.elapsed() < Duration::from_secs(2) =>
                {
                    // A full bounded event channel must not deadlock handoff.
                    while self.events.try_recv().is_ok() {}
                }
                Err(_) => return Err(io::Error::other("terminal handoff failed")),
            }
        }
    }
}
#[cfg(not(windows))]
fn input_events() -> InputEvents {
    use std::sync::mpsc;
    let (tx, events) = mpsc::sync_channel(64);
    let (pause, request) = mpsc::channel::<Pause>();
    std::thread::spawn(move || {
        loop {
            match request.try_recv() {
                Ok(Pause(ack, resume)) => {
                    if ack.send(()).is_ok() {
                        let _ = resume.recv();
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => (),
            }
            let next = match event::poll(Duration::from_millis(40)) {
                Ok(true) => event::read(),
                Ok(false) => continue,
                Err(e) => Err(e),
            };
            let stop = next.is_err();
            if tx.send(next).is_err() || stop {
                break;
            }
        }
    });
    InputEvents { events, pause }
}
#[cfg(windows)]
fn native_event(wait: Duration) -> io::Result<Option<event::Event>> {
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
impl Restore {
    fn leave(&self) {
        let _ = execute!(
            stdout(),
            DisableMouseCapture,
            DisableFocusChange,
            DisableBracketedPaste,
            crossterm::style::ResetColor,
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
impl Drop for Restore {
    fn drop(&mut self) {
        self.leave();
    }
}
pub fn run(path: &Path) -> io::Result<()> {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(|| {
        // Restore the TTY before waiting for pending scratch cleanup.
        taba_core::with_archive_cleanup(|| with_restore(|restore| session(path, restore)))
    });
    std::panic::set_hook(previous);
    result.unwrap_or_else(|_| Err(io::Error::other(crate::cli::help_text("usage.session"))))
}
fn with_restore(run: impl FnOnce(&Restore) -> io::Result<()>) -> io::Result<()> {
    let restore = Restore::new();
    restore.begin()?;
    run(&restore)
}
fn session(path: &Path, restore: &Restore) -> io::Result<()> {
    #[cfg(any(windows, unix))]
    let _close = crate::close::Guard::install()?;
    let mut term = Terminal::new(CrosstermBackend::new(stdout()))?;
    term.clear()?;
    let mut ui = Ui::new(path, true, Preferences::load());
    ui.resume_edits();
    #[cfg(windows)]
    let mut reader = windows::Reader::new();
    #[cfg(not(windows))]
    let reader = input_events();
    let mut mouse = true;
    let mut redraw = true;
    let mut scene = Scene::build(&mut ui, 0, 0);
    while !ui.exit {
        #[cfg(any(windows, unix))]
        if crate::close::lost() {
            // Ui::drop wakes paused / waiting jobs and joins each worker.
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                ui.language().text("usage.disconnect"),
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
        if let Some(launch) = ui.take_terminal_editor() {
            #[cfg(not(windows))]
            let resume = reader.suspend()?;
            #[cfg(unix)]
            let _interrupt = crate::close::EditorSignals::new()?;
            restore.leave();
            let result = launch.run_terminal();
            restore.begin()?;
            if !ui.mouse {
                execute!(stdout(), DisableMouseCapture)?;
            }
            #[cfg(windows)]
            reader.configure(ui.mouse);
            term.clear()?;
            #[cfg(not(windows))]
            drop(resume);
            ui.editor_returned(result);
            redraw = true;
            continue;
        }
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
        let next = match reader.events.recv_timeout(wait) {
            Ok(result) => Some(result?),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => return Err(io::Error::other(ui.language().text("usage.closed"))),
        };
        if let Some(e) = next {
            if matches!(e, event::Event::Resize(..)) {
                // draw 自动调整缓冲区。clear 会同步查询光标，和 Unix 读取线程争用输入。
                #[cfg(windows)]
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
    let err = with_restore(|_| {
        assert_ne!(modes(), before);
        Err(io::Error::other("injected error"))
    });
    assert!(err.is_err());
    assert_eq!(modes(), before);
    let old = take_hook();
    set_hook(Box::new(|_| {}));
    let mut reached = false;
    let err = catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_restore(|_| {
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

#[cfg(all(test, unix))]
#[test]
#[ignore = "run via scripts/restore_linux.py in an isolated Linux PTY"]
fn console_scope_restores_on_panic_and_error() {
    use std::panic::{catch_unwind, set_hook, take_hook};
    let raw = || terminal::is_raw_mode_enabled().unwrap();
    assert!(!raw());
    let err = with_restore(|_| {
        assert!(raw());
        Err(io::Error::other("injected error"))
    });
    assert!(err.is_err());
    assert!(!raw());
    let old = take_hook();
    set_hook(Box::new(|_| {}));
    let mut reached = false;
    let err = catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_restore(|_| {
            reached = raw();
            panic!("injected panic");
        })
    }));
    set_hook(old);
    assert!(reached && err.is_err());
    assert!(!raw());
    eprintln!("Taba RESTORE PASS unix");
}
