//! A window owns jobs, edits, clipboard and the bounded reader pool. Only
//! browsing state travels with a tab. A parked tab never owns a worker.
use crate::*;
use std::collections::{HashMap, VecDeque};

const MAX_TABS: usize = 32;
const MAX_CLOSED: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Layout {
    #[serde(default = "default_columns")]
    column_order: [usize; 6],
    widths: [usize; 6],
    resized: [bool; 6],
    visible: [bool; 6],
    sort: Sort,
    horizontal: usize,
}

impl Layout {
    fn capture(ui: &Ui) -> Self {
        Self {
            column_order: ui.prefs.column_order,
            widths: ui.prefs.widths,
            resized: ui.prefs.resized,
            visible: ui.prefs.visible,
            sort: ui.prefs.sort,
            horizontal: ui.horizontal,
        }
    }

    fn restore(self, ui: &mut Ui) {
        ui.prefs.column_order = self.column_order;
        ui.prefs.widths = self.widths;
        ui.prefs.resized = self.resized;
        ui.prefs.visible = self.visible;
        ui.prefs.sort = self.sort;
        ui.horizontal = self.horizontal;
    }
}

#[derive(Clone)]
struct Page {
    browser: Browser,
    address: Editor,
    focus: Focus,
    active: usize,
    layout: Layout,
    resume: Option<(Location, Travel, Option<String>)>,
    tree: bool,
    restore_top: Option<usize>,
}

impl Page {
    fn capture(ui: &mut Ui) -> Self {
        let resume = ui.nav.as_ref().and_then(Navigation::restart);
        let restore_top = ui.nav.as_ref().and_then(|n| n.restore_top);
        if let Some(job) = &ui.job {
            job.cancel_page_read();
        }
        ui.stop_preflight();
        ui.stop_navigation(false);
        ui.cancel_paste();
        ui.stats.stop();
        ui.stop_suggestions();
        ui.invalidate_input();
        Self {
            browser: std::mem::take(&mut ui.browser),
            address: std::mem::take(&mut ui.address),
            focus: ui.focus,
            active: ui.active,
            layout: Layout::capture(ui),
            resume,
            tree: ui.sidebar.visible,
            restore_top,
        }
    }

    fn restore(self, ui: &mut Ui, generation: u64) {
        ui.browser = self.browser;
        // Window-wide generations also invalidate incoming platform offers.
        ui.browser.generation = generation;
        ui.address = self.address;
        ui.focus = self.focus;
        ui.active = self.active;
        self.layout.restore(ui);
        ui.message.clear();
        ui.sidebar.visible = self.tree;
        ui.invalidate_input();
        if let Some((loc, travel, locate)) = self.resume {
            ui.load(loc, travel, locate, None, true);
            if let Some(nav) = &mut ui.nav {
                nav.restore_top = self.restore_top;
            }
        }
    }

    fn label(&self) -> &Path {
        if self.browser.place().source.as_os_str().is_empty()
            && let Some((loc, _, _)) = &self.resume
        {
            return &loc.place.source;
        }
        &self.browser.place().source
    }
}

pub(super) struct Tabs {
    pub order: Vec<u64>,
    current: u64,
    next: u64,
    parked: HashMap<u64, Page>,
    closed: VecDeque<(usize, Page)>,
    detach: Option<(u64, bool)>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            order: vec![1],
            current: 1,
            next: 2,
            parked: HashMap::new(),
            closed: VecDeque::new(),
            detach: None,
        }
    }
}

impl Tabs {
    fn position(&self) -> usize {
        self.order
            .iter()
            .position(|id| *id == self.current)
            .unwrap()
    }

    fn add(&mut self, at: usize, page: Page) -> u64 {
        let id = self.next;
        self.next += 1;
        self.order.insert(at.min(self.order.len()), id);
        self.parked.insert(id, page);
        id
    }
}

