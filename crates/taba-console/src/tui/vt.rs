//! Preserve bracketed paste and surrogate pairs on Windows. The ordinary console
//! event translator removes CSI 200~/201~ before Crossterm can see them.
use crossterm::event::{
    Event, KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as M, MouseButton as B, MouseEvent,
    MouseEventKind as Mouse,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
#[derive(Default)]
pub struct Parser {
    pending: String,
    esc: Option<Instant>,
    paste: Option<Zeroizing<String>>,
    surrogate: Option<u16>,
    discard_paste: bool,
    pub events: VecDeque<Event>,
}
fn key(code: K, m: M) -> Event {
    Event::Key(KeyEvent::new(code, m))
}
fn mods(n: u16) -> M {
    let bits = n.saturating_sub(1);
    let mut flags = M::empty();
    if bits & 1 != 0 {
        flags |= M::SHIFT
    }
    if bits & 2 != 0 {
        flags |= M::ALT
    }
    if bits & 4 != 0 {
        flags |= M::CONTROL
    }
    flags
}
fn parse_mouse(seq: &str) -> Option<Event> {
    let mut args = seq[1..seq.len() - 1]
        .split(';')
        .map(|s| s.parse::<u16>().ok());
    let flags = args.next()??;
    let column = args.next()??.checked_sub(1)?;
    let row = args.next()??.checked_sub(1)?;
    let button = match flags & 3 {
        0 => B::Left,
        1 => B::Middle,
        _ => B::Right,
    };
    let kind = if flags & 64 != 0 {
        match flags & 3 {
            0 => Mouse::ScrollUp,
            1 => Mouse::ScrollDown,
            2 => Mouse::ScrollLeft,
            _ => Mouse::ScrollRight,
        }
    } else if flags & 32 != 0 {
        if flags & 3 == 3 {
            Mouse::Moved
        } else {
            Mouse::Drag(button)
        }
    } else if seq.ends_with('m') {
        Mouse::Up(button)
    } else {
        Mouse::Down(button)
    };
    Some(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: mods(1 + ((flags >> 2) & 7)),
    }))
}
fn sequence(seq: &str) -> Option<Event> {
    if seq.starts_with('<') && seq.ends_with(['M', 'm']) {
        return parse_mouse(seq);
    }
    let end = seq.chars().last()?;
    let mut args = seq[..seq.len() - end.len_utf8()].split(';');
    let n = args.next()?.parse::<u16>().unwrap_or(1);
    let mut flags = mods(args.next().and_then(|v| v.parse().ok()).unwrap_or(1));
    let code = match end {
        'A' => K::Up,
        'B' => K::Down,
        'C' => K::Right,
        'D' => K::Left,
        'H' => K::Home,
        'F' => K::End,
        'P' => K::F(1),
        'Q' => K::F(2),
        'R' => K::F(3),
        'S' => K::F(4),
        'I' => return Some(Event::FocusGained),
        'O' => return Some(Event::FocusLost),
        'Z' => {
            flags |= M::SHIFT;
            K::BackTab
        }
        '~' => match n {
            1 | 7 => K::Home,
            2 => K::Insert,
            3 => K::Delete,
            4 | 8 => K::End,
            5 => K::PageUp,
            6 => K::PageDown,
            11..=15 => K::F(n as u8 - 10),
            17..=21 => K::F(n as u8 - 11),
            23 | 24 => K::F(n as u8 - 12),
            _ => return None,
        },
        _ => return None,
    };
    Some(key(code, flags))
}
#[test]
fn idle_parser_does_not_emit_escape() {
    let mut parser = Parser::default();
    parser.flush_escape();
    assert!(!parser.waiting());
    assert!(parser.events.is_empty());
}
impl Parser {
    pub fn flush_escape(&mut self) {
        if self
            .esc
            .is_some_and(|v| v.elapsed() >= Duration::from_millis(45))
        {
            if self.pending == "\x1b" {
                self.events.push_back(key(K::Esc, M::empty()))
            }
            self.pending.clear();
            self.esc = None;
        }
    }
    pub fn waiting(&self) -> bool {
        self.esc.is_some()
    }
    pub fn unit(&mut self, u: u16, repeat: bool) {
        if (0xd800..=0xdbff).contains(&u) {
            self.surrogate = Some(u);
            return;
        }
        let ch = if let Some(first) = self.surrogate.take() {
            if (0xdc00..=0xdfff).contains(&u) {
                char::from_u32(
                    0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(u) - 0xdc00),
                )
                .unwrap_or('�')
            } else {
                char::from_u32(u.into()).unwrap_or('�')
            }
        } else {
            char::from_u32(u.into()).unwrap_or('�')
        };
        let n = self.events.len();
        self.push(ch);
        if repeat
            && self.events.len() > n
            && let Some(Event::Key(event)) = self.events.back_mut()
        {
            event.kind = KeyEventKind::Repeat
        }
    }
    fn push(&mut self, ch: char) {
        if let Some(text) = self.paste.as_mut() {
            const END: &str = "\x1b[201~";
            // Parse the terminator separately: even if it straddles the size limit,
            // pasted controls must never become commands or swallow the next keystroke.
            if ch == END.as_bytes()[self.pending.len()] as char {
                self.pending.push(ch);
                if self.pending == END {
                    let mut text = self.paste.take().unwrap();
                    if !self.discard_paste {
                        self.events
                            .push_back(Event::Paste(std::mem::take(&mut text)))
                    }
                    self.discard_paste = false;
                    self.pending.clear();
                }
            } else {
                if text.len() + self.pending.len() + ch.len_utf8() > 131072 {
                    self.discard_paste = true;
                }
                if !self.discard_paste {
                    text.push_str(&self.pending);
                }
                self.pending.clear();
                if ch == '\x1b' {
                    self.pending.push(ch)
                } else if !self.discard_paste {
                    text.push(ch)
                }
            }
            return;
        }
        if self.pending.starts_with("\x1b[") || self.pending.starts_with("\x1bO") {
            if !ch.is_ascii() || self.pending.len() > 72 {
                self.pending.clear();
                self.esc = None;
                return;
            }
            self.pending.push(ch);
            if ('@'..='~').contains(&ch) {
                let seq = &self.pending[2..];
                if seq == "200~" {
                    self.paste = Some(Zeroizing::new(String::new()))
                } else if let Some(e) = sequence(seq) {
                    self.events.push_back(e)
                }
                self.pending.clear();
                self.esc = None;
            }
            return;
        }
        let alt = !self.pending.is_empty();
        if ch == '\x1b' {
            if alt {
                self.events.push_back(key(K::Esc, M::empty()))
            }
            self.pending.clear();
            self.pending.push(ch);
            self.esc = Some(Instant::now());
            return;
        }
        if alt && matches!(ch, '[' | 'O') {
            self.pending.push(ch);
            return;
        }
        self.esc = None;
        self.pending.clear();
        let mut flags = if alt { M::ALT } else { M::empty() };
        let k = match ch {
            '\r' | '\n' => K::Enter,
            '\t' => K::Tab,
            '\x08' | '\x7f' => K::Backspace,
            '\x01'..='\x1a' => {
                flags |= M::CONTROL;
                K::Char((b'a' + ch as u8 - 1) as char)
            }
            _ if !ch.is_control() => K::Char(ch),
            _ => return,
        };
        self.events.push_back(key(k, flags))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn parse(s: &str) -> Vec<Event> {
        let mut p = Parser::default();
        for u in s.encode_utf16() {
            p.unit(u, false)
        }
        p.events.into()
    }
    #[test]
    fn boundaries() {
        assert_eq!(
            parse("\x1b[200~m q\r\n👩‍💻\x1b[3~\x1b[201~"),
            [Event::Paste("m q\r\n👩‍💻\x1b[3~".into())]
        );
        assert_eq!(
            parse("\x1b[17~\x1b[1;2A\x1be\x06"),
            [
                key(K::F(6), M::empty()),
                key(K::Up, M::SHIFT),
                key(K::Char('e'), M::ALT),
                key(K::Char('f'), M::CONTROL)
            ]
        )
    }
    #[test]
    fn paste_limit_does_not_split_an_escape() {
        for n in [131068, 131072, 131078] {
            let body = "a".repeat(n);
            let events = parse(&format!("\x1b[200~{body}\x1b[201~\x1b[B"));
            assert_eq!(events.last(), Some(&key(K::Down, M::empty())));
            assert_eq!(events.len(), if n <= 131072 { 2 } else { 1 });
        }
        assert_eq!(
            parse("\x1b[200~\x1b\x1b[201~"),
            [Event::Paste("\x1b".to_string())]
        );
    }
    #[test]
    fn sgr() {
        let e = parse("\x1b[<2;80;24M\x1b[<2;80;24m");
        assert!(matches!(
            e[0],
            Event::Mouse(MouseEvent {
                kind: Mouse::Down(B::Right),
                column: 79,
                row: 23,
                ..
            })
        ));
        assert!(matches!(
            e[1],
            Event::Mouse(MouseEvent {
                kind: Mouse::Up(B::Right),
                column: 79,
                row: 23,
                ..
            })
        ));
    }
}
