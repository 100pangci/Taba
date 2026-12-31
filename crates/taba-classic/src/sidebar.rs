//! Build the visible branch from the current address. Looking up children
//! and address matches goes through the same bounded readers as navigation.
use crate::*;
use std::time::Duration;

struct Pending<T> {
    control: Control,
    reply: mpsc::Receiver<Result<Vec<T>>>,
}
impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.control.cancel()
    }
}

#[derive(Default)]
pub(super) struct Sidebar {
    pub visible: bool,
    pub branch: Vec<(String, Place)>,
    pub descendants: Vec<Place>,
    pub top: usize,
    pub cursor: usize,
    pub page: usize,
    pub matches: Vec<String>,
    generation: Option<u64>,
    folders: Option<Pending<Place>>,
    lookup: Option<Pending<String>>,
    after: Option<Instant>,
    wanted: String,
    typed: String,
    typed_at: Option<Instant>,
    pub selected: Option<usize>,
}

impl Sidebar {
    pub fn len(&self) -> usize {
        self.branch.len() + self.descendants.len()
    }

    fn stop_completion(&mut self) {
        self.after = None;
        self.lookup = None;
        self.wanted.clear();
        self.matches.clear();
        self.selected = None;
    }

    fn visible_cursor(&mut self) {
        self.cursor = self.cursor.min(self.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.page.max(1)));
    }
}

fn path_branch(place: &Place, archive: bool) -> Vec<(String, Place)> {
    let mut result = Vec::new();
    for path in place.source.ancestors().take(64) {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        result.push((name.into_owned(), Place::disk(path)));
    }
    result.reverse();
    if archive {
        let mut current = Place::disk(&place.source);
        for component in place.chain.iter().chain([&place.base]) {
            let mut parts = component.split('/').filter(|v| !v.is_empty()).peekable();
            while let Some(name) = parts.next() {
                current.base = join_entry(&current.base, name);
                if parts.peek().is_none() && current.chain.len() < place.chain.len() {
                    current.chain.push(std::mem::take(&mut current.base));
                }
                result.push((name.to_owned(), current.clone()));
            }
        }
    }
    result
}

impl Ui {
    pub(super) fn stop_suggestions(&mut self) {
        let visible = self.sidebar.visible;
        self.sidebar = Sidebar {
            visible,
            ..Default::default()
        };
    }
    pub(super) fn toggle_tree(&mut self) {
        self.sidebar.visible = !self.sidebar.visible;
        self.sidebar.generation = None;
        self.sidebar.folders = None;
        self.focus = if self.sidebar.visible {
            Focus::Tree
        } else {
            Focus::List
        };
        self.invalidate_input();
        self.poll_sidebar();
    }
    pub(super) fn visit_tree(&mut self, index: usize) {
        let Some(p) = self
            .sidebar
            .branch
            .get(index)
            .map(|v| &v.1)
            .or_else(|| {
                self.sidebar
                    .descendants
                    .get(index.saturating_sub(self.sidebar.branch.len()))
            })
            .cloned()
        else {
            return;
        };
        self.focus = Focus::List;
        self.navigate(p.into(), Travel::Visit, None);
    }
    pub(super) fn tree_key(&mut self, key: &str) -> bool {
        let s = &mut self.sidebar;
        let step = s.page.max(1);
        match key {
            "home" => s.cursor = 0,
            "end" => s.cursor = s.len().saturating_sub(1),
            "up" => s.cursor = s.cursor.saturating_sub(1),
            "down" => s.cursor += 1,
            "pageup" => s.cursor = s.cursor.saturating_sub(step),
            "pagedown" => s.cursor = s.cursor.saturating_add(step),
            "left" => s.cursor = s.branch.len().saturating_sub(2),
            "right" | "enter" | "space" => {
                let i = s.cursor;
                self.visit_tree(i);
                return true;
            }
            "tab" | "shift-tab" | "escape" => {
                self.focus = Focus::List;
                return true;
            }
            _ => return false,
        }
        s.visible_cursor();
        true
    }