impl Ui {
    pub fn tab_id(&self) -> u64 {
        self.tabs.current
    }
    pub fn tab_count(&self) -> usize {
        self.tabs.order.len()
    }
    pub(super) fn tab_index(&self) -> usize {
        self.tabs.position()
    }

    #[cfg(feature = "integration")]
    pub(super) fn check_launch_tabs(&self, additional: usize) -> Result<()> {
        if self
            .tab_count()
            .checked_add(additional)
            .is_none_or(|count| count > MAX_TABS)
        {
            return Err(Error::msg(Code::Limit, "tabs.limit"));
        }
        Ok(())
    }

    #[cfg(feature = "integration")]
    pub(super) fn open_launch_tabs(
        &mut self,
        paths: &[PathBuf],
        activate_first: bool,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        self.check_launch_tabs(paths.len())?;
        let at = self.tab_index() + 1;
        let mut first = None;
        for (offset, path) in paths.iter().enumerate() {
            let page = Page {
                browser: Browser::default(),
                address: Editor::default(),
                focus: Focus::List,
                active: 0,
                layout: Layout::capture(self),
                tree: self.sidebar.visible,
                resume: Some((Place::disk(path.clone()).into(), Travel::Visit, None)),
                restore_top: None,
            };
            let id = self.tabs.add(at + offset, page);
            first.get_or_insert(id);
        }
        if activate_first && let Some(id) = first {
            self.activate_tab(id);
        }
        Ok(())
    }

    fn page_browser(&self, id: u64) -> Option<&Browser> {
        if self.tab_id() == id {
            Some(&self.browser)
        } else {
            self.tabs.parked.get(&id).map(|p| &p.browser)
        }
    }

    pub(super) fn tab_locations(&self) -> Vec<(u64, String, manage::Location)> {
        self.tabs
            .order
            .iter()
            .filter_map(|&id| {
                let b = self.page_browser(id)?;
                if b.place().source.as_os_str().is_empty()
                    || self.tabs.parked.get(&id).is_some_and(|p| {
                        p.resume
                            .as_ref()
                            .is_some_and(|(loc, _, _)| loc.place != *b.place())
                    })
                {
                    return None;
                }
                let location = if let Some(arc) = b.archive() {
                    manage::Location::Archive(arc.clone(), b.place().base.clone())
                } else {
                    manage::Location::Disk(b.place().source.clone())
                };
                Some((id, b.address(), location))
            })
            .collect()
    }

    pub fn navigation_tip(&self, target: &Target) -> Option<String> {
        let lang = self.language();
        let command = |cmd: Cmd| format!("{}  {}", cmd.localized(lang), self.shortcut(cmd));
        let tip = match *target {
            Target::Tab(id) => {
                let index = self.tabs.order.iter().position(|&n| n == id)? + 1;
                let address = self.page_browser(id)?.address();
                if index <= 9 {
                    format!("Alt+{index}  {address}")
                } else {
                    address
                }
            }
            Target::CloseTab(_) => command(Cmd::CloseTab),
            Target::Branch(i) => {
                let place = &self.sidebar.branch.get(i)?.1;
                place.address(
                    self.browser.archive().is_some() && place.source == self.browser.place().source,
                )
            }
            Target::Completion(i) => self.sidebar.matches.get(i)?.clone(),
            Target::Command(cmd @ (Cmd::NewTab | Cmd::PrevTab | Cmd::NextTab | Cmd::Tree)) => {
                command(cmd)
            }
            _ => return None,
        };
        Some(safe_text(&tip))
    }

