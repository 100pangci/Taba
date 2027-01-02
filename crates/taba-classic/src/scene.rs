use crate::*;
mod edit_table;
mod navigation;
mod window;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
pub(crate) use window::Flow;

fn terminal_name(name: &str, width: usize) -> String {
    if name.width() > width
        && let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.ends_with(['/', '\\'])
        && !stem.is_empty()
        && !ext.contains(['/', '\\'])
        && (1..=10).contains(&ext.width())
        && width >= ext.width() + 5
    {
        let mut left = width - ext.width() - 2;
        let prefix = stem
            .graphemes(true)
            .take_while(|g| {
                if g.width() > left {
                    return false;
                }
                left -= g.width();
                true
            })
            .collect::<String>();
        return format!("{prefix}….{ext}");
    }
    name.to_owned()
}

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
        if let Some(d) = ui.dialogs.last_mut() {
            d.render_problem(lang);
        }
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
            small: t && (w < 57 || h < 15),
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
        ui.poll_sidebar();
        s.main(ui);
        if s.list.x > 0 {
            s.tree(ui, s.list.x, if t { 1 } else { 26 });
        }
        s.completion_list(ui);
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
        let tool = if t {
            1
        } else if ui.prefs.show_toolbar {
            58
        } else {
            0
        };
        let addr = if t { 1 } else { 32 };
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
        let action_w = if t && w < 80 { 9 } else { 10 * u };
        let menu_cells = MENUS
            .iter()
            .map(|id| lang.text(id).width() as i32)
            .sum::<i32>();
        let padding = (w - 2 * action_w - menu_cells) / MENUS.len() as i32;
        for (i, label) in MENUS.iter().enumerate() {
            let hot = ui.menu == Some(crate::Menu::Main(i))
                || (ui.focus == Focus::Menu && ui.menu.is_none() && ui.active == i);
            let title = lang.text(label);
            let width = if t && w < 80 {
                if menu_cells <= w - 2 * action_w {
                    title.width() as i32 + padding.min(2)
                } else {
                    (w - 2 * action_w) / MENUS.len() as i32
                }
            } else {
                (title.width() as i32 + 2).max(7) * u
            };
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
            w - 2 * action_w,
            y,
            action_w,
            bar,
            Menu,
            lang.text("menu.action"),
            Target::Command(Cmd::Actions),
            true,
        );
        self.put(
            w - action_w,
            y,
            action_w,
            bar,
            if ui.busy() || ui.nav.is_some() || ui.focus == Focus::Status {
                Active
            } else {
                Menu
            },
            if ui.busy() || ui.nav.is_some() {
                lang.text("nav.busy").to_owned()
            } else if !t {
                lang.text("nav.task").to_owned()
            } else {
                ui.prefs.bindings.hint("nav.taskkey").render(lang)
            },
            Target::Command(Cmd::Tasks),
            true,
        );
        y += bar;
        self.put(0, y, w, tool, Bar, "", Target::Background, false);
        x = if t { 0 } else { 5 };
        let toolw = if t { 10 } else { 76 };
        ui.visible_tools = 0;
        if tool > 0 {
            for (i, &cmd) in ui.toolbar().iter().enumerate() {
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
        }
        y += tool;
        if ui.tab_count() > 1 {
            self.tab_strip(ui, y, bar);
            y += bar;
        }
        self.put(0, y, w, addr, Bar, "", Target::Background, false);
        let seg = if t { 4 } else { 32 };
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
                String::new()
            },
            Target::Address,
            false,
        );
        if !editing {
            self.breadcrumbs(ui, x, y, edit_end - x - i32::from(t), addr);
        }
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
        let side = if ui.sidebar.visible {
            if ui.prefs.tree_width == 0 {
                (w / 4).min(32 * u)
            } else {
                (ui.prefs.tree_width.clamp(12, 64) as i32 * u).min(w / 3)
            }
        } else {
            0
        };
        let mark = if t { 5 } else { 32 };
        let sb = if t { 1 } else { 16 };
        let header = if t { 1 } else { 26 };
        let mut columns = vec![];
        let limit = if a { 6 } else { 4 };
        let mut hidden;
        x = side + mark;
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
                - side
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
            widths[0] = widths[0].min((w - side - mark - sb - 15 * u).max(8 * u));
        }
        let width = widths[..limit]
            .iter()
            .enumerate()
            .filter(|(i, _)| ui.prefs.visible[*i])
            .map(|(_, v)| v)
            .sum::<i32>();
        let max_offset = (width + side + mark + sb - w).max(0);
        if ui.focus == Focus::Header && ui.active < limit {
            let space = (w - side - mark - sb - widths[0]).max(0);
            let before = ui
                .prefs
                .column_order
                .into_iter()
                .skip(1)
                .take_while(|&i| i != ui.active)
                .filter(|&i| i < limit)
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
            side,
            y,
            mark,
            header,
            Head,
            if b.count() > 0 && b.count() == b.pos.marked.len() {
                "[x]"
            } else if !b.pos.marked.is_empty() {
                "[-]"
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
        for i in ui.prefs.column_order.into_iter().filter(|&i| i < limit) {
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
                format!(" {}{arrow}", lang.text(col.label_id())),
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
        let sh = if t { 1 } else { 24 };
        let footer = if t { 3 } else { sh };
        let available = (h - y - footer).max(1);
        let page = (available / r).max(1) as usize;
        if page != ui.page {
            // Follow a visible cursor across resizes, but preserve a viewport
            // deliberately scrolled away from it.
            let top = b.pos.top.min((b.count() + 1).saturating_sub(ui.page));
            if (top..top + ui.page).contains(&b.pos.cursor) {
                ui.browser.ensure_visible(page);
            }
            ui.page = page;
        }
        let b = &ui.browser;
        self.list = Rect {
            x: side,
            y,
            w: w - side,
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
            self.put(side, py, w - sb - side, r, bg, "", Target::Row(pos), false);
            let prefix = if !t {
                ""
            } else if current {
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
                side,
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
                    if t && !folder {
                        format!(
                            "{symbol} {}",
                            terminal_name(&name, (cw - 2).max(0) as usize)
                        )
                    } else if t {
                        format!("{symbol} {name}")
                    } else {
                        name
                    }
                } else {
                    row.map(|v| {
                        let value = if i == 2 {
                            v.kind_in(lang)
                        } else {
                            v.value(COLUMNS[i])
                        };
                        format!(" {value}")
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
        if b.count() == 0 && ui.page > 1 && ui.nav.is_none() && ui.message.is_empty() {
            let id = if b.view.location.filter.is_some() {
                "nav.no_results"
            } else {
                "error.empty"
            };
            self.put(
                side + mark,
                y + r,
                w - side - mark - sb,
                r,
                Muted,
                lang.text(id),
                Target::Background,
                false,
            );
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
        if !ui.prefs.status_counts || !ui.prefs.status_size || !ui.prefs.status_position {
            let mut details = Vec::new();
            if t || count > 0 {
                details.push(lang.format("menu.scope", &[("count", &count.to_string())]));
            }
            if ui.prefs.status_counts {
                details.push(lang.count("folders", b.view.dirs));
                details.push(lang.count("files", b.view.files));
            }
            if ui.prefs.status_size {
                if count > 0 {
                    details.push(ui.selected_size_label());
                }
                details.push(if b.view.unknown_sizes {
                    "–".into()
                } else {
                    size(b.view.bytes)
                });
            }
            if ui.prefs.status_position {
                details.push(format!("{}/{}", b.pos.cursor, b.count()));
            }
            status = details.join("   ");
        }
        if t && status.width() > w as usize {
            status = status.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        let stats_width = if t || compact {
            w
        } else {
            ((status.width() as i32 + 2) * u).min(w / 2)
        };
        self.put(
            0,
            y,
            stats_width,
            sh,
            Status,
            status,
            Target::Background,
            false,
        );
        if t {
            y += sh;
        }
        if compact {
            return;
        }
        let address_edit =
            t && ui.focus == Focus::Address && ui.dialogs.is_empty() && ui.menu.is_none();
        let message = if address_edit {
            lang.text("nav.edit").into()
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
        } else if ui.transferring(None)
            && let Some(p) = ui.progress()
        {
            lang.format(
                "transfer.progress",
                &[
                    ("tasks", &ui.shortcut(Cmd::Tasks)),
                    ("stage", p.localized_stage(lang)),
                    ("bytes", &size(p.bytes)),
                ],
            )
        } else if ui.busy() {
            lang.text("nav.running").into()
        } else if let Some(n) = &ui.nav {
            let p = n.control.snapshot();
            if t {
                format!(
                    "{}   {}  ·  {}  {}",
                    lang.text("nav.read"),
                    p.localized_stage(lang),
                    lang.text("task.progress_link"),
                    ui.shortcut(Cmd::Tasks)
                )
            } else {
                format!("{}   {}", lang.text("nav.read"), p.localized_stage(lang))
            }
        } else if !ui.message.is_empty() {
            ui.message.clone()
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
                lang.text("nav.mouse")
            } else {
                lang.text("nav.keyboard")
            })
            .into()
        } else {
            String::new()
        };
        let hint_x = if t { 0 } else { stats_width };
        self.put(
            hint_x,
            y,
            w - hint_x,
            sh,
            Hint,
            format!(" {message}"),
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
                let label = if ui.custom_key(cmd) {
                    format!("{} {}", ui.shortcut(cmd), cmd.localized(lang))
                } else {
                    cmd.footer(lang)
                };
                let start = i as i32 * w / count;
                let width = (i as i32 + 1) * w / count - start;
                let label = if label.width() + usize::from(disabled) > width as usize
                    && !ui.shortcut(cmd).is_empty()
                {
                    ui.shortcut(cmd)
                } else {
                    label
                };
                self.put(
                    start,
                    y,
                    width,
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
                    .unwrap_or_else(|| ui.shortcut(*cmd));
                ui.menu_label(menu, *cmd).width() + right.width() + 8
            })
            .max()
            .unwrap_or(0)
            .clamp(24, 68);
        let w = (if self.terminal { 42 } else { columns as i32 } * u).min(self.w);
        let rows = commands.len().min((self.h / r - 1).max(1) as usize);
        let first = ui
            .menu_item
            .saturating_sub(rows / 2)
            .min(commands.len() - rows);
        let h = (rows as i32 + 1) * r;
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
        for (i, cmd) in commands.iter().enumerate().skip(first).take(rows) {
            let why = &ui.menu_reasons[i];
            let hot = i == ui.menu_item;
            let hint = if menu == Menu::Context && *cmd == Cmd::Actions {
                String::new()
            } else {
                ui.shortcut(*cmd)
            };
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
                if why.is_some() && menu == Menu::Context {
                    ""
                } else {
                    why.as_deref().unwrap_or(&hint)
                }
            );
            self.put(
                x,
                y + (i - first) as i32 * r,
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
        if rows < commands.len() {
            status = format!("{}/{}  ↑↓  {}", ui.menu_item + 1, commands.len(), status);
        }
        if let Some(Some(reason)) = ui.menu_reasons.get(ui.menu_item) {
            status = format!(" {reason}");
        }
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
        let snapshot = ui.progress();
        let pause_blocked = snapshot
            .as_ref()
            .is_some_and(|p| p.pause_reason().is_some());
        let phase = snapshot.map(|p| p.phase);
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
            d.messages.clear();
            d.lines.clear();
            d.message(Message::text("task.commit"));
        }
        let (t, u) = (self.terminal, self.unit);
        let default_row = if t {
            1
        } else if matches!(d.sheet, Sheet::Add { .. } | Sheet::SetPassword) {
            37
        } else {
            31
        };
        let line = if t { 1 } else { 23 };
        let top = if t { 1 } else { 36 };
        let inset = if t { 2 } else { 18 };
        let gap = if t { 1 } else { 12 };
        let viewing = d.viewer.is_some();
        let picture = d.viewer.as_ref().is_some_and(|p| p.picture());
        let table = d.edit_table().is_some();
        let extent = d.extent.filter(|_| !t);
        let height = extent.map_or(self.h, |(_, h)| self.h.min(h + 2 * gap));
        let w = (if let Some((width, _)) = extent {
            width.min(self.w - 2 * gap)
        } else if viewing || table {
            if t { self.w - 2 } else { self.w.min(1500) - 36 }
        } else if t {
            self.w.min(88) - 4
        } else {
            self.w.min(740) - 36
        })
        .max(30);
        let x = (self.w - w) / 2;
        let inner = w - inset * 2;
        let directory = matches!(d.sheet, Sheet::Directory { .. });
        let records = d.selectable_records();
        let history = matches!(d.sheet, Sheet::History | Sheet::Destinations(_));
        let inline = if t {
            0
        } else {
            d.fields
                .iter()
                .filter(|f| matches!(f.value, Value::Link(Button::Browse | Button::ChooseFile)))
                .count() as i32
        };
        let packing = matches!(d.sheet, Sheet::Add { .. });
        let paired = packing && !t && inner >= 630 && d.pack_page == 0;
        let inline = if packing && d.pack_page != 0 {
            0
        } else {
            inline
        };
        let nf = d.fields.iter().filter(|f| d.visible_field(f)).count() as i32
            - inline
            - if paired {
                2 + i32::from(
                    d.fields
                        .iter()
                        .any(|f| f.id == "unit" && d.visible_field(f)),
                )
            } else {
                0
            };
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
            let spare = height - top - gap * 4 - line * 3 - 12;
            default_row.min((spare / (nf + button_rows)).max(22))
        };
        // Never put confirmation, cancellation or errors below the viewport.
        // Scroll the field rows separately from the preview and help text.
        let section_gap = if !t && packing && height >= 500 { 8 } else { 0 };
        let chrome = if packing {
            r + section_gap * if d.pack_page == 0 { 3 } else { 1 }
        } else {
            0
        } + top
            + gap * 2
            + line
            + r * button_rows
            + if t { 1 } else { 12 };
        let capacity = ((height - 2 * gap - chrome - 2 * line) / r).max(1);
        let all_rows = nf;
        let nf = all_rows.min(capacity);
        d.layout_fields(t, nf as usize, paired);
        let fixed = chrome + nf * r;
        let max_lines = ((height - 2 * gap - fixed) / line).max(1) as usize;
        // Translate complete semantic lines before wrapping. Otherwise a long
        // source path can displace the scope, and wrapping a progress report
        // can leave stale fragments of the previous language on screen.
        let width = if t {
            (inner - 4).min(66)
        } else {
            ((inner - 36) / 8).min(75)
        }
        .max(1) as usize;
        let window = d.windowed().then(|| d.page(lang, width, max_lines));
        let mut comparison = None;
        let mut progress_row = None;
        let rendered;
        let lines = if let Some(page) = &window {
            &page.lines
        } else if directory || records || matches!(d.sheet, Sheet::Preview | Sheet::Delete { .. }) {
            &d.lines
        } else {
            let paired_at = d.conflict_start().filter(|_| !t && inner >= 580);
            let mut row = 0;
            rendered = d
                .lines
                .iter()
                .enumerate()
                .filter(|(i, _)| !packing || t || d.pack_page == 2 || d.space_row() != Some(*i))
                .flat_map(|(i, line)| {
                    let translated = localized_line(lang, d, i, line);
                    if matches!(d.sheet, Sheet::Progress) && i == 2 {
                        progress_row = Some(row);
                    }
                    if (packing && i == 0 || matches!(d.sheet, Sheet::Progress) && i == 1)
                        && translated.width() > width
                    {
                        return vec![history_label(&translated, width)];
                    }
                    if let Some(start) = paired_at
                        && (start..start + 4).contains(&i)
                    {
                        if i != start {
                            return Vec::new();
                        }
                        let cell_width = ((inner - 40) / 18).max(1) as usize;
                        let mut pairs = Vec::new();
                        for offset in 0..2 {
                            let column = |idx| {
                                wrap_label(&localized_line(lang, d, idx, &d.lines[idx]), cell_width)
                            };
                            let mut a = column(start + offset);
                            let mut b = column(start + 2 + offset);
                            let n = a.len().max(b.len());
                            a.resize(n, String::new());
                            b.resize(n, String::new());
                            pairs.extend(a.into_iter().zip(b));
                        }
                        let blank = vec![String::new(); pairs.len()];
                        comparison = Some((row, pairs));
                        return blank;
                    }
                    let parts = if translated.width() > width {
                        wrap_label(&translated, width)
                    } else {
                        vec![translated]
                    };
                    row += parts.len();
                    parts
                })
                .collect::<Vec<_>>();
            &rendered
        };
        d.display_lines = window.as_ref().map_or(lines.len(), |p| p.total);
        ui.dialog_page = max_lines;
        let count = if picture {
            max_lines
        } else if directory {
            max_lines.min(13)
        } else {
            lines.len().min(max_lines)
        };
        let h = (fixed + line * count as i32).max(if extent.is_some() {
            height - 2 * gap
        } else {
            0
        });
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
        let pages = [
            "pack.general",
            "pack.advanced",
            "compact.pack.files",
            "pack.backup",
            "compact.pack.time",
            "pack.comment",
        ];
        let title = if matches!(d.sheet, Sheet::Settings) && !t {
            let group = match d.fields.get(d.focus).map(|f| f.id) {
                Some("theme" | "language") => "settings.group_theme",
                Some("binding_cmd" | "binding_key" | "binding_op") => "key.command",
                Some(
                    "start_tree" | "remember_directory" | "viewer_wrap" | "external_editor"
                    | "task_order",
                ) => "settings.group_session",
                Some("settings_file" | "settings_query" | "settings_action") => {
                    "settings.operation"
                }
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
                .map_or_else(|| d.title.clone(), |m| m.render(lang))
        };
        let title = if t && packing {
            let page = format!(
                "{} {}/{} · Esc",
                lang.text(pages[d.pack_page]),
                d.pack_page + 1,
                pages.len()
            );
            if (title.width() + page.width() + 20) as i32 <= w {
                format!("{title} · {page}")
            } else {
                page
            }
        } else {
            title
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
        if all_rows > nf {
            for (direction, arrow, offset, enabled) in [
                (-1, "↑", 14, d.first_field_row > 0),
                (
                    1,
                    "↓",
                    10,
                    d.first_field_row + (nf as usize) < all_rows as usize,
                ),
            ] {
                self.put(
                    x + w - offset * u,
                    y,
                    4 * u,
                    top,
                    if enabled { Role::Button } else { Role::Off },
                    arrow,
                    if enabled {
                        Target::FieldPage(direction)
                    } else {
                        Target::Popup
                    },
                    true,
                );
            }
        }
        let left = x + inset;
        let mut py = y + top + gap;
        let mut field_y = py
            + if directory || table {
                0
            } else {
                count as i32 * line
            };
        if directory || records {
            py += nf * r;
            if d.chosen < d.top {
                d.top = d.chosen
            }
            if d.chosen >= d.top + count {
                d.top = d.chosen + 1 - count
            }
        }
        let skip = if window.is_some() {
            0
        } else {
            d.top = d.top.min(lines.len().saturating_sub(count));
            d.top
        };
        self.modal_content = Rect {
            x: left,
            y: py,
            w: inner,
            h: line * count as i32,
        };
        let scroll = window.as_ref().map_or(lines.len() > count, |p| p.scroll);
        for (i, s) in lines
            .iter()
            .enumerate()
            .skip(skip)
            .take(if picture { 0 } else { count })
        {
            if let Some((start, pairs)) = &comparison
                && let Some((a, b)) = i.checked_sub(*start).and_then(|idx| pairs.get(idx))
            {
                let w = (inner - 12 - if scroll { 3 * u } else { 0 }) / 2;
                for (x, label) in [(left, a), (left + w + 12, b)] {
                    self.put(
                        x,
                        py,
                        w,
                        line,
                        Role::Text,
                        label.clone(),
                        Target::Popup,
                        false,
                    );
                }
                py += line;
                continue;
            }
            if table
                && self.edit_row(
                    d,
                    lang,
                    i,
                    Rect {
                        x: left,
                        y: py,
                        w: inner - if scroll { 3 * u } else { 0 },
                        h: line,
                    },
                )
            {
                py += line;
                continue;
            }
            let selected = (directory || records) && d.chosen == i;
            let role = if selected {
                Role::Active
            } else if progress_row == Some(i) {
                Role::Progress
            } else {
                Role::Text
            };
            let label = if let Some(panel) = &d.viewer {
                panel.line(&localized_line(lang, d, i, s))
            } else if history {
                let units = (inner / u - if scroll { 3 } else { 0 } - 2).max(1) as usize;
                format!(
                    "{} {}",
                    if selected { ">" } else { " " },
                    history_label(s, units)
                )
            } else if matches!(d.sheet, Sheet::Delete { .. }) {
                d.translated(i, lang).unwrap_or_else(|| s.clone())
            } else if directory || records {
                let text = if records {
                    localized_line(lang, d, i, s)
                } else if matches!(&d.sheet, Sheet::Directory { dir, .. } if dir.as_os_str().is_empty())
                {
                    lang.text(s).to_owned()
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
                if packing && i == 0 {
                    Target::PackHelp
                } else if directory
                    || (records
                        && d.queue_range
                            .as_ref()
                            .is_none_or(|range| range.contains(&i)))
                {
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
        if packing {
            let width = inner / 6;
            for (i, key) in pages.iter().enumerate() {
                let role = if i == d.pack_page {
                    if t { Role::Active } else { Role::Head }
                } else if i >= 4 {
                    Role::Off
                } else {
                    Role::Button
                };
                self.put(
                    left + i as i32 * width,
                    field_y,
                    width,
                    r,
                    role,
                    if !t && i == d.pack_page {
                        format!("• {}", lang.text(key))
                    } else {
                        lang.text(key).to_owned()
                    },
                    Target::PackPage(i),
                    true,
                );
            }
            field_y += r + section_gap;
        }
        let inline_save = paired && all_rows == nf;
        let mut dropdown = None;
        for (i, f) in d.fields.iter().enumerate() {
            if !(d.first_field_row..d.first_field_row + nf as usize).contains(&d.field_rows[i]) {
                continue;
            }
            if packing && d.pack_page == 0 && matches!(f.id, "format" | "set_password") {
                field_y += section_gap;
            }
            let second = paired && matches!(f.id, "level" | "advanced" | "unit");
            let half = paired
                && matches!(
                    f.id,
                    "format" | "level" | "advanced" | "method" | "volume" | "unit"
                );
            let inner = if half { (inner - 12) / 2 } else { inner };
            let left = if second { left + inner + 12 } else { left };
            if second {
                field_y -= r;
            }
            let mut value = f.render(d.show);
            let visible_label;
            let field_label = match (&d.sheet, f.id) {
                (Sheet::Layout, "visible") => {
                    let column = &f.label;
                    visible_label = lang.format("settings.show", &[("column", lang.text(column))]);
                    &visible_label
                }
                (_, "background" | "theme" | "language")
                    if matches!(
                        f.label.as_str(),
                        "form.bg" | "theme.label" | "language.label"
                    ) =>
                {
                    let id = match f.label.as_str() {
                        "theme.label" => "theme.label",
                        "language.label" => "language.label",
                        _ => "form.bg",
                    };
                    visible_label = ui.prefs.bindings.hint(id).render(lang);
                    &visible_label
                }
                (Sheet::Settings, "rar") => lang.text("settings.engine_short"),
                (Sheet::Settings, "recovery") => lang.text("settings.recovery_short"),
                _ => lang.text(&f.label),
            };
            {
                match &f.value {
                    Value::Option(items, n) if f.id != "preset" || *n == 0 => {
                        value = format!("‹ {} ›", f.choice_label(lang, *n, &items[*n]))
                    }
                    Value::Check(v) => {
                        value = format!("[{}] {field_label}", if *v { "x" } else { " " })
                    }
                    Value::Line(s) if f.id == "method" => {
                        value = if paired && s == "form.deflate" {
                            "Deflate".to_owned()
                        } else {
                            lang.text(s).to_owned()
                        }
                    }
                    Value::Link(b) => value = lang.text(b.label_id()).into(),
                    _ => (),
                }
            }
            if packing && f.id == "advanced" {
                value = lang
                    .text(if d.pack_page == 1 {
                        "pack.unavailable_options"
                    } else {
                        "pack.more"
                    })
                    .into();
            }
            if packing
                && f.id == "set_password"
                && d.advanced.iter().any(|field| {
                    field.id == "pass"
                        && matches!(&field.value,Value::Edit(ed) if !ed.text.is_empty())
                })
            {
                value.push_str(" ✓");
            }
            let hot = d.focus == i;
            let target = Target::Field(i);
            if !t && let Value::Link(btn @ (Button::Browse | Button::ChooseFile)) = f.value {
                let tail = if btn == Button::ChooseFile { 1 } else { inline };
                self.put(
                    left + inner - tail * 88,
                    field_y - r + 1,
                    86,
                    if packing { r - 7 } else { r - 2 },
                    if hot { Role::Active } else { Role::Button },
                    value,
                    target,
                    true,
                );
                continue;
            }
            let right = if f.id == d.browse_key { inline * 88 } else { 0 };
            let fh = if t {
                1
            } else if packing || matches!(d.sheet, Sheet::SetPassword) {
                r - 7
            } else {
                r - 2
            };
            let fy = if t { field_y } else { field_y + 1 };
            if let Some(why) = f.disabled {
                let repeated = d.fields[..i]
                    .iter()
                    .any(|prev| d.visible_field(prev) && prev.disabled == Some(why));
                let why = lang.text(why);
                let label = match f.value {
                    _ if repeated => format!("– {field_label}"),
                    Value::Option(_, _) => format!("– {field_label}  {value}  ·  {why}"),
                    _ => format!("– {field_label}  ·  {why}"),
                };
                self.put(left, fy, inner, fh, Role::Off, label, target, false);
                field_y += r;
                continue;
            }
            let field_width = if !t && matches!(d.sheet, Sheet::Settings) {
                (26 * u).min(inner / 3)
            } else if lang != Language::Chinese {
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
                        dropdown =
                            Some((field_y + r, opts, d.option_cursor, field_width, left, inner))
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
                            f.choice_label(lang, *n, &items[*n]).to_owned()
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
            let action = if inline_save && f.id == "preset" {
                let label = lang.text(Button::SavePreset.label_id());
                Some((
                    (label.width() as i32 * u + 32).min(inner / 3),
                    Target::Button(Button::SavePreset),
                    label,
                ))
            } else if matches!(f.value, Value::Edit(ref ed) if !ed.text.is_empty())
                && (!packing || f.id == "name")
            {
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
            let indent = if !t && !paired && matches!(f.value, Value::Link(Button::Advanced)) {
                field_width
            } else {
                label_width
            };
            let ctrl_gap = if !t && aw > 0 { 3 } else { 0 };
            self.put(
                left + indent,
                fy,
                if packing && !t && matches!(f.value, Value::Link(_)) {
                    (inner - indent).min((value.width() as i32 * u + 36).max(140))
                } else {
                    inner - indent - aw - right - ctrl_gap
                },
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
                    if inline_save && f.id == "preset" && d.button() == Some(Button::SavePreset) {
                        Role::Active
                    } else {
                        Role::Button
                    },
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
        } else if let Some(hint) = d.name_hint(lang) {
            history_label(&hint, (inner / u - 3).max(1) as usize)
        } else if packing {
            let format = actions::writer_name(actions::format_and_level(d).0);
            let detail = match d
                .pack_preview
                .as_ref()
                .and_then(|state| state.result.as_ref())
            {
                Some(Ok((count, names))) => {
                    let mut summary = lang.format("pack.count", &[("count", &count.to_string())]);
                    if d.pack_page == 2 {
                        summary.push_str("  ");
                        summary.push_str(&names.join(" · "));
                        if *count > names.len() {
                            summary.push('…');
                        }
                    }
                    summary
                }
                Some(Err(e)) => Message::error(e.clone()).render(lang),
                None => lang.text("task.wait_scope").to_string(),
            };
            let mut status = format!("{format}  ·  {detail}");
            if !t
                && d.pack_page != 2
                && let Some(space) = d.space_row().and_then(|i| d.translated(i, lang))
            {
                status.push_str("    ");
                status.push_str(&space);
            }
            status
        } else if let Some(panel) = &d.viewer {
            panel.status(lang)
        } else if history {
            format!(
                "{}/{}   {}",
                d.chosen + 1,
                lines.len(),
                lang.text("nav.history_hint")
            )
        } else if let Some(status) = d.table_hint(lang) {
            status
        } else if records {
            format!(
                "{}/{}    {}",
                d.chosen + 1 - d.scroll_first(),
                d.queue_range
                    .as_ref()
                    .map_or(lines.len(), |range| range.len()),
                lang.text("task.choose")
            )
        } else if directory && ui.picker_job.is_some() {
            lang.text("nav.directory_loading").into()
        } else if directory {
            lang.text("hint.browse").into()
        } else if scroll {
            format!(
                "{}–{} / {}  ·  {}",
                d.top + 1,
                window
                    .as_ref()
                    .map_or((d.top + count).min(lines.len()), |p| p.last + 1),
                d.display_lines,
                lang.text("nav.scroll")
            )
        } else if let Sheet::Repair(source) = &d.sheet
            && source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("rev"))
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
            ui.prefs
                .bindings
                .hint(match id {
                    "rar" => "settings.engine_hint",
                    "theme" => "settings.theme_hint",
                    _ => "settings.language_hint",
                })
                .render(lang)
        } else if t && !d.fields.is_empty() {
            lang.text("hint.dialog").into()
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
            status,
            Target::Popup,
            false,
        );
        if t && d.error.is_empty()
            && d.get("rename_to").is_empty()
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
        if packing && !t && per_row as i32 * min_button + 86 <= inner {
            self.put(
                left,
                btn_y,
                78,
                r - 2,
                Role::Button,
                lang.text("compact.pack.help"),
                Target::PackHelp,
                true,
            );
        }
        let mut bx = x + w - inset;
        let manager = matches!(d.sheet, Sheet::Tasks | Sheet::QueueActions { .. });
        for (i, &b) in d.buttons.iter().enumerate().rev() {
            if inline_save && b == Button::SavePreset {
                continue;
            }
            if (i + 1).is_multiple_of(per_row) {
                bx = x + w - inset;
            }
            let enabled = (manager || (b.enabled(phase) && !(pause_blocked && b == Button::Pause)))
                && (b != Button::Apply || d.can_apply_smart())
                && (b != Button::Ok || d.range_ready())
                && d.viewer.as_ref().is_none_or(|p| p.enabled(b));
            let is_focused = enabled && d.focus == d.fields.len() + i;
            let mut label = b.label_id();
            if b == Button::Rename && !d.get("rename_to").is_empty() {
                label = "cmd.Rename";
            }
            if b == Button::OpenFolder && d.delivery.is_some() {
                label = "extract.open";
            }
            if b == Button::Go && matches!(d.sheet, Sheet::Destinations(_)) {
                label = "cmd.Tree";
            }
            if b == Button::Roots && matches!(d.sheet, Sheet::Extract { .. }) {
                label = "extract.places";
            }
            if b == Button::ViewHex
                && let Some(panel) = d.viewer.as_ref()
            {
                label = panel.toggle_label();
            }
            if b == Button::Quit && phase == Some(Phase::Commit) {
                label = "form.finish_exit";
            }
            if !enabled && t && !viewing {
                label = if b == Button::Ok {
                    "form.disabled_ok"
                } else if b == Button::Cancel {
                    "form.disabled_cancel"
                } else {
                    "form.disabled_pause"
                };
            }
            if b == Button::Pause && matches!(phase, Some(Phase::Paused | Phase::Pausing)) {
                label = "button.resume"
            }
            if b == Button::Ok
                && matches!(
                    d.sheet,
                    Sheet::Help
                        | Sheet::Message
                        | Sheet::QueueDetails { .. }
                        | Sheet::Preview
                        | Sheet::Hashes
                        | Sheet::Details
                        | Sheet::Tasks
                )
            {
                label = "button.close"
            }
            if b == Button::Ok && history {
                label = "button.insert";
            }
            if b == Button::Close && matches!(d.sheet, Sheet::Exit) {
                label = "button.back"
            }
            if matches!(d.sheet, Sheet::ReviewExit) {
                label = match b {
                    Button::Quit => "button.yes",
                    Button::Close => "button.hide",
                    _ => label,
                };
            }
            if b == Button::Details && matches!(d.sheet, Sheet::Batch { .. }) {
                label = "batch.edit";
            }
            if matches!(d.sheet, Sheet::Tasks) {
                label = match b {
                    Button::Advanced if ui.queue_manager_open => "queue.history",
                    Button::Advanced => "queue.manage",
                    Button::ViewOptions => "queue.actions",
                    _ => label,
                };
            }
            if matches!(d.sheet, Sheet::QueueActions { .. }) {
                label = match b {
                    Button::Close => "button.close",
                    Button::Advanced => "queue.sort",
                    Button::Inspect => "queue.limit",
                    Button::Reopen => "queue.completion",
                    Button::SaveCopy => "queue.export",
                    Button::Later => "queue.disarm",
                    _ => label,
                };
            }
            if b == Button::Confirm && matches!(d.sheet, Sheet::QueueClear { .. }) {
                label = "form.confirm_clear";
            }
            if b == Button::Confirm && matches!(d.sheet, Sheet::QueueRetry { .. }) {
                label = "form.confirm_retry";
            }
            if b == Button::Close
                && matches!(d.sheet, Sheet::ConfirmOverwrite | Sheet::BatchOverwrite)
            {
                label = "button.edit"
            }
            let label = if !t && b == Button::Ok {
                match d.sheet {
                    Sheet::Add { .. } => lang.text("action.create"),
                    Sheet::Extract { .. } => lang.text("action.extract"),
                    Sheet::Repair(_) => lang.text("action.repair"),
                    Sheet::Salvage(_) => lang.text("salvage.title"),
                    Sheet::Settings => lang.text("action.save"),
                    Sheet::Find => lang.text("action.find"),
                    Sheet::Open => lang.text("action.open"),
                    #[cfg(any(windows, target_os = "linux"))]
                    Sheet::Test { .. } => lang.text("action.test"),
                    _ => lang.text(label),
                }
            } else {
                lang.text(label)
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
            } else if (b == Button::Ok
                || (b == Button::Apply && matches!(d.sheet, Sheet::Packing(_))))
                && d.button().is_none()
            {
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
        if !t {
            self.put(
                x + w - 16,
                bottom - 16,
                16,
                16,
                Role::Muted,
                "◢",
                Target::ResizeDialog,
                true,
            );
        }
        if let Some((y, options, selected, indent, left, inner)) = dropdown {
            self.tiles.iter_mut().for_each(|v| v.target = Target::Popup);
            let rows = options.len().min((self.h / r).max(1) as usize);
            let first = (selected + 1).saturating_sub(rows);
            let y = y.min(self.h - rows as i32 * r).max(0);
            for (i, label) in options.iter().enumerate().skip(first).take(rows) {
                let label = d.fields[d.focus].choice_label(lang, i, label);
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

pub(crate) fn localized_line(lang: Language, d: &Dialog, i: usize, s: &str) -> String {
    if let Some(translated) = d.translated(i, lang) {
        return translated;
    }
    s.to_owned()
}
