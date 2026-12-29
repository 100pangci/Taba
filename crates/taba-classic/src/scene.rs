use crate::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// A history row is one hit target. Preserve the tail of long paths for
// disambiguation. Selection always reads the original, unabridged address.
fn history_label(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_owned();
    }
    let mut budget = max.saturating_sub(1);
    let mut offset = s.len();
    for (i, g) in s.grapheme_indices(true).rev() {
        let Some(left) = budget.checked_sub(g.width()) else {
            break;
        };
        budget = left;
        offset = i;
    }
    format!("…{}", &s[offset..])
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Base,
    Bar,
    Top,
    Menu,
    Tool(Cmd),
    ToolOff(Cmd),
    Button,
    Primary,
    Warn,
    Off,
    Input,
    Editing,
    Head,
    Divider,
    Row,
    Selected,
    Cursor,
    Marked,
    Folder,
    Muted,
    Status,
    Hint,
    Active,
    Popup,
    Shade,
    Title,
    Text,
    Error,
    Scroll,
    Thumb,
    Progress,
}
#[derive(Default, Clone, Copy, Debug)]
pub enum Decoration {
    #[default]
    None,
    Mark {
        selected: bool,
        partial: bool,
        here: bool,
        anchor: bool,
    },
    File(Glyph),
    Choice,
    Check(bool),
    Tool(Cmd, bool),
    MenuEntry(Cmd),
    Number,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Up,
    Folder,
    File,
    Archive,
    Locked,
}
#[derive(Clone, Debug)]
pub struct Tile {
    pub decoration: Decoration,
    pub area: Rect,
    pub text: String,
    pub role: Role,
    pub target: Target,
    pub center: bool,
}
pub struct Scene {
    pub w: i32,
    pub h: i32,
    pub unit: i32,
    pub row: i32,
    pub list: Rect,
    pub modal: Rect,
    pub modal_content: Rect,
    pub tiles: Vec<Tile>,
    pub terminal: bool,
    pub small: bool,
}
impl Scene {
    pub fn hit(&self, x: i32, y: i32) -> Target {
        self.tiles
            .iter()
            .rev()
            .find(|v| v.area.contains(x, y) && v.target != Target::None)
            .map(|v| v.target.clone())
            .unwrap_or(Target::None)
    }
    /// Use wide intermediates. A maximized window times two million rows
    /// may exceed i32 even though every resulting coordinate fits on screen.
    pub(crate) fn scroll_bar(&self, count: usize, page: usize, top: usize) -> (i32, i32, i32) {
        let track = (self.list.h - 2 * self.row).max(1);
        let thumb = ((track as i64 * page.min(count) as i64 / count.max(1) as i64) as i32)
            .clamp(self.row.min(track), track);
        let last = count.saturating_sub(page);
        let offset = (i64::from(track - thumb) * top.min(last) as i64 / last.max(1) as i64) as i32;
        (track, thumb, offset)
    }
    pub fn scroll_to(&self, y: i32, count: usize, page: usize) -> usize {
        let (track, thumb, _) = self.scroll_bar(count, page, 0);
        let offset = (y - self.list.y - self.row - thumb / 2).clamp(0, track - thumb);
        count.saturating_sub(page) * offset as usize / (track - thumb).max(1) as usize
    }
    #[allow(clippy::too_many_arguments)]
    fn put(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        role: Role,
        text: impl Into<String>,
        target: Target,
        center: bool,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.tiles.push(Tile {
            decoration: Decoration::None,
            area: Rect { x, y, w, h },
            role,
            text: safe_text(&text.into()),
            target,
            center,
        })
    }
    fn decorate(&mut self, d: Decoration) {
        if !self.terminal
            && let Some(last) = self.tiles.last_mut()
        {
            last.decoration = d
        }
    }
    pub fn build(ui: &mut Ui, w: i32, h: i32) -> Self {
        ui.menu_changed();
        let t = ui.terminal;
        let lang = ui.language();
        if ui
            .events
            .surface
            .replace((w, h))
            .is_some_and(|size| size != (0, 0) && size != (w, h))
        {
            // Geometry changed, even if the next layout reuses the same row number.
            ui.capture = None;
            ui.last_click = None;
            ui.events.resizes += 1;
        }
        let mut s = Self {
            w,
            h,
            unit: if t { 1 } else { 8 },
            row: if t { 1 } else { 24 },
            list: Rect::default(),
            modal: Rect::default(),
            modal_content: Rect::default(),
            tiles: Vec::new(),
            terminal: t,
            small: t && (w < 80 || h < 24),
        };
        if s.small {
            s.put(
                0,
                0,
                w,
                h,
                Role::Top,
                lang.text("nav.small"),
                Target::None,
                true,
            );
            return s;
        }
        s.main(ui);
        if let Some(menu) = ui.menu {
            s.menu(ui, menu)
        }
        if !ui.dialogs.is_empty() {
            s.dialog(ui)
        }
        s
    }
    fn text_actions(&mut self, right: i32, y: i32, ed: &Editor, can_paste: bool, lang: Language) {
        let mut x = right;
        for (name, action, enabled) in [
            (lang.text("nav.paste"), Target::EditPaste, can_paste),
            (
                lang.text("nav.copy"),
                Target::EditCopy,
                !ed.secret && ed.caret != ed.anchor,
            ),
            (
                lang.text("compact.all"),
                Target::EditSelectAll,
                !ed.text.is_empty(),
            ),
        ] {
            if ed.secret && action == Target::EditCopy {
                continue;
            }
            x -= 7;
            let (label, role, hit) = if enabled {
                (format!("[{name}]"), Role::Button, action)
            } else {
                (format!("·{name}·"), Role::Off, Target::Popup)
            };
            self.put(x, y, 7, 1, role, label, hit, true);
        }
    }
    fn main(&mut self, ui: &mut Ui) {
        use Role::*;
        let (w, h, u, r, t) = (self.w, self.h, self.unit, self.row, self.terminal);
        let lang = ui.language();
        let b = &ui.browser;
        let a = b.archive().is_some();
        let mut y = 0;
        let bar = if t { 1 } else { 28 };
        let tool = if t { 1 } else { 70 };
        let addr = if t { 1 } else { 34 };
        self.put(0, 0, w, h, Base, "", Target::Background, false);
        if t {
            // The path is clipped from the left by the terminal. Keep the
            // product, package and internal directory in separate cells so
            // long names cannot push the title or the » boundary off-screen.
            let title = " Taba  │  ";
            let left = title.width() as i32;
            self.put(0, y, left, r, Top, title, Target::None, false);
            if a {
                let place = b.place();
                let name = place
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let width = (name.width() as i32).min((w - left) / 2).max(1);
                self.put(left, y, width, r, Top, name.as_ref(), Target::None, false);
                self.put(left + width, y, 3, r, Top, " » ", Target::None, false);
                self.put(
                    left + width + 3,
                    y,
                    w - left - width - 3,
                    r,
                    Top,
                    format!("\\{}", place.base.replace('/', "\\")),
                    Target::None,
                    false,
                );
            } else {
                self.put(left, y, w - left, r, Top, b.address(), Target::None, false);
            }
            y += r;
        }
        self.put(0, y, w, bar, Bar, "", Target::Background, false);
        let mut x = if t { 0 } else { 4 };
        for (i, label) in MENUS.iter().enumerate() {
            let hot = ui.menu == Some(crate::Menu::Main(i))
                || (ui.focus == Focus::Menu && ui.menu.is_none() && ui.active == i);
            let title = lang.text(label);
            let width = (title.width() as i32 + 2).max(7) * u;
            self.put(
                x,
                y,
                width,
                bar,
                if hot { Active } else { Menu },
                title,
                Target::Menu(i),
                true,
            );
            x += width;
        }
        self.put(
            w - 20 * u,
            y,
            10 * u,
            bar,
            Menu,
            lang.text("menu.action"),
            Target::Command(Cmd::Actions),
            true,
        );
        self.put(
            w - 10 * u,
            y,
            10 * u,
            bar,
            if ui.busy() || ui.nav.is_some() || ui.focus == Focus::Status {
                Active
            } else {
                Menu
            },
            if ui.busy() || ui.nav.is_some() {
                lang.text("nav.busy")
            } else if !t {
                lang.text("nav.task")
            } else {
                lang.text("nav.taskkey")
            },
            Target::Command(Cmd::Tasks),
            true,
        );
        y += bar;
        self.put(0, y, w, tool, Bar, "", Target::Background, false);
        x = if t { 0 } else { 5 };
        let toolw = if t { 10 } else { 76 };
        ui.visible_tools = 0;
        for (i, &cmd) in TOOLBAR.iter().enumerate() {
            if x + toolw + 8 * u > w {
                break;
            }
            let disabled = ui.reason(cmd).is_some();
            let hot = ui.focus == Focus::Tools && ui.active == i;
            let text = if t && disabled {
                format!("·{}·", cmd.localized(lang))
            } else if t {
                format!("[{}]", cmd.localized(lang))
            } else {
                cmd.localized(lang).into()
            };
            self.put(
                x,
                y,
                toolw,
                tool,
                if hot {
                    Active
                } else if disabled {
                    ToolOff(cmd)
                } else {
                    Tool(cmd)
                },
                text,
                Target::Command(cmd),
                true,
            );
            self.decorate(Decoration::Tool(cmd, disabled));
            ui.visible_tools += 1;
            x += toolw;
        }
        if t || ui.visible_tools < TOOLBAR.len() {
            self.put(
                w - 9 * u,
                y,
                9 * u,
                tool,
                if ui.focus == Focus::Tools && ui.active >= ui.visible_tools {
                    Active
                } else {
                    Button
                },
                lang.text("menu.more"),
                Target::More,
                true,
            );
        }
        y += tool;
        self.put(0, y, w, addr, Bar, "", Target::Background, false);
        let seg = if t { 4 } else { 34 };
        for (i, (label, cmd)) in [("←", Cmd::Back), ("→", Cmd::Next), ("↑", Cmd::Up)]
            .into_iter()
            .enumerate()
        {
            self.put(
                i as i32 * seg,
                y,
                seg,
                addr,
                if ui.reason(cmd).is_some() {
                    Off
                } else {
                    Button
                },
                label,
                Target::Command(cmd),
                true,
            );
        }
        x = seg * 3;
        let end = w - if t {
            if lang != Language::Chinese { 18 } else { 17 }
        } else {
            162
        };
        let edit_end = end - 5 * u;
        let clear_width = if t { 5 * u } else { 6 * u };
        self.put(
            edit_end,
            y,
            5 * u,
            addr,
            if ui.reason(Cmd::History).is_some() {
                Off
            } else {
                Button
            },
            lang.text(if t { "compact.history" } else { "nav.history" }),
            Target::Command(Cmd::History),
            true,
        );
        let editing = ui.focus == Focus::Address && ui.menu.is_none() && ui.dialogs.is_empty();
        self.put(
            x,
            y,
            edit_end - x - i32::from(t) - if editing { clear_width } else { 0 },
            addr,
            if editing { Editing } else { Input },
            if editing {
                ui.address.text.to_string()
            } else {
                b.address()
            },
            Target::Address,
            false,
        );
        if editing {
            self.put(
                edit_end - clear_width,
                y,
                clear_width,
                addr,
                Button,
                lang.text("nav.clear"),
                Target::ClearAddress,
                true,
            )
        }
        self.put(
            end,
            y,
            6 * u,
            addr,
            Button,
            lang.text("nav.go"),
            Target::Go,
            true,
        );
        self.put(
            end + 6 * u,
            y,
            if t && lang != Language::Chinese {
                6
            } else if editing && !t {
                8 * u
            } else {
                5 * u
            },
            addr,
            Button,
            if editing {
                lang.text("button.cancel")
            } else {
                lang.text(if t { "compact.refresh" } else { "cmd.Refresh" })
            },
            if editing {
                Target::Restore
            } else {
                Target::Command(Cmd::Refresh)
            },
            true,
        );
        y += addr;
        let mark = if t { 5 } else { 40 };
        let sb = if t { 1 } else { 16 };
        let header = if t { 1 } else { 26 };
        let mut columns = vec![];
        let limit = if a { 6 } else { 4 };
        let mut hidden;
        x = mark;
        let mut widths = ui.prefs.widths.map(|s| s as i32 * u);
        if !t {
            if a && w < 918 {
                for (i, n) in [(1, 13), (2, 13), (3, 19), (4, 12)] {
                    if !ui.prefs.resized[i] {
                        widths[i] = n * u;
                    }
                }
            }
            let flexible = w
                - mark
                - sb
                - (1..limit)
                    .filter(|&i| ui.prefs.visible[i])
                    .map(|i| widths[i])
                    .sum::<i32>();
            if !ui.prefs.resized[0] && ui.prefs.widths[0] == Preferences::default().widths[0] {
                widths[0] = flexible.max(22 * u);
            }
        }
        if t && w < 96 {
            let defaults = Preferences::default();
            for (i, value) in [if a { 25 } else { 27 }, 12, 12].into_iter().enumerate() {
                if !ui.prefs.resized[i] && ui.prefs.widths[i] == defaults.widths[i] {
                    widths[i] = value;
                }
            }
        }
        // Keep the mark and name visible, while reserving room for at least
        // one data column. A focused header is scrolled into view as a unit.
        if (1..limit).any(|i| ui.prefs.visible[i]) {
            widths[0] = widths[0].min((w - mark - sb - 15 * u).max(8 * u));
        }
        let width = widths[..limit]
            .iter()
            .enumerate()
            .filter(|(i, _)| ui.prefs.visible[*i])
            .map(|(_, v)| v)
            .sum::<i32>();
        let max_offset = (width + mark + sb - w).max(0);
        if ui.focus == Focus::Header && ui.active < limit {
            let space = (w - mark - sb - widths[0]).max(0);
            let before = (1..ui.active)
                .filter(|&i| ui.prefs.visible[i])
                .map(|i| widths[i])
                .sum::<i32>();
            let end = before + widths[ui.active];
            let offset = ui.horizontal as i32 * u;
            if ui.active == 0 {
                ui.horizontal = 0;
            } else if offset > before || widths[ui.active] > space {
                ui.horizontal = (before / u) as usize;
            } else if end > offset + space {
                ui.horizontal = ((end - space + u - 1) / u) as usize;
            }
        }
        ui.horizontal = ui.horizontal.min(((max_offset + u - 1) / u) as usize);
        hidden = ui.horizontal as i32 * u;
        for (x, arrow, step, enabled) in [
            (w - 6 * u, "‹", -5, hidden > 0),
            (w - 3 * u, "›", 5, hidden < max_offset),
        ] {
            self.put(
                x,
                y - addr,
                3 * u,
                addr,
                if enabled || t { Button } else { Off },
                arrow,
                Target::Horizontal(step),
                true,
            );
        }
        self.put(0, y, w, header, Head, "", Target::Background, false);
        self.put(
            0,
            y,
            mark,
            header,
            Head,
            if b.count() > 0 && b.count() == b.pos.marked.len() {
                "[x]"
            } else {
                "[ ]"
            },
            Target::All,
            true,
        );
        self.decorate(Decoration::Mark {
            selected: b.count() > 0 && b.count() == b.pos.marked.len(),
            partial: !b.pos.marked.is_empty() && b.pos.marked.len() < b.count(),
            here: false,
            anchor: false,
        });
        for i in 0..limit {
            if !ui.prefs.visible[i] {
                continue;
            }
            let orig = widths[i];
            let actual = if i == 0 {
                orig
            } else {
                let n = orig.min(hidden);
                hidden -= n;
                orig - n
            };
            let cw = actual.min(w - x - sb);
            if cw < 6 * u {
                continue;
            }
            columns.push((i, x, cw));
            let col = COLUMNS[i];
            let arrow = if b.view.sort.column == col {
                if b.view.sort.reverse { " ↓" } else { " ↑" }
            } else {
                ""
            };
            self.put(
                x,
                y,
                cw,
                header,
                if ui.focus == Focus::Header && ui.active == i {
                    Active
                } else {
                    Head
                },
                format!(" {}{arrow}", lang.label(col.name())),
                Target::Header(i),
                false,
            );
            if !t && matches!(i, 1 | 4) {
                self.decorate(Decoration::Number);
            }
            let border = if t { 1 } else { 5 };
            self.put(
                x + cw - border,
                y,
                border,
                header,
                Divider,
                if t { "│" } else { "" },
                Target::Divider(i),
                true,
            );
            x += cw;
        }
        y += header;
        let compact = !t
            && !ui.busy()
            && ui.nav.is_none()
            && ui.message.is_empty()
            && b.view.location.filter.is_none();
        let footer = if t {
            3
        } else if compact {
            27
        } else {
            54
        };
        let available = (h - y - footer).max(1);
        ui.page = (available / r).max(1) as usize;
        self.list = Rect {
            x: 0,
            y,
            w,
            h: available,
        };
        let top = b.pos.top.min((b.count() + 1).saturating_sub(ui.page));
        for (n, pos) in (top..=b.count()).take(ui.page).enumerate() {
            let row = b.view.at(pos);
            let selected = row.is_some_and(|v| b.pos.marked.contains(&v.id));
            let current = pos == b.pos.cursor;
            let folder = row.is_none_or(|v| v.dir);
            let is_anchor = row.is_some_and(|v| b.pos.anchor.as_ref() == Some(&v.id));
            let bg = if selected && current {
                Selected
            } else if current {
                Cursor
            } else if selected {
                Marked
            } else {
                Row
            };
            let py = y + n as i32 * r;
            self.put(0, py, w - sb, r, bg, "", Target::Row(pos), false);
            let prefix = if current {
                ">"
            } else if is_anchor {
                "•"
            } else {
                " "
            };
            let check = if pos == 0 {
                ""
            } else if selected {
                "[x]"
            } else {
                "[ ]"
            };
            self.put(
                0,
                py,
                mark,
                r,
                bg,
                format!("{prefix}{check}"),
                if pos == 0 {
                    Target::Row(pos)
                } else {
                    Target::Mark(pos)
                },
                true,
            );
            if pos > 0 {
                self.decorate(Decoration::Mark {
                    selected,
                    partial: false,
                    here: current,
                    anchor: is_anchor,
                });
            }
            for &(i, xx, cw) in &columns {
                let text = if i == 0 {
                    let name = match row {
                        None => "..".into(),
                        Some(v) if b.view.location.filter.is_some() => b.view.partial(&v.id),
                        Some(v) => v.name().into(),
                    };
                    let symbol = if folder {
                        if t { "+" } else { "▸" }
                    } else if row.is_some_and(|v| v.encrypted) {
                        "*"
                    } else if !a && row.is_some_and(|v| v.archive.is_some()) {
                        if t { "#" } else { "▣" }
                    } else {
                        " "
                    };
                    if t { format!("{symbol} {name}") } else { name }
                } else {
                    row.map(|v| {
                        let value = v.value(COLUMNS[i]);
                        if i == 2 {
                            if let Some(ext) = value.strip_suffix(" 文件") {
                                format!(" {}", lang.format("kind.extension", &[("ext", ext)]))
                            } else if let Some(ext) = value.strip_suffix(" 压缩包") {
                                format!(" {}", lang.format("kind.package", &[("ext", ext)]))
                            } else {
                                format!(" {}", lang.label(&value))
                            }
                        } else {
                            format!(" {value}")
                        }
                    })
                    .unwrap_or_default()
                };
                self.put(
                    xx,
                    py,
                    cw,
                    r,
                    if bg == Row && folder && i == 0 {
                        Folder
                    } else {
                        bg
                    },
                    text,
                    Target::Row(pos),
                    false,
                );
                if !t && matches!(i, 1 | 4) {
                    self.decorate(Decoration::Number);
                }
                if !t && i == 0 {
                    let glyph = match row {
                        None => Glyph::Up,
                        Some(v) if v.dir => Glyph::Folder,
                        Some(v) if v.encrypted => Glyph::Locked,
                        Some(v) if v.archive.is_some() => Glyph::Archive,
                        _ => Glyph::File,
                    };
                    self.decorate(Decoration::File(glyph));
                }
            }
        }
        let (track, thumb, offset) = self.scroll_bar(b.count() + 1, ui.page, top);
        self.put(
            w - sb,
            y,
            sb,
            r,
            if t || top > 0 { Scroll } else { Off },
            "▲",
            Target::ScrollBy(-1),
            true,
        );
        self.put(w - sb, y + r, sb, track, Scroll, "", Target::Scroll, true);
        self.put(
            w - sb,
            y + r + offset,
            sb,
            thumb,
            if t || thumb < track { Thumb } else { Scroll },
            "",
            Target::Scroll,
            true,
        );
        self.put(
            w - sb,
            y + available - r,
            sb,
            r,
            if t || top + ui.page <= b.count() {
                Scroll
            } else {
                Off
            },
            "▼",
            Target::ScrollBy(1),
            true,
        );
        y = h - footer;
        let count = b.pos.marked.len();
        let mut status = if t || count > 0 {
            format!(
                " {}  {}    │    ",
                lang.format("menu.scope", &[("count", &count.to_string())]),
                ui.selected_size_label()
            )
        } else {
            String::new()
        };
        status.push_str(&format!(
            "{}   {}   {}     {}/{}",
            lang.count("folders", b.view.dirs),
            lang.count("files", b.view.files),
            if b.view.unknown_sizes {
                "–".into()
            } else {
                size(b.view.bytes)
            },
            b.pos.cursor,
            b.count()
        ));
        let sh = if t { 1 } else { 27 };
        self.put(0, y, w, sh, Status, status, Target::Background, false);
        y += sh;
        if compact {
            return;
        }
        let address_edit =
            t && ui.focus == Focus::Address && ui.dialogs.is_empty() && ui.menu.is_none();
        let message = if address_edit {
            "Enter 转到   Esc 还原   Ctrl+V 内部粘贴".into()
        } else if let Some(check) = &ui.preflight {
            let p = check.control.snapshot();
            if let Some(total) = p.total {
                lang.format(
                    "source.status",
                    &[("done", &p.done.to_string()), ("total", &total.to_string())],
                )
            } else {
                lang.text("source.pending").into()
            }
        } else if ui.busy() {
            "任务进行中，点击查看进度".into()
        } else if let Some(n) = &ui.nav {
            let p = n.control.snapshot();
            if t {
                format!(
                    "{}   {}  ·  {}  F8",
                    lang.text("nav.read"),
                    lang.label(&p.stage),
                    lang.text("task.progress_link")
                )
            } else {
                format!("{}   {}", lang.text("nav.read"), lang.label(&p.stage))
            }
        } else if !ui.message.is_empty() {
            localized_title(lang, &ui.message)
        } else if let Some(f) = &b.view.location.filter {
            let current = b.row().map(|v| b.view.partial(&v.id)).unwrap_or_default();
            format!(
                "{} “{}” · {}  │  {current}",
                if f.recursive {
                    lang.text("nav.search")
                } else {
                    lang.text("nav.current")
                },
                f.query,
                lang.text("nav.filter_hint")
            )
        } else if t {
            (if ui.mouse {
                "m 菜单  Enter 打开  Space 标记  ↑↓ 移动  Ctrl+G 关闭鼠标"
            } else {
                "键盘模式 · m 菜单 · Ctrl+G 恢复鼠标"
            })
            .into()
        } else {
            String::new()
        };
        self.put(
            0,
            y,
            w,
            sh,
            Hint,
            format!(" {}", lang.label(&message)),
            if address_edit {
                Target::Popup
            } else if ui.busy() || ui.nav.is_some() {
                Target::Command(Cmd::Tasks)
            } else if b.view.location.filter.is_some() {
                Target::Command(Cmd::Unfilter)
            } else {
                Target::Background
            },
            false,
        );
        if address_edit {
            self.text_actions(w, y, &ui.address, ui.clipboard.is_some(), lang);
        }
        y += sh;
        if t {
            self.put(0, y, w, 1, Top, "", Target::Background, false);
            let count = FOOTER.len() as i32;
            for (i, cmd) in FOOTER.into_iter().enumerate() {
                let disabled = ui.reason(cmd).is_some();
                let label = cmd.footer(lang);
                let start = i as i32 * w / count;
                self.put(
                    start,
                    y,
                    (i as i32 + 1) * w / count - start,
                    1,
                    if disabled { Off } else { Top },
                    if disabled {
                        format!("·{label}")
                    } else {
                        label
                    },
                    Target::Command(cmd),
                    true,
                )
            }
        }
    }
}
impl Scene {
    fn menu(&mut self, ui: &Ui, menu: Menu) {
        let lang = ui.language();
        let commands = &ui.menu_snapshot;
        let u = self.unit;
        let r = if self.terminal {
            1
        } else {
            26.min(self.h / (commands.len() as i32 + 1)).max(1)
        };
        let columns = commands
            .iter()
            .enumerate()
            .map(|(i, cmd)| {
                let right = ui.menu_reasons[i]
                    .clone()
                    .unwrap_or_else(|| cmd.displayed_keys(self.terminal));
                ui.menu_label(menu, *cmd).width() + lang.label(&right).width() + 8
            })
            .max()
            .unwrap_or(0)
            .clamp(24, 68);
        let w = (if self.terminal { 42 } else { columns as i32 } * u).min(self.w);
        let h = (commands.len() as i32 + 1) * r;
        let (x, y) = match menu {
            Menu::Main(i) => self
                .tiles
                .iter()
                .find(|t| t.target == Target::Menu(i))
                .map(|t| (t.area.x, t.area.y + t.area.h))
                .unwrap_or_default(),
            Menu::More => (self.w - w, if self.terminal { 3 } else { 98 }),
            _ if ui.menu_at == (0, 0) => (9 * u, self.list.y),
            _ => ui.menu_at,
        };
        let x = x.clamp(0, (self.w - w).max(0));
        let y = y.clamp(0, (self.h - h).max(0));
        self.put(x, y, w, h, Role::Popup, "", Target::Popup, false);
        for (i, cmd) in commands.iter().enumerate() {
            let why = &ui.menu_reasons[i];
            let hot = i == ui.menu_item;
            let hint = cmd.displayed_keys(self.terminal);
            let label = format!(
                "{} {}  {}",
                match (hot, *cmd == Cmd::Mouse && ui.mouse, why.is_some()) {
                    (true, true, _) => "›✓",
                    (true, _, true) => "›·",
                    (true, _, _) => "›",
                    (_, true, _) => "✓",
                    (_, _, true) => "·",
                    _ => " ",
                },
                ui.menu_label(menu, *cmd),
                lang.label(why.as_deref().unwrap_or(&hint))
            );
            self.put(
                x,
                y + i as i32 * r,
                w,
                r,
                if hot {
                    Role::Active
                } else if why.is_some() {
                    Role::Off
                } else {
                    Role::Menu
                },
                label,
                Target::MenuItem(i),
                false,
            );
            self.decorate(Decoration::MenuEntry(*cmd));
        }
        // The footer of the popup states what the menu works on, so the scope
        // is never left to the label of a single entry.
        let mut status = format!(" {}", lang.text("menu.close"));
        if menu == Menu::Context
            && let Some(scope) = ui.context_scope()
        {
            status.push_str(" · ");
            status.push_str(&scope);
        }
        self.put(
            x,
            y + h - r,
            w,
            r,
            Role::Status,
            status,
            Target::Popup,
            true,
        );
    }
    fn dialog(&mut self, ui: &mut Ui) {
        let lang = ui.language();
        let progress = match ui.dialogs.last().map(|d| &d.sheet) {
            Some(Sheet::Details | Sheet::Reading(_)) => Some(ui.progress_details()),
            Some(Sheet::Progress) => Some(ui.progress_lines()),
            _ => None,
        };
        let phase = ui.progress().map(|p| p.phase);
        let d = ui.dialogs.last_mut().unwrap();
        if matches!(d.sheet, Sheet::Help) {
            for (line, text) in
                d.lines
                    .iter_mut()
                    .zip(ui.events.header(ui.terminal, ui.mouse, lang))
            {
                *line = text;
            }
        }
        if let Some(progress) = progress {
            d.lines = progress;
        }
        if matches!(d.sheet, Sheet::Exit) && phase == Some(Phase::Commit) {
            d.lines = vec!["正在提交，暂不可中断。可返回任务，或等待提交结束后退出。".into()];
        }
        let (t, u) = (self.terminal, self.unit);
        let default_row = if t { 1 } else { 31 };
        let line = if t { 1 } else { 23 };
        let top = if t { 1 } else { 36 };
        let inset = if t { 2 } else { 18 };
        let gap = if t { 1 } else { 12 };
        let w = (if t {
            self.w.min(88) - 4
        } else {
            self.w.min(740) - 36
        })
        .max(30);
        let x = (self.w - w) / 2;
        let inner = w - inset * 2;
        let directory = matches!(d.sheet, Sheet::Directory { .. });
        let records = d.selectable_records();
        let history = matches!(d.sheet, Sheet::History);
        // Translate complete semantic lines before wrapping. Otherwise a long
        // source path can displace the scope, and wrapping a progress report
        // can leave stale fragments of the previous language on screen.
        let rendered;
        let lines =
            if directory || records || matches!(d.sheet, Sheet::Preview | Sheet::Delete { .. }) {
                &d.lines
            } else {
                let width = if t {
                    (inner - 4).min(66)
                } else {
                    ((inner - 36) / 8).min(75)
                }
                .max(1) as usize;
                rendered = d
                    .lines
                    .iter()
                    .enumerate()
                    .flat_map(|(i, line)| {
                        let translated = localized_line(lang, d, i, line);
                        if translated.width() > width {
                            wrap_label(&translated, width)
                        } else {
                            vec![translated]
                        }
                    })
                    .collect::<Vec<_>>();
                &rendered
            };
        d.display_lines = lines.len();
        let inline = if t {
            0
        } else {
            d.fields
                .iter()
                .filter(|f| matches!(f.value, Value::Link(Button::Browse | Button::ChooseFile)))
                .count() as i32
        };
        let nf = d.fields.len() as i32 - inline;
        // Preserve the logical Tab order even when action labels require a
        // second line. Chinese task actions fit the normal single-row layout.
        let min_button = match (t, lang != Language::Chinese) {
            (true, true) => 13,
            (true, false) => 8,
            (false, true) => 108,
            (false, false) => 73,
        };
        let buttons = d.buttons.len().max(1);
        let button_rows = buttons.div_ceil((inner / min_button).max(1) as usize);
        let per_row = buttons.div_ceil(button_rows);
        let button_rows = button_rows as i32;
        // Keep the footer and at least two lines of guidance reachable at
        // fractional scaling and in a short window. Fields remain tab-able.
        let r = if t {
            default_row
        } else {
            let spare = self.h - top - gap * 4 - line * 3 - 12;
            default_row.min((spare / (nf + button_rows)).max(22))
        };
        let fixed = top + gap * 2 + nf * r + line + r * button_rows + if t { 1 } else { 12 };
        let max_lines = ((self.h - 2 * gap - fixed) / line).max(1) as usize;
        ui.dialog_page = max_lines;
        let count = if directory {
            max_lines.min(13)
        } else {
            lines.len().min(max_lines)
        };
        let h = fixed + line * count as i32;
        let y = (self.h - h).max(0) / 2;
        let bottom = y + h;
        self.modal = Rect { x, y, w, h };
        if !t {
            self.put(0, 0, self.w, self.h, Role::Shade, "", Target::Popup, false)
        } else {
            self.tiles.iter_mut().for_each(|t| t.target = Target::Popup);
            self.put(0, y, self.w, h, Role::Base, "", Target::Popup, false);
        }
        self.put(x, y, w, h, Role::Popup, "", Target::Popup, false);
        let title = if matches!(d.sheet, Sheet::Settings) && !t {
            let group = match d.fields.get(d.focus).map(|f| f.id) {
                Some("theme" | "language") => "settings.group_theme",
                Some("rar" | "cache" | "recovery" | "solid") => "settings.group_engine",
                Some(_) => "settings.group_format",
                None => "settings.group",
            };
            format!(
                "{} · {}",
                lang.text("settings.engine_group"),
                lang.text(group)
            )
        } else {
            d.title_message
                .as_ref()
                .map_or_else(|| localized_title(lang, &d.title), |m| m.render(lang))
        };
        self.put(
            x,
            y,
            w - 6 * u,
            top,
            Role::Title,
            format!("  {title}"),
            Target::Popup,
            false,
        );
        if t {
            for py in (y + 1)..bottom {
                self.put(x, py, 1, 1, Role::Popup, "│", Target::Popup, false);
                self.put(x + w - 1, py, 1, 1, Role::Popup, "│", Target::Popup, false);
            }
            self.put(
                x,
                bottom - 1,
                w,
                1,
                Role::Popup,
                format!("└{}┘", "─".repeat(w.saturating_sub(2) as usize)),
                Target::Popup,
                false,
            );
        }
        self.put(
            x + w - 6 * u,
            y,
            6 * u,
            top,
            Role::Title,
            "×",
            Target::Cancel,
            true,
        );
        let left = x + inset;
        let mut py = y + top + gap;
        let mut field_y = py + if directory { 0 } else { count as i32 * line };
        if directory || records {
            py += nf * r;
            if d.chosen < d.top {
                d.top = d.chosen
            }
            if d.chosen >= d.top + count {
                d.top = d.chosen + 1 - count
            }
        }
        d.top = d.top.min(lines.len().saturating_sub(count));
        self.modal_content = Rect {
            x: left,
            y: py,
            w: inner,
            h: line * count as i32,
        };
        let scroll = lines.len() > count;
        for (i, s) in lines.iter().enumerate().skip(d.top).take(count) {
            let selected = (directory || records) && d.chosen == i;
            let role = if selected {
                Role::Active
            } else if matches!(d.sheet, Sheet::Progress) && i == 3 {
                Role::Progress
            } else {
                Role::Text
            };
            let label = if history {
                let units = (inner / u - if scroll { 3 } else { 0 } - 2).max(1) as usize;
                format!(
                    "{} {}",
                    if selected { ">" } else { " " },
                    history_label(s, units)
                )
            } else if matches!(d.sheet, Sheet::Delete { .. }) {
                d.translated(i, lang).unwrap_or_else(|| s.clone())
            } else if directory || records {
                let text = if records && lang != Language::Chinese {
                    localized_record(lang, s)
                } else if matches!(&d.sheet, Sheet::Directory { dir, .. } if dir.as_os_str().is_empty())
                {
                    lang.label(s).to_owned()
                } else {
                    s.clone()
                };
                format!("{} {text}", if selected { ">" } else { " " })
            } else {
                s.clone()
            };
            self.put(
                left,
                py,
                inner - if scroll { 3 * u } else { 0 },
                line,
                role,
                label,
                if directory || records {
                    Target::Item(i)
                } else {
                    Target::Popup
                },
                false,
            );
            py += line;
        }
        if scroll {
            let sy = y + top + gap + if directory { nf * r } else { 0 };
            self.put(
                x + w - inset - 3 * u,
                sy,
                3 * u,
                line,
                Role::Button,
                "↑",
                Target::Page(-1),
                true,
            );
            self.put(
                x + w - inset - 3 * u,
                sy + (count as i32 - 1) * line,
                3 * u,
                line,
                Role::Button,
                "↓",
                Target::Page(1),
                true,
            );
        }
        let mut dropdown = None;
        for (i, f) in d.fields.iter().enumerate() {
            let mut value = f.render(d.show);
            let visible_label;
            let field_label = match (&d.sheet, f.id) {
                (Sheet::Layout, "visible") => {
                    let column = f.label.strip_prefix("显示 ").unwrap_or(&f.label);
                    visible_label = lang.format("settings.show", &[("column", lang.label(column))]);
                    &visible_label
                }
                (Sheet::Settings, "rar") => lang.text("settings.engine_short"),
                (Sheet::Settings, "recovery") => lang.text("settings.recovery_short"),
                _ => lang.label(&f.label),
            };
            if lang != Language::Chinese {
                match &f.value {
                    Value::Option(items, n) if f.id != "preset" || *n == 0 => {
                        value = format!("‹ {} ›", lang.label(&items[*n]))
                    }
                    Value::Check(v) => {
                        value = format!("[{}] {field_label}", if *v { "x" } else { " " })
                    }
                    Value::Line(s) if f.id == "method" => value = lang.label(s).to_owned(),
                    Value::Link(b) => value = lang.label(b.name()).into(),
                    _ => (),
                }
            }
            let hot = d.focus == i;
            let target = Target::Field(i);
            if !t && let Value::Link(btn @ (Button::Browse | Button::ChooseFile)) = f.value {
                let tail = if btn == Button::ChooseFile { 1 } else { inline };
                self.put(
                    left + inner - tail * 88,
                    field_y - r + 1,
                    86,
                    r - 2,
                    if hot { Role::Active } else { Role::Button },
                    value,
                    target,
                    true,
                );
                continue;
            }
            let right = if f.id == d.browse_key { inline * 88 } else { 0 };
            let fh = if t { 1 } else { r - 2 };
            let fy = if t { field_y } else { field_y + 1 };
            if let Some(why) = f.disabled {
                let why = lang.label(why);
                let label = match f.value {
                    Value::Option(_, _) => format!("– {field_label}  {value}  ·  {why}"),
                    _ => format!("– {field_label}  ·  {why}"),
                };
                self.put(left, fy, inner, fh, Role::Off, label, target, false);
                field_y += r;
                continue;
            }
            let field_width = if lang != Language::Chinese {
                if t { 17 * u } else { (18 * u).min(inner / 3) }
            } else if t && matches!(f.id, "rar" | "recovery" | "cache") {
                16 * u
            } else {
                14 * u
            };
            let (label_width, role) = match &f.value {
                Value::Check(_) | Value::Link(_) => {
                    (0, if hot { Role::Active } else { Role::Button })
                }
                Value::Line(_) => (field_width, Role::Muted),
                Value::Edit(_) => (field_width, if hot { Role::Editing } else { Role::Input }),
                Value::Option(opts, _) => {
                    if d.options == Some(i) {
                        dropdown = Some((field_y + r, opts, d.option_cursor, field_width))
                    }
                    (field_width, if hot { Role::Active } else { Role::Button })
                }
            };
            let decoration = if t {
                Decoration::None
            } else {
                match &f.value {
                    Value::Check(v) => {
                        value = field_label.to_owned();
                        Decoration::Check(*v)
                    }
                    Value::Option(items, n) => {
                        value = if f.id == "preset" && *n > 0 {
                            items[*n].clone()
                        } else {
                            lang.label(&items[*n]).to_owned()
                        };
                        Decoration::Choice
                    }
                    _ => Decoration::None,
                }
            };
            if label_width > 0 {
                let invalid = !d.error.is_empty() && d.invalid_field == Some(f.id);
                let prefix = if invalid {
                    "! "
                } else if hot {
                    "› "
                } else {
                    ""
                };
                self.put(
                    left,
                    field_y,
                    label_width,
                    r,
                    if invalid { Role::Error } else { Role::Text },
                    format!("{prefix}{field_label}"),
                    target.clone(),
                    false,
                );
            }
            let action = if matches!(f.value, Value::Edit(_)) {
                Some((
                    if t { 6 } else { 7 } * u,
                    Target::ClearField(i),
                    lang.text("nav.clear"),
                ))
            } else if f.id == "scope"
                && let Sheet::Extract { scopes, .. } = &d.sheet
                && scopes.iter().any(|s| s.scope == Scope::Current)
            {
                Some((13 * u, Target::OnlyCurrent, lang.text("form.current")))
            } else {
                None
            };
            let aw = action.as_ref().map_or(0, |a| a.0);
            let indent = if !t && matches!(f.value, Value::Link(Button::Advanced)) {
                field_width
            } else {
                label_width
            };
            let ctrl_gap = if !t && aw > 0 { 3 } else { 0 };
            self.put(
                left + indent,
                fy,
                inner - indent - aw - right - ctrl_gap,
                fh,
                role,
                value,
                target,
                label_width == 0,
            );
            self.decorate(decoration);
            if let Some((aw, target, label)) = action {
                self.put(
                    left + inner - aw - right,
                    fy,
                    aw - if t { 0 } else { 2 },
                    fh,
                    Role::Button,
                    label,
                    target,
                    true,
                );
            }
            field_y += r;
        }
        let btn_y = bottom - r * button_rows - gap;
        let status = if !d.error.is_empty() {
            d.error.clone()
        } else if history {
            format!(
                "{}/{}   {}",
                d.chosen + 1,
                lines.len(),
                lang.text("nav.history_hint")
            )
        } else if records {
            format!(
                "{}/{}    {}",
                d.chosen + 1,
                lines.len(),
                lang.text("task.choose")
            )
        } else if directory && ui.picker_job.is_some() {
            "正在读取目录，仍可返回…".into()
        } else if directory {
            "单击后确定或 Space 选用，双击或 Enter 进入".into()
        } else if scroll {
            format!(
                "{}–{} / {}  ·  {}",
                d.top + 1,
                (d.top + count).min(lines.len()),
                lines.len(),
                lang.text("nav.scroll")
            )
        } else if let Sheet::Repair(source) = &d.sheet
            && source.extension().is_some_and(|ext| ext == "rev")
            && d.get("output").is_empty()
        {
            lang.text(if d.suggestion.is_some() {
                "repair.checking"
            } else {
                "repair.no_suggestion"
            })
            .to_owned()
        } else if matches!(d.sheet, Sheet::Settings)
            && let Some(id) = d.fields.get(d.focus).map(|f| f.id)
            && matches!(id, "rar" | "theme" | "language")
        {
            lang.text(match id {
                "rar" => "settings.engine_hint",
                "theme" => "settings.theme_hint",
                _ => "settings.language_hint",
            })
            .to_owned()
        } else if t && !d.fields.is_empty() {
            "Tab 切换   ← → 调整   Enter 确认   Esc 返回".into()
        } else {
            String::new()
        };
        let detail_w = if d.has_details() { 13 * u } else { 0 };
        if detail_w != 0 {
            let active = d.button() == Some(Button::Explain);
            self.put(
                left + inner - detail_w,
                btn_y - line,
                detail_w,
                line,
                if active { Role::Active } else { Role::Button },
                match (t, active) {
                    (true, true) => lang.text("form.error_active"),
                    (true, false) => lang.text("form.error_details"),
                    _ => lang.text("button.details"),
                },
                Target::Button(Button::Explain),
                true,
            );
        }
        self.put(
            left,
            btn_y - line,
            inner - detail_w,
            line,
            if d.error.is_empty() {
                Role::Muted
            } else {
                Role::Error
            },
            localized_error(lang, &status),
            Target::Popup,
            false,
        );
        if t && d.error.is_empty()
            && !scroll
            && !directory
            && let Some(Field {
                value: Value::Edit(ed),
                disabled: None,
                ..
            }) = d.fields.get(d.focus)
        {
            self.text_actions(left + inner, btn_y - line, ed, ui.clipboard.is_some(), lang);
        }
        let mut bx = x + w - inset;
        let manager = matches!(d.sheet, Sheet::Tasks);
        for (i, &b) in d.buttons.iter().enumerate().rev() {
            if (i + 1).is_multiple_of(per_row) {
                bx = x + w - inset;
            }
            let enabled = (manager || b.enabled(phase)) && (b != Button::Ok || d.range_ready());
            let is_focused = enabled && d.focus == d.fields.len() + i;
            let mut label = b.name();
            if b == Button::Quit && phase == Some(Phase::Commit) {
                label = "完成后退出";
            }
            if !enabled && t {
                label = if b == Button::Ok {
                    "–确定"
                } else if b == Button::Cancel {
                    "–取消"
                } else {
                    "–暂停"
                };
            }
            if b == Button::Pause && matches!(phase, Some(Phase::Paused | Phase::Pausing)) {
                label = "继续"
            }
            if b == Button::Ok
                && matches!(
                    d.sheet,
                    Sheet::Help
                        | Sheet::Message
                        | Sheet::QueueDetails { .. }
                        | Sheet::Preview
                        | Sheet::Details
                        | Sheet::Tasks
                )
            {
                label = "关闭"
            }
            if b == Button::Ok && history {
                label = "填入地址";
            }
            if b == Button::Close && matches!(d.sheet, Sheet::Exit) {
                label = "返回任务"
            }
            if matches!(d.sheet, Sheet::ReviewExit) {
                label = match b {
                    Button::Quit => "确认退出",
                    Button::Close => "返回列表",
                    _ => label,
                };
            }
            if b == Button::Details && matches!(d.sheet, Sheet::Batch { .. }) {
                label = "逐包调整…";
            }
            if b == Button::Confirm && matches!(d.sheet, Sheet::QueueClear { .. }) {
                label = "确认清除";
            }
            if b == Button::Confirm && matches!(d.sheet, Sheet::QueueRetry { .. }) {
                label = "确认重试";
            }
            if b == Button::Close
                && matches!(d.sheet, Sheet::ConfirmOverwrite | Sheet::BatchOverwrite)
            {
                label = "返回修改"
            }
            let label = if !t && b == Button::Ok {
                match d.sheet {
                    Sheet::Add { .. } => lang.text("action.create"),
                    Sheet::Extract { .. } => lang.text("action.extract"),
                    Sheet::Repair(_) => lang.text("action.repair"),
                    Sheet::Settings => lang.text("action.save"),
                    Sheet::Find => lang.text("action.find"),
                    Sheet::Open => lang.text("action.open"),
                    #[cfg(target_os = "linux")]
                    Sheet::Test { .. } => lang.text("action.test"),
                    _ => lang.label(label),
                }
            } else {
                lang.label(label)
            };
            let bw = ((label.width() as i32 + if t { 3 } else { 5 }) * u)
                .max(if t { 8 } else { 82 })
                .min(inner / per_row as i32 - u);
            let role = if !enabled {
                Role::Off
            } else if is_focused {
                Role::Active
            } else if matches!(b, Button::Overwrite | Button::Confirm | Button::Quit) {
                Role::Warn
            } else if b == Button::Ok && d.button().is_none() {
                Role::Primary
            } else {
                Role::Button
            };
            bx -= bw;
            self.put(
                bx,
                btn_y + r * (i / per_row) as i32,
                bw,
                r,
                role,
                if t {
                    format!(
                        "{}{}{}",
                        if is_focused { "<" } else { "[" },
                        label,
                        if is_focused { ">" } else { "]" }
                    )
                } else if is_focused {
                    format!("› {label}")
                } else {
                    label.into()
                },
                if enabled {
                    Target::Button(b)
                } else {
                    Target::Popup
                },
                true,
            );
            bx -= u;
        }
        if let Some((y, options, selected, indent)) = dropdown {
            self.tiles.iter_mut().for_each(|v| v.target = Target::Popup);
            let rows = options.len().min((self.h / r).max(1) as usize);
            let first = (selected + 1).saturating_sub(rows);
            let y = y.min(self.h - rows as i32 * r).max(0);
            for (i, label) in options.iter().enumerate().skip(first).take(rows) {
                let label = if d.fields[d.focus].id == "preset" && i > 0 {
                    label.as_str()
                } else {
                    lang.label(label)
                };
                self.put(
                    left + indent,
                    y + (i - first) as i32 * r,
                    inner - indent,
                    r,
                    if selected == i {
                        Role::Active
                    } else {
                        Role::Menu
                    },
                    format!(" {}  {label}", if i == selected { "✓" } else { " " }),
                    Target::Option(i),
                    false,
                );
            }
        }
    }
}