    pub(super) fn tab_components(&self, id: u64) -> Vec<String> {
        let Some(browser) = self.page_browser(id) else {
            return Vec::new();
        };
        let place = browser.place();
        let mut parts = place
            .source
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        for layer in place.chain.iter().chain(std::iter::once(&place.base)) {
            parts.extend(
                layer
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
        }
        if parts.is_empty() {
            parts.push(self.tab_title(id));
        }
        parts
    }

    pub(super) fn tab_title(&self, id: u64) -> String {
        let Some(b) = self.page_browser(id) else {
            return String::new();
        };
        let p = b.place();
        if !p.base.is_empty() || !p.chain.is_empty() {
            let name = if p.base.is_empty() {
                p.chain.last().unwrap()
            } else {
                &p.base
            };
            return name.rsplit('/').next().unwrap_or(name).to_owned();
        }
        let path = if let Some(page) = self.tabs.parked.get(&id) {
            page.label()
        } else if p.source.as_os_str().is_empty()
            && let Some(nav) = &self.nav
        {
            &nav.loc.place.source
        } else {
            &p.source
        };
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    fn clone_page(&self) -> Page {
        Page {
            browser: self.browser.clone(),
            address: self.address.clone(),
            focus: self.focus,
            active: self.active,
            layout: Layout::capture(self),
            resume: self.nav.as_ref().and_then(Navigation::restart),
            tree: self.sidebar.visible,
            restore_top: self.nav.as_ref().and_then(|n| n.restore_top),
        }
    }

    pub(super) fn activate_tab(&mut self, id: u64) {
        if !self.dialogs.is_empty() || self.saves.blocked() || self.tab_id() == id {
            return;
        }
        self.close_menu();
        let Some(next) = self.tabs.parked.remove(&id) else {
            return;
        };
        let old = Page::capture(self);
        let generation = old.browser.generation.wrapping_add(1);
        self.tabs.parked.insert(self.tabs.current, old);
        self.tabs.current = id;
        next.restore(self, generation);
    }

    pub(super) fn reorder_tab(&mut self, id: u64, destination: u64) {
        let Some(from) = self.tabs.order.iter().position(|&n| n == id) else {
            return;
        };
        let Some(to) = self.tabs.order.iter().position(|&n| n == destination) else {
            return;
        };
        self.tabs.order.remove(from);
        self.tabs.order.insert(to, id);
        self.invalidate_input();
    }

    pub(super) fn close_tab(&mut self, id: u64, remember: bool) {
        if self.tab_count() <= 1 || !self.dialogs.is_empty() || self.saves.blocked() {
            return;
        }
        let Some(index) = self.tabs.order.iter().position(|&n| n == id) else {
            return;
        };
        if self.tab_id() == id {
            let neighbor = if index + 1 < self.tab_count() {
                index + 1
            } else {
                index - 1
            };
            self.activate_tab(self.tabs.order[neighbor]);
        }
        self.tabs.order.remove(index);
        if let Some(page) = self.tabs.parked.remove(&id)
            && remember
        {
            self.tabs.closed.push_front((index, page));
            self.tabs.closed.truncate(MAX_CLOSED);
        }
        self.invalidate_input();
    }

    fn adjacent_tab(&self, step: isize) -> u64 {
        let index = (self.tab_index() as isize + step).rem_euclid(self.tab_count() as isize);
        self.tabs.order[index as usize]
    }

    fn save_location_reason(&self, id: u64) -> Option<&'static str> {
        let Some(b) = self.page_browser(id) else {
            return Some("nav.read");
        };
        if b.place().source.as_os_str().is_empty()
            || (id == self.tab_id() && self.nav.is_some())
            || self.tabs.parked.get(&id).is_some_and(|p| {
                p.resume
                    .as_ref()
                    .is_some_and(|(loc, _, _)| loc != &b.view.location)
            })
        {
            return Some("nav.read");
        }
        b.archive()
            .is_some_and(|a| edit::protected_chain(a))
            .then_some("tabs.protected")
    }

    pub(super) fn tab_reason(&self, cmd: Cmd) -> Option<&'static str> {
        use Cmd::*;
        match cmd {
            NewTab | DuplicateTab | ReopenTab | SaveSession if self.tab_count() >= MAX_TABS => {
                Some("tabs.limit")
            }
            ReopenTab if self.tabs.closed.is_empty() => Some("tabs.no_closed"),
            DetachTab if self.terminal => Some("tabs.gui"),
            CloseTab | PrevTab | NextTab | TabLeft | TabRight | DetachTab
                if self.tab_count() <= 1 =>
            {
                Some("tabs.single")
            }
            DuplicateTab | DetachTab if self.browser.place().source.as_os_str().is_empty() => {
                Some("nav.read")
            }
            SaveSession => self
                .tabs
                .order
                .iter()
                .find_map(|&id| self.save_location_reason(id)),
            Favorite => self.save_location_reason(self.tab_id()).or_else(|| {
                let favorites = &self.prefs.navigation.favorites;
                (favorites.len() >= 64 && !favorites.contains(&self.browser.address()))
                    .then_some("tabs.favorites_limit")
            }),
            Favorites if self.prefs.navigation.favorites.is_empty() => Some("tabs.no_favorites"),
            RestoreSession if self.prefs.navigation.saved.is_empty() => Some("tabs.no_saved"),
            RestoreSession if self.prefs.navigation.saved.len() + self.tab_count() > MAX_TABS => {
                Some("tabs.limit")
            }
            _ => None,
        }
    }

