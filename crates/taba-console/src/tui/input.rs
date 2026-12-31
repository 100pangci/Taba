use crossterm::event::{
    Event, KeyCode as K, KeyEventKind, KeyModifiers as Mod, MouseButton, MouseEventKind as M,
};
use taba_classic::{Mods, Pointer, Scene, Ui};
pub fn handle(ui: &mut Ui, scene: &Scene, e: Event) {
    if matches!(e, Event::FocusLost) {
        ui.focus_lost();
        return;
    }
    if matches!(e, Event::Resize(..) | Event::FocusGained) {
        ui.invalidate_input();
        return;
    }
    if scene.small {
        if let Event::Key(k) = e
            && k.code == K::Char('c')
            && k.modifiers.contains(Mod::CONTROL)
        {
            ui.key("ctrl-c", false)
        }
        return;
    }
    match e {
        Event::Mouse(m) if ui.mouse => {
            let event = match m.kind {
                M::Down(MouseButton::Left) => Pointer::Left,
                M::Up(MouseButton::Left) => Pointer::Up,
                M::Down(MouseButton::Right) => Pointer::Right,
                M::Up(MouseButton::Right) => Pointer::RightUp,
                M::Moved | M::Drag(_) => Pointer::Move,
                M::ScrollUp => Pointer::Wheel(-3),
                M::ScrollDown => Pointer::Wheel(3),
                M::ScrollLeft => Pointer::Pan(-4),
                M::ScrollRight => Pointer::Pan(4),
                _ => return,
            };
            ui.pointer(
                scene,
                m.column as i32,
                m.row as i32,
                event,
                Mods {
                    ctrl: m.modifiers.contains(Mod::CONTROL),
                    shift: m.modifiers.contains(Mod::SHIFT),
                },
            );
        }
        Event::Paste(s) => {
            let s = zeroize::Zeroizing::new(s);
            if let Some(ed) = ui.editor() {
                ed.insert(&s);
                ui.changed()
            }
        }
        Event::Key(k) if k.kind != KeyEventKind::Release => {
            let c = k.modifiers.contains(Mod::CONTROL);
            let a = k.modifiers.contains(Mod::ALT);
            let shift = k.modifiers.contains(Mod::SHIFT);
            if !c
                && !a
                && let K::Char(ch) = k.code
                && let Some(ed) = ui.editor()
            {
                if !ch.is_control() {
                    ed.insert(&ch.to_string());
                    ui.changed()
                }
                return;
            }
            let name = match k.code {
                K::Char(' ') => "space".into(),
                K::Char(ch) => ch.to_ascii_lowercase().to_string(),
                K::Left => "left".into(),
                K::Right => "right".into(),
                K::Up => "up".into(),
                K::Down => "down".into(),
                K::Esc => "escape".into(),
                K::Enter => "enter".into(),
                K::Home => "home".into(),
                K::End => "end".into(),
                K::F(n) => format!("f{n}"),
                K::PageUp => "pageup".into(),
                K::PageDown => "pagedown".into(),
                K::Backspace => "backspace".into(),
                K::Delete => "delete".into(),
                K::Tab | K::BackTab => "tab".into(),
                K::Menu => "menu".into(),
                _ => return,
            };
            let prefix = if c && (shift || k.code == K::BackTab) {
                "ctrl-shift-"
            } else if c {
                "ctrl-"
            } else if a {
                "alt-"
            } else if shift || k.code == K::BackTab {
                "shift-"
            } else {
                ""
            };
            ui.key(&format!("{prefix}{name}"), k.kind == KeyEventKind::Repeat);
        }
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    use taba_classic::{Cmd, Focus, Preferences};
    #[test]
    fn release_and_repeated_actions_do_not_submit_or_duplicate() {
        let path = std::path::Path::new("../../qa");
        std::fs::create_dir_all(path).unwrap();
        let mut app = Ui::new(path, true, Preferences::default());
        app.execute(Cmd::Address);
        let scene = Scene::build(&mut app, 80, 24);
        handle(&mut app, &scene, Event::Paste("m q\r\n中文\x1b[3~".into()));
        assert_eq!(app.address.text.as_str(), "m q中文[3~");
        assert_eq!(app.focus, Focus::Address);
        assert!(!app.exit && app.menu.is_none());
        app.key("escape", false);
        let key = |code, kind| Event::Key(KeyEvent::new_with_kind(code, Mod::empty(), kind));
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            handle(&mut app, &scene, key(K::Char('q'), kind));
            handle(&mut app, &scene, key(K::F(3), kind));
            assert!(!app.exit && app.dialogs.is_empty());
        }
        handle(&mut app, &scene, key(K::F(3), KeyEventKind::Press));
        let scene = Scene::build(&mut app, 80, 24);
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            handle(&mut app, &scene, key(K::Enter, kind));
            handle(&mut app, &scene, key(K::Esc, kind));
            assert_eq!(app.dialogs.len(), 1);
            assert!(app.dialogs[0].error.is_empty());
        }
        handle(&mut app, &scene, key(K::Esc, KeyEventKind::Press));
        assert!(app.dialogs.is_empty());
    }
}