/// Prefer a word or path boundary, preserving every grapheme and character.
/// A single very long file name can still span several lines.
fn wrap_label(text: &str, width: usize) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut remaining = width;
    for token in text.split_word_bounds() {
        let cells = token.width();
        if !current.is_empty() && cells > remaining {
            lines.push(std::mem::take(&mut current));
            remaining = width;
        }
        if cells > width {
            let mut parts = crate::actions::wrap(token, width);
            current = parts.pop().unwrap_or_default();
            remaining = width.saturating_sub(current.width());
            lines.extend(parts);
        } else {
            current.push_str(token);
            remaining -= cells;
        }
    }
    lines.push(current);
    lines
}

fn localized_title(lang: Language, s: &str) -> String {
    if let Some(id) = s
        .strip_prefix("已提交后台任务 #")
        .and_then(|v| v.strip_suffix("  ·  F8 管理"))
    {
        return lang.format("task.submitted", &[("id", id)]);
    }
    if let Some(title) = s.strip_prefix("退出前核对 · ") {
        return lang.format(
            "task.failed_title",
            &[("title", &localized_title(lang, title))],
        );
    }
    if let Some(raw) = s
        .strip_prefix("包头警告 0x")
        .and_then(|s| s.strip_suffix("，请测试并核对内容。已禁用删除。"))
    {
        return lang.format("archive.delete_warning", &[("code", raw)]);
    }
    if lang == Language::Chinese || lang.label(s) != s {
        return lang.label(s).to_owned();
    }
    let detail = lang.detail(s);
    if detail != s {
        return detail;
    }
    s.split(" · ")
        .map(|part| lang.label(part))
        .collect::<Vec<_>>()
        .join(" · ")
}
pub(crate) fn localized_line(lang: Language, d: &Dialog, i: usize, s: &str) -> String {
    if let Some(translated) = d.translated(i, lang) {
        return translated;
    }
    if lang == Language::Chinese {
        return s.to_owned();
    }
    match &d.sheet {
        Sheet::Preview
        | Sheet::Directory { .. }
        | Sheet::History
        | Sheet::Find
        | Sheet::BatchEdit => {
            return s.to_owned();
        }
        Sheet::Progress | Sheet::Details | Sheet::Reading(_) => {
            return s.to_owned();
        }
        Sheet::QueuePassword { .. } | Sheet::QueueResolve { .. } if i == 0 => return s.to_owned(),
        Sheet::Password { .. } => return localized_error(lang, s),
        Sheet::Message | Sheet::QueueDetails { .. } if d.has_title("queue.details") => {
            return localized_detail(lang, s);
        }
        Sheet::Message | Sheet::QueueDetails { .. } => return localized_report(lang, s),
        Sheet::Extract { scopes, .. } => {
            if i == 0 {
                return s.to_owned();
            }
            if i == 1
                && let Some(scope) = scopes.get(d.index("scope"))
            {
                let mut text = format!(
                    "{}{}   ·   {}",
                    lang.text("hint.base"),
                    scope.selection.base,
                    lang.label(scope.label())
                );
                if let Some(summary) = &scope.summary {
                    text.push_str(&format!("   {}", lang.count("entries", summary.count)));
                }
                return text;
            }
            if let Some(rest) = s.strip_prefix("输出  ") {
                return format!("{}{rest}", lang.text("hint.output"));
            }
        }
        Sheet::Add { sources } if i < 3 => {
            if i == 0
                && let Some((_, names)) = s.split_once("   ")
            {
                return format!("{}   {names}", lang.count("sources", sources.len()));
            }
            if i == 1 {
                return if s == "尚未确定输出路径" {
                    lang.text("hint.invalid").into()
                } else {
                    s.to_owned()
                };
            }
            if i == 2 {
                return crate::actions::localized_options(lang, s);
            }
        }
        Sheet::Advanced if i == 0 => return crate::actions::localized_options(lang, s),
        Sheet::Settings if i == 1 => return s.to_owned(),
        Sheet::Settings | Sheet::Advanced | Sheet::Add { .. } if s.starts_with("RAR ") => {
            return localized_engine(lang, s);
        }
        #[cfg(target_os = "linux")]
        Sheet::Test { .. } if i == 0 => return s.to_owned(),
        Sheet::Help if s.starts_with(Language::Chinese.text("help.backend")) => {
            if let Some((state, path)) =
                s[Language::Chinese.text("help.backend").len()..].split_once("  ")
            {
                return format!("{}{}  {path}", lang.text("help.backend"), lang.label(state));
            }
        }
        Sheet::Help if s.contains("  /  ") => {
            return s
                .split("  /  ")
                .map(|part| {
                    if let Some((key, menu)) = part.rsplit_once("   ") {
                        format!("{key}   {}", lang.label(menu))
                    } else {
                        lang.label(part).to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("  /  ");
        }
        _ => (),
    }
    if let Some(code) = extract_warning(s) {
        return lang.format("archive.extract_warning", &[("code", code)]);
    }
    if let Some(id) = s.strip_prefix("任务 ID  ") {
        return format!("{}  {id}", lang.text("queue.id"));
    }
    if let Some((key, rest)) = s.split_once(' ')
        && matches!(key, "目标" | "任务")
    {
        return format!("{} {rest}", lang.label(key));
    }
    for id in ["hint.source", "hint.cache"] {
        if let Some(rest) = s.strip_prefix(Language::Chinese.text(id)) {
            return format!("{}{rest}", lang.text(id));
        }
    }
    lang.label(s).to_owned()
}

fn localized_record(lang: Language, line: &str) -> String {
    if let Some((id, rest)) = line.split_once("  ")
        && id.starts_with('#')
        && let Some((title, tail)) = rest.split_once("    ")
    {
        return format!("{id}  {}    {tail}", localized_title(lang, title));
    }
    lang.label(line).to_owned()
}

fn localized_engine(lang: Language, s: &str) -> String {
    let Some((state, rest)) = s.split_once("  ·  ") else {
        return lang.label(s).into();
    };
    if state == Language::Chinese.text("rar.fail") {
        return format!("{}  ·  {}", lang.text("rar.fail"), lang.detail(rest));
    }
    // The middle fields contain an unmodified engine version and path.
    if state == Language::Chinese.text("rar.ok")
        && let Some((source, tail)) = rest.split_once("  ·  ")
        && let Some((raw, message)) = tail.rsplit_once("  ·  ")
    {
        return format!(
            "{}  ·  {}  ·  {raw}  ·  {}",
            lang.text("rar.ok"),
            lang.label(source),
            lang.label(message)
        );
    }
    format!("{}  ·  {rest}", lang.label(state))
}

fn localized_error(lang: Language, s: &str) -> String {
    if s.starts_with(Language::Chinese.text("rar.fail")) {
        return localized_engine(lang, s);
    }
    if let Some((message, path)) = s.split_once(" · ") {
        format!("{} · {path}", lang.detail(message))
    } else {
        lang.detail(s)
    }
}

// These adapters only consume the fixed parts of legacy in-memory summaries.
// Archive member names, paths, raw engine diagnostics and JSON remain opaque.
fn extract_warning(s: &str) -> Option<&str> {
    s.strip_prefix("包头警告 0x")?
        .strip_suffix("，请核对提取结果。")
}
fn localized_report(lang: Language, s: &str) -> String {
    if let Some(code) = extract_warning(s) {
        return lang.format("archive.extract_warning", &[("code", code)]);
    }
    if let Some((n, path)) = s.split_once(" 个来源 → ")
        && let Ok(n) = n.parse::<usize>()
    {
        return lang.format(
            "task.create",
            &[("sources", &lang.count("sources", n)), ("path", path)],
        );
    }
    if let Some((folders, files)) = s
        .strip_suffix(" 个文件")
        .and_then(|raw| raw.split_once(" 个文件夹    "))
        && let (Ok(folders), Ok(files)) = (folders.parse::<usize>(), files.parse::<usize>())
    {
        return format!(
            "{}    {}",
            lang.count("folders", folders),
            lang.count("files", files)
        );
    }
    if let Some(summary) = s.strip_prefix("完成 ") {
        let counts: Vec<&str> = summary.split_whitespace().collect();
        if let [done, "跳过", skipped, "改名", renamed, "失败", failed] = counts.as_slice()
            && [done, skipped, renamed, failed]
                .into_iter()
                .all(|v| v.parse::<usize>().is_ok())
        {
            return lang.format(
                "task.result",
                &[
                    ("done", done),
                    ("skipped", skipped),
                    ("renamed", renamed),
                    ("failed", failed),
                ],
            );
        }
    }
    if let Some(n) = s
        .strip_prefix("共 ")
        .and_then(|v| v.strip_suffix(" 个条目"))
        .and_then(|v| v.parse::<usize>().ok())
    {
        return lang.count("entries", n);
    }
    if let Some((prefix, raw)) = s.split_once("  ")
        && matches!(prefix, "失败" | "跳过" | "改名" | "新建父目录" | "请补齐")
    {
        return format!("{}  {raw}", lang.label(prefix));
    }
    if let Some(raw) = s.strip_prefix("实际方法 ") {
        return format!(
            "{} {}",
            lang.text("task.actual"),
            raw.split('，')
                .map(|v| {
                    if let Some(limit) = v.strip_prefix("字典上限 ") {
                        format!("{} {limit}", lang.text("task.dictionary"))
                    } else {
                        lang.label(v).to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(raw) = s.strip_prefix("完整性通过，包头警告 0x") {
        return lang.format("task.verify_ok", &[("warning", raw)]);
    }
    if s.starts_with('#') {
        return localized_record(lang, s);
    }
    localized_error(lang, s)
}

fn localized_detail(lang: Language, s: &str) -> String {
    if let Some((key, value)) = s.split_once("  ") {
        let value = match key {
            "状态" => value.split_once(" (").map_or_else(
                || lang.label(value).to_string(),
                |(name, code)| format!("{} ({code}", lang.label(name)),
            ),
            "尝试" => value
                .trim_start_matches("第 ")
                .trim_end_matches(" 次")
                .to_string(),
            "子项" => value.trim_end_matches(" 项").to_string(),
            "阶段" | "进度" | "错误" => lang.detail(value),
            _ if key.starts_with("子项 #") => {
                return format!(
                    "{} #{}  {}",
                    lang.text("queue.child"),
                    &key["子项 #".len()..],
                    lang.label(value)
                );
            }
            _ => value.to_string(),
        };
        format!("{}  {value}", lang.label(key))
    } else {
        lang.label(s).to_owned()
    }
}