    pub(super) fn tab_command(&mut self, cmd: Cmd) {
        use Cmd::*;
        match cmd {
            NewTab | DuplicateTab => {
                let page = if cmd == NewTab {
                    let dir = self.current_dir();
                    Page {
                        browser: Browser::default(),
                        address: Editor::default(),
                        focus: Focus::List,
                        active: 0,
                        layout: self::Layout::capture(self),
                        tree: self.sidebar.visible,
                        resume: Some((Place::disk(dir).into(), Travel::Visit, None)),
                        restore_top: None,
                    }
                } else {
                    self.clone_page()
                };
                let id = self.tabs.add(self.tab_index() + 1, page);
                self.activate_tab(id);
            }
            CloseTab => self.close_tab(self.tab_id(), true),
            ReopenTab => {
                if let Some((at, page)) = self.tabs.closed.pop_front() {
                    let id = self.tabs.add(at, page);
                    self.activate_tab(id);
                }
            }
            NextTab | PrevTab => {
                self.activate_tab(self.adjacent_tab(if cmd == NextTab { 1 } else { -1 }))
            }
            TabLeft | TabRight => self.reorder_tab(
                self.tab_id(),
                self.adjacent_tab(if cmd == TabLeft { -1 } else { 1 }),
            ),
            DetachTab => self.tabs.detach = Some((self.tab_id(), false)),
            Tree => self.toggle_tree(),
            SaveSession | RestoreSession | Favorite | Favorites => self.navigation_command(cmd),
            _ => unreachable!(),
        }
    }

    pub fn take_detached(&mut self) -> Option<Self> {
        let (id, false) = self.tabs.detach? else {
            return None;
        };
        if id != self.tab_id() || self.terminal || self.tab_count() < 2 {
            self.tabs.detach = None;
            return None;
        }
        self.tabs.detach = Some((id, true));
        let mut window = Self::empty(false, self.prefs.clone());
        self.clone_page().restore(&mut window, 1);
        window.last_open.clone_from(&self.last_open);
        Some(window)
    }

    pub fn finish_detach(&mut self, success: bool) {
        if let Some((id, true)) = self.tabs.detach.take() {
            if success {
                self.close_tab(id, false)
            } else {
                let mut d =
                    Dialog::named(Sheet::Message, Cmd::DetachTab.message_id(), &[Button::Ok]);
                d.set_problem(self.language(), Message::text("tabs.window_error"));
                self.push(d);
            }
        }
    }

    pub(super) fn accept_publications(&mut self, report: &Report) {
        self.browser.accept_publications(report);
        for page in self.tabs.parked.values_mut() {
            page.browser.accept_publications(report);
        }
    }

    pub(super) fn refresh_tabs(&mut self) {
        for page in self.tabs.parked.values_mut() {
            if page.resume.is_none() {
                page.resume = Some((page.browser.view.location.clone(), Travel::Refresh, None));
            }
        }
        if self.nav.is_none() && !self.browser.place().source.as_os_str().is_empty() {
            self.load(
                self.browser.view.location.clone(),
                Travel::Refresh,
                None,
                None,
                true,
            );
        }
    }
}