    pub(super) fn type_to_locate(&mut self, text: &str, now: Instant) {
        if text.chars().count() != 1 || text.chars().any(char::is_control) {
            return;
        }
        let s = &mut self.sidebar;
        if s.typed_at
            .is_none_or(|t| now.saturating_duration_since(t) > Duration::from_millis(900))
        {
            s.typed.clear();
        }
        s.typed_at = Some(now);
        if s.typed.len() < 256 {
            s.typed.push_str(text)
        }
        if let Some(pos) = self.browser.locate_prefix(&s.typed) {
            self.browser.cursor(pos, false);
            self.browser.ensure_visible(self.page);
        }
        self.message = format!(
            "{} · {}",
            self.language().text("cmd.Locate"),
            self.sidebar.typed
        );
        self.dirty = true;
    }

    pub(super) fn address_changed(&mut self, immediate: bool) {
        let s = &mut self.sidebar;
        if self.focus != Focus::Address || !self.dialogs.is_empty() {
            return;
        }
        s.stop_completion();
        if !self.address.text.is_empty() {
            s.wanted = self.address.text.to_string();
            s.after = Some(Instant::now() + Duration::from_millis(if immediate { 0 } else { 140 }));
        }
    }

    pub(super) fn accept_completion(&mut self, index: usize) {
        if self.address.text.as_str() == self.sidebar.wanted
            && let Some(value) = self.sidebar.matches.get(index)
        {
            self.address.set(value.clone());
            self.sidebar.stop_completion();
            self.invalidate_input();
        }
    }

    pub(super) fn completion_key(&mut self, key: &str) -> bool {
        let s = &mut self.sidebar;
        match key {
            "ctrl-space" | "alt-/" => {
                self.address_changed(true);
                true
            }
            _ if s.matches.is_empty() => false,
            "down" | "up" => {
                let n = s.matches.len();
                s.selected = Some(if key == "down" {
                    s.selected.map_or(0, |i| (i + 1) % n)
                } else {
                    s.selected.map_or(n - 1, |i| (i + n - 1) % n)
                });
                true
            }
            "tab" | "enter" if key == "tab" || s.selected.is_some() => {
                let index = s.selected.unwrap_or(0);
                self.accept_completion(index);
                true
            }
            "escape" => {
                s.stop_completion();
                true
            }
            _ => false,
        }
    }

    pub(super) fn poll_sidebar(&mut self) {
        let generation = self.browser.generation;
        if self.sidebar.generation != Some(generation) {
            self.stop_suggestions();
            let place = self.browser.place();
            let mut branch = path_branch(place, self.browser.archive().is_some());
            let s = &mut self.sidebar;
            s.generation = Some(generation);
            if branch.len() > 64 {
                branch.drain(..branch.len() - 64);
            }
            s.cursor = branch.len().saturating_sub(1);
            s.top = s.cursor.saturating_sub(5);
            s.branch = branch;
            if s.visible && !place.source.as_os_str().is_empty() {
                let cat = self.browser.view.catalog.clone();
                let place = place.clone();
                let control = Control::default();
                let (tx, reply) = mpsc::channel();
                s.folders = Some(Pending {
                    control: control.clone(),
                    reply,
                });
                self.readers.latest(ReadKind::Tree, move || {
                    let _ = tx.send(tree_children(&place, &cat, &control));
                });
            }
        }
        let s = &mut self.sidebar;
        if let Some(reader) = &s.folders
            && let Ok(reply) = reader.reply.try_recv()
        {
            s.folders = None;
            match reply {
                Ok(folders) => s.descendants = folders,
                Err(error) => self.message = self.language().diagnostic(&error),
            }
            self.dirty = true;
        }
        let s = &mut self.sidebar;
        if self.focus != Focus::Address
            || !self.dialogs.is_empty()
            || self.menu.is_some()
            || self.address.text.as_str() != s.wanted
        {
            s.stop_completion();
            return;
        }
        if s.after.is_some_and(|t| t <= Instant::now()) {
            s.after = None;
            let text = expand_path_text(&s.wanted);
            let cat = self.browser.view.catalog.clone();
            let control = Control::default();
            let (tx, reply) = mpsc::channel();
            s.lookup = Some(Pending {
                control: control.clone(),
                reply,
            });
            self.readers.latest(ReadKind::Completion, move || {
                let _ = tx.send(complete_address(&text, &cat, &control));
            });
        }
        if let Some(reader) = &s.lookup
            && let Ok(reply) = reader.reply.try_recv()
        {
            s.lookup = None;
            s.matches = reply.unwrap_or_default();
            s.matches.truncate(12);
            self.dirty = true;
        }
    }
}
