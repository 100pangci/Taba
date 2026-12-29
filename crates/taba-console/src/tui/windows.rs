use super::vt::Parser;
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::{io, time::Duration};
use windows_sys::Win32::{
    Foundation::{WAIT_FAILED, WAIT_TIMEOUT},
    System::{Console::*, Threading::WaitForSingleObject},
};
pub struct Reader {
    vt: bool,
    decoder: Parser,
    buttons: u32,
}
/// Some console hosts supply native input records alongside VT keyboard events.
fn native_mouse(decoder: &mut Parser, buttons: &mut u32, m: MOUSE_EVENT_RECORD) {
    let COORD { X: x, Y: y } = m.dwMousePosition;
    let flags = m.dwControlKeyState;
    let mut modifiers = KeyModifiers::empty();
    if flags & SHIFT_PRESSED != 0 {
        modifiers |= KeyModifiers::SHIFT
    }
    if flags & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0 {
        modifiers |= KeyModifiers::ALT
    }
    if flags & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 {
        modifiers |= KeyModifiers::CONTROL
    }
    let mut emit = |kind| {
        decoder.events.push_back(Event::Mouse(MouseEvent {
            kind,
            column: x.max(0) as u16,
            row: y.max(0) as u16,
            modifiers,
        }))
    };
    use MouseEventKind::*;
    let state = m.dwButtonState;
    let positive = (state as i32) > 0;
    match m.dwEventFlags {
        MOUSE_WHEELED => emit(if positive { ScrollUp } else { ScrollDown }),
        MOUSE_HWHEELED => emit(if positive { ScrollRight } else { ScrollLeft }),
        MOUSE_MOVED => emit(if state & FROM_LEFT_1ST_BUTTON_PRESSED != 0 {
            Drag(MouseButton::Left)
        } else if state & RIGHTMOST_BUTTON_PRESSED != 0 {
            Drag(MouseButton::Right)
        } else {
            Moved
        }),
        0 | DOUBLE_CLICK => {
            for (bit, button) in [
                (FROM_LEFT_1ST_BUTTON_PRESSED, MouseButton::Left),
                (RIGHTMOST_BUTTON_PRESSED, MouseButton::Right),
            ] {
                if (*buttons ^ state) & bit != 0 {
                    emit(if state & bit != 0 {
                        Down(button)
                    } else {
                        Up(button)
                    })
                }
            }
            *buttons = state;
        }
        _ => (),
    }
}
impl Reader {
    pub fn new() -> Self {
        let mut v = Self {
            vt: false,
            decoder: Parser::default(),
            buttons: 0,
        };
        v.configure(true);
        v
    }
    pub fn configure(&mut self, capture: bool) {
        // Console mode changes are scoped to Restore. Do not touch code pages or terminal settings.
        self.buttons = 0;
        self.vt = unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(h, &mut mode) == 0 {
                return;
            }
            mode |= ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS;
            mode &= !(ENABLE_QUICK_EDIT_MODE
                | ENABLE_ECHO_INPUT
                | ENABLE_LINE_INPUT
                | ENABLE_PROCESSED_INPUT);
            if capture {
                mode |= ENABLE_MOUSE_INPUT;
            } else {
                mode &= !ENABLE_MOUSE_INPUT;
            }
            SetConsoleMode(h, mode) != 0
        }
    }
    pub fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        if !self.vt {
            return super::native_event(wait);
        }
        self.decoder.flush_escape();
        if let Some(event) = self.decoder.events.pop_front() {
            return Ok(Some(event));
        }
        let delay = if self.decoder.waiting() {
            10
        } else {
            wait.as_millis() as u32
        };
        let mut rows = [INPUT_RECORD::default(); 256];
        let mut count = 0;
        // SAFETY: a single reader owns the console input queue for this TUI session.
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            match WaitForSingleObject(h, delay) {
                WAIT_TIMEOUT => return Ok(None),
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => (),
            }
            if ReadConsoleInputW(h, rows.as_mut_ptr(), rows.len() as u32, &mut count) == 0 {
                return Err(io::Error::last_os_error());
            }
            if count == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    crate::cli::help_text("usage.disconnected"),
                ));
            }
            for r in &rows[..count as usize] {
                match r.EventType as u32 {
                    KEY_EVENT => {
                        let k = r.Event.KeyEvent;
                        if k.bKeyDown == 0 {
                            continue;
                        }
                        let u = k.uChar.UnicodeChar;
                        if u == 0 && k.wVirtualKeyCode == 0x5d {
                            self.decoder.events.push_back(Event::Key(KeyEvent::new(
                                KeyCode::Menu,
                                KeyModifiers::empty(),
                            )));
                        } else {
                            for i in 0..k.wRepeatCount.clamp(1, 128) {
                                self.decoder.unit(u, i > 0)
                            }
                        }
                    }
                    MOUSE_EVENT => {
                        native_mouse(&mut self.decoder, &mut self.buttons, r.Event.MouseEvent)
                    }
                    WINDOW_BUFFER_SIZE_EVENT => {
                        let size = r.Event.WindowBufferSizeEvent.dwSize;
                        self.decoder
                            .events
                            .push_back(Event::Resize(size.X.max(1) as u16, size.Y.max(1) as u16));
                    }
                    FOCUS_EVENT => {
                        self.buttons = 0;
                        self.decoder
                            .events
                            .push_back(if r.Event.FocusEvent.bSetFocus != 0 {
                                Event::FocusGained
                            } else {
                                Event::FocusLost
                            })
                    }
                    _ => (),
                }
            }
        }
        Ok(self.decoder.events.pop_front())
    }
}

#[test]
fn console_record_down_drag_release_and_wheel() {
    use MouseEventKind::*;
    let mut d = Parser::default();
    let mut buttons = 0;
    let mut post = |flags, state| {
        native_mouse(
            &mut d,
            &mut buttons,
            MOUSE_EVENT_RECORD {
                dwMousePosition: COORD { X: 70, Y: 5 },
                dwControlKeyState: SHIFT_PRESSED | LEFT_CTRL_PRESSED,
                dwEventFlags: flags,
                dwButtonState: state,
            },
        )
    };
    post(0, 2);
    post(MOUSE_MOVED, 2);
    post(0, 0);
    post(DOUBLE_CLICK, 1);
    post(0, 0);
    post(MOUSE_WHEELED, (-120i32 << 16) as u32);
    post(MOUSE_HWHEELED, 120 << 16);
    let actual = d
        .events
        .into_iter()
        .map(|e| {
            let Event::Mouse(m) = e else { panic!() };
            assert_eq!((m.column, m.row), (70, 5));
            assert_eq!(m.modifiers, KeyModifiers::SHIFT | KeyModifiers::CONTROL);
            m.kind
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            Down(MouseButton::Right),
            Drag(MouseButton::Right),
            Up(MouseButton::Right),
            Down(MouseButton::Left),
            Up(MouseButton::Left),
            ScrollDown,
            ScrollRight
        ]
    );
}
