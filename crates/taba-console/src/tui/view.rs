use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};
use taba_classic::{Role, Scene, Ui};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    None,
    Ansi,
    Indexed,
    True,
}
fn xterm_channel(index: u8) -> u8 {
    [0, 95, 135, 175, 215, 255][index as usize]
}
impl Depth {
    fn detect() -> Self {
        let term = std::env::var("TERM").unwrap_or_default();
        let color = std::env::var("COLORTERM").unwrap_or_default();
        if std::env::var_os("NO_COLOR").is_some() || term == "dumb" {
            Self::None
        } else if matches!(color.as_str(), "truecolor" | "24bit") || term.contains("direct") {
            Self::True
        } else if term.contains("256color") {
            Self::Indexed
        } else {
            Self::Ansi
        }
    }
    fn color(self, v: u32) -> Color {
        let [_, r, g, b] = v.to_be_bytes();
        if self == Self::True {
            return Color::Rgb(r, g, b);
        }
        // The xterm cube starts at 0, 95, not 0, 51. Its separate grey
        // ramp is especially important for dim panels in dark themes.
        let level = |c: u8| match c {
            0..=47 => 0_u8,
            48..=114 => 1,
            115..=154 => 2,
            155..=194 => 3,
            195..=234 => 4,
            _ => 5,
        };
        let [x, y, z] = [r, g, b].map(level);
        let sum = u16::from(r) + u16::from(g) + u16::from(b);
        let gray = (sum.saturating_sub(9) / 30).min(23) as u8;
        let distance = |candidate: [u8; 3]| {
            [r, g, b]
                .into_iter()
                .zip(candidate)
                .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
                .sum::<u32>()
        };
        if distance([8 + 10 * gray; 3]) < distance([x, y, z].map(xterm_channel)) {
            Color::Indexed(232 + gray)
        } else {
            Color::Indexed(16 + 36 * x + 6 * y + z)
        }
    }
    fn style(self, role: Role, theme: taba_classic::ThemeChoice) -> Style {
        use Role::*;
        use taba_classic::ThemeChoice;
        let mut s = Style::default();
        if self == Self::None {
            if matches!(
                role,
                Active | Selected | Cursor | Editing | Title | Top | Thumb
            ) {
                s = s.add_modifier(Modifier::REVERSED);
            }
            if matches!(role, Marked | Error | Warn | Editing | Head) {
                s = s.add_modifier(Modifier::UNDERLINED);
            }
            if matches!(role, Off | ToolOff(_) | Muted) {
                s = s.add_modifier(Modifier::DIM);
            }
        } else if self == Self::Ansi || theme == ThemeChoice::System {
            let dark = theme.dark(true);
            let (fg, bg) = if dark {
                (Color::White, Color::Black)
            } else {
                (Color::Black, Color::White)
            };
            let pair = match role {
                Active | Selected | Cursor | Editing => (
                    Color::Black,
                    if role == Selected {
                        Color::Yellow
                    } else {
                        Color::Cyan
                    },
                ),
                Title | Top | Primary | Thumb => (Color::White, Color::Blue),
                Warn | Error => (Color::White, Color::Red),
                Marked => (Color::Yellow, Color::Blue),
                Bar | Head | Menu | Tool(_) | Button | Divider | Status | Scroll => {
                    (Color::Black, Color::Gray)
                }
                Off | ToolOff(_) | Muted => (Color::DarkGray, Color::Gray),
                Progress => (Color::Black, Color::Green),
                Folder if theme != ThemeChoice::System => {
                    (if dark { Color::LightCyan } else { Color::Blue }, bg)
                }
                _ if theme == ThemeChoice::System => (Color::Reset, Color::Reset),
                _ => (fg, bg),
            };
            s = s.fg(pair.0).bg(pair.1);
        } else {
            let (fg, bg) = theme.palette(true).colors(role);
            s = s.fg(self.color(fg)).bg(self.color(bg));
        }
        if matches!(
            role,
            Active | Selected | Title | Top | Primary | Folder | Tool(_) | Warn | Error
        ) {
            s = s.add_modifier(Modifier::BOLD)
        }
        s
    }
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
    let depth = Depth::detect();
    let theme = ui.theme();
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
        let style = depth.style(tile.role, theme);
        let buf = f.buffer_mut();
        for y in rect.top()..rect.bottom() {
            for x in rect.left()..rect.right() {
                buf[(x, y)].reset();
                buf[(x, y)].set_style(style);
            }
        }
        let w = rect.width as usize;
        let mut value = if matches!(tile.target, taba_classic::Target::MenuItem(_)) {
            let (label, hint) = tile.text.rsplit_once("  ").unwrap_or((&tile.text, ""));
            if matches!(ui.menu, Some(taba_classic::Menu::Main(_))) || tile.role == Role::Off {
                let label = crop(label, w.saturating_sub(3).min(25), false);
                let hint = crop(hint, w.saturating_sub(label.width() + 2), false);
                let pad = w.saturating_sub(label.width() + hint.width() + 1);
                format!("{label}{}{hint}", " ".repeat(pad))
            } else {
                crop(label, w, false)
            }
        } else {
            crop(&tile.text, w, matches!(tile.role, Role::Input | Role::Top))
        };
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
                buf[(rect.x + i as u16, rect.y)].set_style(
                    depth
                        .style(Role::Selected, theme)
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
        }
    }
    // A wide grapheme's continuation cell must differ from a normal space.
    // Otherwise a Reset background can suppress the clearing write on the
    // next frame and leave a stale half-cell in SSH terminal emulators.
    let buf = f.buffer_mut();
    for y in bounds.top()..bounds.bottom() {
        let mut x = bounds.left();
        while x < bounds.right() {
            let width = buf[(x, y)].symbol().width().max(1) as u16;
            for tail in x + 1..(x + width).min(bounds.right()) {
                buf[(tail, y)].set_diff_option(ratatui::buffer::CellDiffOption::Skip);
            }
            x += width;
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

#[test]
fn xterm_colors_preserve_readable_contrast() {
    use taba_classic::{Role::*, ThemeChoice};
    fn luminance(c: Color) -> f64 {
        let Color::Indexed(n) = c else {
            panic!("indexed terminal expected")
        };
        let channels = if n >= 232 {
            [8 + 10 * (n - 232); 3]
        } else {
            let i = n - 16;
            [i / 36, i / 6 % 6, i % 6].map(xterm_channel)
        };
        let [r, g, b] = channels.map(|c| {
            let s = f64::from(c) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    }
    for theme in [ThemeChoice::Dark, ThemeChoice::Light] {
        for role in [
            Row, Menu, Head, Title, Input, Cursor, Marked, Active, Selected, Folder, Progress, Off,
            Muted, Error, Warn,
        ] {
            let style = Depth::Indexed.style(role, theme);
            let a = luminance(style.fg.unwrap());
            let b = luminance(style.bg.unwrap());
            assert!(a.max(b) / a.min(b) >= 4.5, "{theme:?} {role:?}: {style:?}");
        }
    }
}
