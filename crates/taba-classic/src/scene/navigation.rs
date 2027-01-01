use super::*;

impl Scene {
    pub(super) fn tab_strip(&mut self, ui: &Ui, y: i32, h: i32) {
        let u = self.unit;
        let count = ui.tab_count();
        let button = 4 * u;
        let max = ((self.w - button * 3) / (15 * u)).max(1) as usize;
        let overflow = count > max;
        let shown = count.min(max);
        let start = (ui.tab_index() + 1).saturating_sub(shown);
        let mut x = if overflow { button } else { 0 };
        let item_width = ((self.w - button - x * 2) / shown as i32).min(32 * u);
        self.put(0, y, self.w, h, Role::Bar, "", Target::Background, false);
        if overflow {
            self.put(
                0,
                y,
                button,
                h,
                Role::Button,
                "‹",
                Target::Command(Cmd::PrevTab),
                true,
            );
            self.put(
                self.w - 2 * button,
                y,
                button,
                h,
                Role::Button,
                "›",
                Target::Command(Cmd::NextTab),
                true,
            );
        }
        let titles = ui
            .tabs
            .order
            .iter()
            .map(|&id| ui.tab_title(id))
            .collect::<Vec<_>>();
        let close = 3 * u;
        for (i, &id) in ui.tabs.order.iter().enumerate().skip(start).take(shown) {
            let hot = ui.tab_id() == id;
            let width = ((item_width - close) / u - 5).max(2) as usize;
            let title = &titles[i];
            let label = if titles.iter().filter(|t| *t == title).count() > 1 {
                let path = ui.tab_components(id);
                let peers = ui
                    .tabs
                    .order
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| titles[*j] == *title)
                    .map(|(_, &other)| ui.tab_components(other))
                    .collect::<Vec<_>>();
                distinct_label(&path, &peers, width)
            } else {
                history_label(title, width)
            };
            let role = if hot { Role::Active } else { Role::Menu };
            let prefix = if hot && self.terminal { ">" } else { " " };
            self.put(
                x,
                y,
                item_width - close,
                h,
                role,
                format!("{prefix}{} {label}", i + 1),
                Target::Tab(id),
                false,
            );
            self.put(
                x + item_width - close,
                y,
                close,
                h,
                role,
                "×",
                Target::CloseTab(id),
                true,
            );
            x += item_width;
        }
        self.put(
            if overflow { self.w - button } else { x },
            y,
            button,
            h,
            Role::Button,
            "+",
            Target::Command(Cmd::NewTab),
            true,
        );
    }

    pub(super) fn breadcrumbs(&mut self, ui: &Ui, mut x: i32, y: i32, width: i32, h: i32) {
        let u = self.unit;
        let mut available = (width / u - 4).max(1) as usize;
        let mut parts = Vec::new();
        for (i, (name, p)) in ui.sidebar.branch.iter().enumerate().rev() {
            if available < 5 && !parts.is_empty() {
                break;
            }
            let marker = if i == 0 {
                ""
            } else if p.source == ui.browser.place().source
                && ui.browser.archive().is_some()
                && p.base.is_empty()
            {
                "» "
            } else {
                "› "
            };
            let padding = if self.terminal { 0 } else { 2 };
            if !parts.is_empty() && name.width() + marker.width() + 1 + padding > available {
                break;
            }
            let text = history_label(name, available.saturating_sub(marker.width() + 1 + padding));
            let label = format!("{marker}{text} ");
            let size = (label.width() + padding).min(available);
            available -= size;
            parts.push((i, label, size as i32 * u));
            if text != *name {
                break;
            }
        }
        for (i, name, w) in parts.into_iter().rev() {
            let target = if i + 1 == ui.sidebar.branch.len() {
                Target::Address
            } else {
                Target::Branch(i)
            };
            self.put(x, y, w, h, Role::Input, name, target, false);
            x += w;
        }
    }

    pub(super) fn tree(&mut self, ui: &mut Ui, width: i32, height: i32) {
        let start = self.list.y;
        let u = self.unit;
        let lang = ui.language();
        let sidebar = &mut ui.sidebar;
        self.put(
            0,
            start - height,
            width,
            height,
            Role::Head,
            lang.text("tabs.tree"),
            Target::Command(Cmd::Tree),
            true,
        );
        self.put(
            0,
            start,
            width,
            self.list.h,
            Role::Bar,
            "",
            Target::Background,
            false,
        );
        sidebar.page = ui.page;
        let top = sidebar.top.min(sidebar.len().saturating_sub(ui.page));
        sidebar.top = top;
        for (n, index) in (top..sidebar.len()).take(ui.page).enumerate() {
            let selected = index + 1 == sidebar.branch.len();
            let active = index == sidebar.cursor && ui.focus == Focus::Tree;
            let (level, name, mark) = if let Some((name, _)) = sidebar.branch.get(index) {
                (index, name.clone(), "▾")
            } else {
                let loc = &sidebar.descendants[index - sidebar.branch.len()];
                let name = if loc.base.is_empty() {
                    loc.source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    leaf(&loc.base).to_owned()
                };
                (sidebar.branch.len(), name, "›")
            };
            let indent = " ".repeat(level.saturating_sub(top).min(6));
            let cells = (width / u - 4).max(1) as usize;
            let label = history_label(&name, cells.saturating_sub(indent.len()));
            let role = if active {
                Role::Active
            } else if selected {
                Role::Marked
            } else {
                Role::Bar
            };
            self.put(
                0,
                start + n as i32 * self.row,
                width,
                self.row,
                role,
                format!(" {indent}{mark} {label}"),
                Target::TreeNode(index),
                false,
            );
        }
        self.put(
            width - if self.terminal { 1 } else { 5 },
            start - height,
            if self.terminal { 1 } else { 5 },
            self.list.h + height,
            Role::Divider,
            "",
            Target::TreeDivider,
            false,
        );
    }

    pub(super) fn completion_list(&mut self, ui: &Ui) {
        if ui.focus != Focus::Address || !ui.dialogs.is_empty() || ui.menu.is_some() {
            return;
        }
        let Some(address) = self
            .tiles
            .iter()
            .find(|t| t.target == Target::Address)
            .map(|t| t.area)
        else {
            return;
        };
        let width = (self.w - address.x).min(address.w.max(44 * self.unit));
        let count = ui.sidebar.matches.len();
        let shown = count.min(6);
        let start = (ui.sidebar.selected.unwrap_or(0) + 1).saturating_sub(shown);
        for (n, i) in (start..count).take(shown).enumerate() {
            let text = history_label(
                &ui.sidebar.matches[i],
                (width / self.unit - 2).max(2) as usize,
            );
            self.put(
                address.x,
                address.y + address.h + n as i32 * self.row,
                width,
                self.row,
                if ui.sidebar.selected == Some(i) {
                    Role::Active
                } else {
                    Role::Menu
                },
                format!(" {text}"),
                Target::Completion(i),
                false,
            );
        }
    }
}

