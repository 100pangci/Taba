use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};
use taba_classic::{Role, Scene, Ui};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn style(role: Role) -> Style {
    use Color::*;
    use Role::*;
    let (fg, bg) = match role {
        Top | Title => (White, Blue),
        Bar | Menu | Button | Head | Divider => (Black, Gray),
        Base | Row | Folder => (White, Rgb(13, 32, 70)),
        Muted | Text | Popup => (Black, White),
        Marked => (Yellow, Rgb(21, 65, 105)),
        Cursor | Active => (Black, Cyan),
        Selected => (Black, Yellow),
        Tool(_) => (White, Rgb(24, 69, 120)),
        ToolOff(_) | Off => (DarkGray, Gray),
        Primary => (White, Blue),
        Warn | Error => (White, Red),
        Input => (Black, White),
        Editing => (Black, LightCyan),
        Status => (Black, Gray),
        Hint | Progress => (White, Rgb(21, 82, 107)),
        Scroll => (DarkGray, Gray),
        Thumb => (White, Blue),
        Shade => (White, Black),
    };
    let mut s = Style::default().fg(fg).bg(bg);
    if role == Folder {
        s = s.fg(LightCyan)
    }
    if matches!(
        role,
        Active | Selected | Title | Top | Primary | Folder | Tool(_)
    ) {
        s = s.add_modifier(Modifier::BOLD)
    }
    s
}
pub fn crop(s: &str, max: usize, end: bool) -> String {
    if s.width() <= max {
        return s.into();
    }
    if max == 0 {
        return String::new();
    }
    let mut n = 1;
    let mut v = String::new();
    if end {
        let mut start = s.len();
        for (i, g) in s.grapheme_indices(true).rev() {
            n += g.width();
            if n > max {
                break;
            }
            start = i;
        }
        v.push('…');
        v.push_str(&s[start..]);
    } else {
        for g in s.graphemes(true) {
            n += g.width();
            if n > max {
                break;
            }
            v.push_str(g)
        }
        v.push('…');
    }
    v
}
pub fn draw(f: &mut Frame, scene: &Scene, ui: &mut Ui) {
    let bounds = f.area();
    let mut cursor = None;
    for tile in &scene.tiles {
        let a = tile.area;
        if a.x < 0 || a.y < 0 {
            continue;
        }
        let rect = Rect::new(a.x as u16, a.y as u16, a.w as u16, a.h as u16).intersection(bounds);
        if rect.is_empty() {
            continue;
        }
        let style = style(tile.role);
        let buf = f.buffer_mut();
        for y in rect.top()..rect.bottom() {
            for x in rect.left()..rect.right() {
                buf[(x, y)].reset();
                buf[(x, y)].set_style(style);
            }
        }
        let w = rect.width as usize;
        let mut value = crop(&tile.text, w, matches!(tile.role, Role::Input | Role::Top));
        let mut select = None;
        if tile.role == Role::Editing {
            let show = ui.dialogs.last().is_some_and(|d| d.show);
            if let Some(ed) = ui.editor() {
                let pos = ed.cell_at(ed.caret, show);
                let offset = ed.first_cell(w, show);
                let mut first = 0;
                let mut start = 0;
                for g in tile.text.graphemes(true) {
                    if first >= offset {
                        break;
                    }
                    first += g.width();
                    start += g.len();
                }
                value = crop(&tile.text[start..], w, false);
                cursor = Some(Position::new(
                    rect.x + pos.saturating_sub(first) as u16,
                    rect.y,
                ));
                let r = ed.selection();
                select = Some((
                    ed.cell_at(r.start, show).saturating_sub(first),
                    ed.cell_at(r.end, show).saturating_sub(first),
                ));
            }
        }
        let x = rect.x
            + if tile.center {
                (w.saturating_sub(value.width()) / 2) as u16
            } else {
                0
            };
        buf.set_stringn(x, rect.y, &value, w, style);
        if let Some((start, end)) = select {
            for i in start..end.min(w) {
                buf[(rect.x + i as u16, rect.y)]
                    .set_style(Style::default().bg(Color::Blue).fg(Color::White));
            }
        }
    }
    if let Some(pos) = cursor {
        f.set_cursor_position(pos)
    }
}

#[test]
fn truncate_on_clusters_in_both_directions() {
    for n in 0..=20 {
        for end in [true, false] {
            let s = crop("中e\u{301}👩‍💻文名前景かな", n, end);
            assert!(s.width() <= n);
            assert_eq!(s.contains('e'), s.contains('\u{301}'));
            assert_eq!(s.contains('👩'), s.contains('💻'));
            assert_eq!(s.contains('\u{200D}'), s.contains('💻'));
        }
    }
}