// Only explicitly saved locations go to the existing preferences file.
// Do not serialize Browser, Editor, job state, marks, or decrypted indexes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SavedPage {
    location: Location,
    layout: Layout,
    cursor: Option<String>,
    top: usize,
    tree: bool,
    #[serde(default)]
    encodings: Vec<String>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NavigationSettings {
    favorites: Vec<String>,
    saved: Vec<SavedPage>,
    current: usize,
}

impl NavigationSettings {
    pub(super) fn valid(&self) -> bool {
        self.favorites.len() <= 64
            && self.saved.len() < MAX_TABS
            && self.current < self.saved.len().max(1)
            && self
                .favorites
                .iter()
                .all(|s| !s.is_empty() && !s.contains('\0'))
            && self.saved.iter().all(|p| {
                let loc = &p.location.place;
                loc.source.is_absolute()
                    && loc.chain.len() < MAX_LAYERS
                    && valid_columns(p.layout.column_order)
                    && p.layout.visible[0]
                    && p.layout.widths.iter().all(|n| (6..=128).contains(n))
                    && p.layout.horizontal <= 768
                    && p.encodings.len() <= loc.chain.len() + 1
                    && p.encodings
                        .iter()
                        .all(|v| ZIP_ENCODINGS.contains(&v.as_str()))
                    && loc.chain.iter().all(|part| relative(part).is_ok())
                    && (loc.base.is_empty() || relative(&loc.base).is_ok())
            })
    }
}

impl Ui {
    fn navigation_command(&mut self, cmd: Cmd) {
        let mut p = self.prefs.clone();
        let settings = &mut p.navigation;
        match cmd {
            Cmd::Favorite => {
                let address = self.browser.address();
                if let Some(index) = settings.favorites.iter().position(|s| s == &address) {
                    settings.favorites.remove(index);
                } else {
                    settings.favorites.push(address);
                }
            }
            Cmd::Favorites => {
                let mut d = Dialog::named(
                    Sheet::History,
                    "cmd.Favorites",
                    &[Button::Close, Button::Ok],
                );
                d.lines.clone_from(&settings.favorites);
                d.focus = 1;
                self.push(d);
                return;
            }
            Cmd::SaveSession => {
                settings.saved.clear();
                for &id in &self.tabs.order {
                    let b = self.page_browser(id).unwrap();
                    let parked = self.tabs.parked.get(&id);
                    settings.saved.push(SavedPage {
                        location: b.view.location.clone(),
                        layout: parked.map_or_else(|| Layout::capture(self), |p| p.layout.clone()),
                        cursor: b.row().map(|r| r.id.clone()),
                        top: b.pos.top,
                        tree: parked.map_or(self.sidebar.visible, |p| p.tree),
                        encodings: b.archive().map_or_else(Vec::new, |a| a.encoding_chain()),
                    });
                }
                settings.current = self.tab_index();
            }
            Cmd::RestoreSession => {
                let mut first = None;
                for (index, saved) in settings.saved.drain(..).enumerate() {
                    let mut browser = Browser::default();
                    browser.remember_encodings(&saved.location.place, saved.encodings);
                    let page = Page {
                        browser,
                        address: Editor::default(),
                        focus: Focus::List,
                        active: 0,
                        layout: saved.layout,
                        tree: saved.tree,
                        resume: Some((saved.location, Travel::Refresh, saved.cursor)),
                        restore_top: Some(saved.top),
                    };
                    let id = self.tabs.add(self.tab_count(), page);
                    if index == settings.current {
                        first = Some(id)
                    }
                }
                if let Some(id) = first {
                    self.activate_tab(id)
                }
                return;
            }
            _ => unreachable!(),
        }
        let mode = SaveGroup::Navigation(Box::new(self.prefs.navigation.clone()));
        if let Err(e) = self.persist(p, mode) {
            self.fail(e)
        }
    }
}