fn distinct_label(path: &[String], peers: &[Vec<String>], width: usize) -> String {
    let shared = peers
        .iter()
        .filter(|other| other.as_slice() != path)
        .map(|other| {
            path.iter()
                .rev()
                .zip(other.iter().rev())
                .take_while(|(a, b)| a == b)
                .count()
        })
        .max()
        .unwrap_or(0);
    let suffix = &path[path.len().saturating_sub(shared + 1)..];
    let full = suffix.join("/");
    if shared < path.len() && full.width() <= width {
        return full;
    }
    let title = path.last().map(String::as_str).unwrap_or_default();
    if shared == 0 {
        return history_label(title, width);
    }
    if shared < path.len() {
        let compact = format!("{}/…/{title}", suffix[0]);
        if compact.width() <= width {
            return compact;
        }
    }
    let mut sources = peers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    sources.sort_unstable();
    sources.dedup();
    let marker = format!("#{}", sources.partition_point(|p| *p < path) + 1);
    if marker.len() + 1 >= width {
        return history_label(&marker, width);
    }
    format!(
        "{marker} {}",
        history_label(title, width - marker.len() - 1)
    )
}

#[test]
fn distinguish_sources() {
    for (left, right, title) in [
        ("alpha", "beta", "drivers.zip"),
        ("甲.zip", "乙.zip", "内包.zip"),
        ("a", "b", "测é.zip"),
    ] {
        let peers = [left, right].map(|name| {
            [name, "shared", "long-folder-name", title]
                .map(String::from)
                .to_vec()
        });
        for width in [7, 12, 21, 32] {
            let labels = peers.each_ref().map(|p| distinct_label(p, &peers, width));
            assert_ne!(labels[0], labels[1]);
            for (i, label) in labels.iter().enumerate() {
                assert!(label.width() <= width);
                if width >= 21 {
                    assert!(label.contains(&peers[i][0]) && label.ends_with(title));
                }
                assert_eq!(
                    *label,
                    distinct_label(&peers[i], &[peers[1].clone(), peers[0].clone()], width)
                );
            }
        }
    }
}
