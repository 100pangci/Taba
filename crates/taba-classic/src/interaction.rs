use crate::*;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    None,
    Background,
    Menu(usize),
    Tab(u64),
    CloseTab(u64),
    Branch(usize),
    TreeNode(usize),
    Completion(usize),
    Command(Cmd),
    More,
    MenuItem(usize),
    Go,
    Address,
    Restore,
    Row(usize),
    Mark(usize),
    All,
    Header(usize),
    Divider(usize),
    TreeDivider,
    Scroll,
    ScrollBy(isize),
    Horizontal(isize),
    ClearAddress,
    EditSelectAll,
    EditCopy,
    EditPaste,
    ClearField(usize),
    OnlyCurrent,
    Field(usize),
    Button(Button),
    Item(usize),
    EditMark(usize),
    EditColumn(usize),
    Option(usize),
    ResizeDialog,
    Popup,
    Cancel,
    Page(isize),
    FieldPage(isize),
    PackPage(usize),
    PackHelp,
}
#[derive(Clone, Copy, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
}
pub struct Capture {
    modifiers: Mods,
    pub target: Target,
    pub right: bool,
    pub at: (i32, i32),
    pub moved: bool,
    pub width: usize,
    pub text_drag: Option<(i32, usize)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    Left,
    Right,
    Move,
    Up,
    RightUp,
    Wheel(i32),
    Pan(isize),
}
pub(super) struct ParentMenu {
    commands: Vec<Cmd>,
    reasons: Vec<Option<String>>,
    cursor: usize,
}

const SECONDARY: &[Cmd] = &[
    Cmd::Locate,
    Cmd::Select,
    Cmd::Anchor,
    Cmd::Range,
    Cmd::All,
    Cmd::Clear,
    Cmd::Invert,
    Cmd::OpenArchive,
    Cmd::OpenWith,
    Cmd::Salvage,
    Cmd::Rename,
    Cmd::CutFiles,
    Cmd::CopyToTab,
    Cmd::MoveToTab,
];

impl Ui {
    pub fn select_menu(&mut self, menu: Menu, x: i32, y: i32) {
        self.stop_preflight();
        self.invalidate_input();
        if self.menu.is_none() {
            self.return_focus = self.focus
        }
        if matches!(menu, Menu::Context | Menu::Main(2)) && self.repair_source().is_some() {
            self.request_rar();
        }
        self.menu_parent = None;
        self.menu_snapshot = self.commands(menu);
        if menu == Menu::Context {
            self.menu_snapshot.retain(|c| !SECONDARY.contains(c));
            for cmd in [
                Cmd::Enter,
                Cmd::Extract,
                Cmd::Add,
                Cmd::Test,
                Cmd::Preview,
                Cmd::Delete,
                Cmd::Find,
                Cmd::Info,
                Cmd::Append,
                Cmd::CopyFiles,
                Cmd::PasteFiles,
                Cmd::Actions,
            ] {
                if !self.menu_snapshot.contains(&cmd) {
                    self.menu_snapshot.push(cmd)
                }
            }
        }
        let b = &self.browser;
        self.menu_context = (b.generation, b.selection_revision, b.pos.cursor);
        self.menu_reasons = self
            .menu_snapshot
            .iter()
            .map(|cmd| self.reason(*cmd))
            .collect();
        self.menu_engine = self.rar_identity.clone();
        if self.menu_snapshot.is_empty() {
            self.close_menu();
            return;
        }
        self.menu = Some(menu);
        self.menu_item = 0;
        self.menu_at = (x, y);
        if let Menu::Main(i) = menu {
            self.active = i;
        }
    }
    // Capability replies are not navigation. Keep the hit map until dismissal.
    pub(crate) fn menu_changed(&mut self) -> bool {
        let b = &self.browser;
        if self.menu.is_some()
            && self.menu_context != (b.generation, b.selection_revision, b.pos.cursor)
        {
            self.close_menu();
            self.message = self.language().text("error.context").into();
            return true;
        }
        false
    }
    fn return_context(&mut self) {
        if let Some(menu) = self.menu_parent.take() {
            self.invalidate_input();
            self.menu_snapshot = menu.commands;
            self.menu_reasons = menu.reasons;
            self.menu_item = menu.cursor;
        } else {
            self.close_menu()
        }
    }

    fn activate_menu(&mut self, i: usize) {
        if self.menu_changed() {
            return;
        }
        let Some(&cmd) = self.menu_snapshot.get(i) else {
            return;
        };
        if self.menu == Some(Menu::Context) && cmd == Cmd::Actions {
            if self.menu_parent.is_some() {
                self.return_context();
                return;
            }
            self.invalidate_input();
            let mut children = SECONDARY.to_vec();
            if !self.menu_snapshot.contains(&Cmd::Repair) {
                children.push(Cmd::Repair)
            }
            children.push(Cmd::Actions);
            let reasons = children.iter().map(|&cmd| self.reason(cmd)).collect();
            self.menu_parent = Some(ParentMenu {
                commands: std::mem::replace(&mut self.menu_snapshot, children),
                reasons: std::mem::replace(&mut self.menu_reasons, reasons),
                cursor: i,
            });
            self.menu_item = 0;
            return;
        }
        if let Some(reason) = self.menu_reasons[i].clone() {
            self.close_menu();
            self.message = reason;
            self.dirty = true;
        } else if cmd == Cmd::Repair && self.menu_engine != self.rar_identity {
            self.close_menu();
            self.message = self.language().text("error.stale").into();
        } else if matches!(
            cmd,
            Cmd::Add
                | Cmd::Extract
                | Cmd::Test
                | Cmd::Delete
                | Cmd::Rename
                | Cmd::CutFiles
                | Cmd::CopyToTab
                | Cmd::MoveToTab
                | Cmd::Info
                | Cmd::Enter
                | Cmd::OpenWith
                | Cmd::OpenArchive
                | Cmd::Preview
                | Cmd::Locate
                | Cmd::Repair
                | Cmd::Salvage
        ) {
            self.prepare(
                cmd,
                (cmd == Cmd::Repair)
                    .then(|| self.menu_engine.clone())
                    .flatten(),
            );
        } else {
            self.execute(cmd);
        }
    }
    pub fn close_menu(&mut self) {
        self.menu_parent = None;
        self.menu_reasons.clear();
        self.menu_engine = None;
        self.menu_snapshot.clear();
        if self.menu.take().is_some() {
            self.focus = self.return_focus;
            self.invalidate_input();
        }
    }
    fn sort_by(&mut self, i: usize) {
        let column = COLUMNS[i];
        self.prefs.sort = Sort {
            column,
            reverse: self.browser.view.sort.column == column && !self.browser.view.sort.reverse,
        };
        self.navigate(self.browser.view.location.clone(), Travel::Refresh, None);
    }
    fn travel(&mut self, loc: Location, locate: Option<String>) {
        self.navigate(loc, Travel::Visit, locate)
    }
    fn open_row(&mut self, explicit: bool) {
        let b = &self.browser;
        let Some(r) = b.row() else {
            self.execute(Cmd::Up);
            return;
        };
        if r.link {
            self.fail(Error::msg(Code::UnsafePath, "nav.link_error"));
            return;
        }
        if b.archive().is_some() && (r.dir || explicit || r.archive_candidate()) {
            let mut place = b.place().clone();
            if r.dir {
                place.base.clone_from(&r.id);
            } else {
                place.chain.push(r.id.clone());
                place.base.clear();
            }
            self.travel(place.into(), None);
        } else if b.archive().is_none() && (r.dir || explicit || r.archive_candidate()) {
            self.travel(Place::disk(self.current_dir().join(&r.id)).into(), None);
        } else if self.can_launch()
            && edit::candidate(&r.id)
            && (!self.terminal
                || !self.prefs.editor.is_empty()
                || ["EDITOR", "VISUAL"]
                    .iter()
                    .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty())))
        {
            self.open_document(false);
        } else {
            self.execute(Cmd::Preview);
        }
    }
    pub fn execute(&mut self, cmd: Cmd) {
        if !matches!(cmd, Cmd::CycleTheme | Cmd::CycleLanguage) {
            self.stop_preflight();
        }
        // Small forms are built entirely from memory. Resolve large path lists
        // on the same worker as menu activation, even for toolbar/keyboard input.
        if self.browser.pos.marked.len() >= 128
            && self.reason(cmd).is_none()
            && (cmd == Cmd::Add
                || matches!(cmd, Cmd::Extract | Cmd::Test) && self.batch_count().is_some())
        {
            self.prepare(cmd, None);
        } else {
            self.dispatch(cmd, None);
        }
    }

    pub(super) fn dispatch(&mut self, cmd: Cmd, mut prepared: Option<(Vec<PathBuf>, bool)>) {
        self.close_menu();
        self.dirty = true;
        if let Some(reason) = self.reason(cmd) {
            self.message = reason;
            return;
        }
        if std::env::var_os("TABA_UI_PROBE").is_some() {
            eprintln!("TABA_UI command {}", cmd.id());
        }
        use Cmd::*;
        // Editing the next destination supersedes any unfinished listing,
        // otherwise an arriving result can take the focus away mid-paste.
        if matches!(cmd, Address | History | Open) && self.nav.is_some() {
            self.stop_navigation(false);
            self.message.clear();
        }
        if self.manage_command(cmd) {
            return;
        }
        // A disk level batch selection is resolved before the view is
        // borrowed mutably by the command match below.
        let batch_paths = if matches!(cmd, Cmd::Extract | Cmd::Test) {
            prepared.take().or_else(|| self.batch_targets())
        } else {
            None
        };
        let b = &mut self.browser;
        match cmd {
            NewTab | DuplicateTab | CloseTab | ReopenTab | NextTab | PrevTab | TabLeft
            | TabRight | DetachTab | Tree | Favorite | Favorites | SaveSession | RestoreSession => {
                self.tab_command(cmd)
            }
            Rename | CutFiles | CopyToTab | MoveToTab => unreachable!("handled above"),
            Open => {
                let mut d =
                    Dialog::named(Sheet::Open, "nav.open_title", &[Button::Ok, Button::Close]);
                d.fields = vec![
                    Field::text("path", "nav.path", self.current_dir().display().to_string()),
                    Field::link("browse", Button::Browse),
                ];
                if !self.terminal {
                    d.fields.push(Field::link("file", Button::ChooseFile))
                }
                d.message(Message::text("nav.open_hint"));
                self.push(d);
            }
            Enter | OpenArchive => self.open_row(cmd == OpenArchive),
            OpenWith => self.open_document(true),
            Edits => self.show_edits(),
            Append => self.append_prompt(),
            CopyFiles => self.copy_files(SendKind::Clipboard),
            PasteFiles => self.paste_files(),
            Up | Unfilter => {
                if let Some((loc, at)) = b.up() {
                    self.travel(loc, at)
                }
            }
            Back | Next => {
                let v = if cmd == Back {
                    b.back.last()
                } else {
                    b.forward.last()
                }
                .cloned();
                if let Some(loc) = v {
                    self.navigate(
                        loc,
                        if cmd == Back {
                            Travel::Back
                        } else {
                            Travel::Forward
                        },
                        None,
                    )
                }
            }
            Refresh => {
                let loc = b.view.location.clone();
                self.load(loc, Travel::Refresh, None, None, true)
            }
            History => {
                let mut d = Dialog::named(
                    Sheet::History,
                    "nav.history_title",
                    &[Button::Close, Button::Ok],
                );
                d.lines = b.address_history();
                if !d.lines.is_empty() {
                    d.focus = 1;
                    self.push(d)
                }
            }
            Address => {
                self.address.set(b.address());
                self.focus = Focus::Address;
            }
            Locate => {
                if let Some(r) = b.row() {
                    let mut place = b.place().clone();
                    place.base = parent_entry(&r.id).into();
                    let id = r.id.clone();
                    self.travel(place.into(), Some(id));
                }
            }
            Actions => {
                // The keyboard / toolbar context menu must never offer a
                // default whole-folder extraction for a single unmarked row.
                let menu = if b.row().is_none() && b.pos.marked.is_empty() {
                    Menu::Blank
                } else {
                    if b.pos.marked.is_empty() {
                        b.toggle(b.pos.cursor)
                    }
                    Menu::Context
                };
                self.select_menu(menu, 0, 0)
            }
            Select => b.toggle(b.pos.cursor),
            All => b.mark_all(false),
            Invert => b.mark_all(true),
            Clear => b.clear_marks(),
            Anchor => {
                b.pin_start();
                self.message = self.language().text("nav.mark_anchor").into();
            }
            Range => {
                b.finish_range();
                self.message.clear();
            }
            CycleTheme | CycleLanguage => self.cycle_appearance(cmd == CycleTheme),
            Integration => {
                #[cfg(feature = "integration")]
                self.integration_panel();
            }
            Mouse => {
                self.mouse = !self.mouse;
                self.invalidate_input();
                self.message = self
                    .language()
                    .text(if self.mouse {
                        "nav.mouse_on"
                    } else {
                        "nav.mouse_off"
                    })
                    .into();
            }
            Exit => self.request_exit(),
            Find | Filter => {
                let mut d = Dialog::named(Sheet::Find, "form.find", &[Button::Ok, Button::Close]);
                d.lines = vec![b.address()];
                d.message(Message::text("tabs.search_hint"));
                d.fields = vec![Field::text("query", "form.query", "")];
                if b.archive().is_some() {
                    d.fields
                        .push(Field::check("recursive", "form.recursive", cmd == Find))
                }
                self.push(d)
            }
            Salvage => {
                if let Some(source) = self.repair_source() {
                    self.push(Dialog::salvage(
                        source,
                        Binding {
                            external: None,
                            source: self.browser.snapshot(false),
                            engine: None,
                        },
                    ));
                }
            }
            Repair => {
                if let Some(source) = self.repair_source() {
                    let rev = source
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("rev"));
                    let mut d = Dialog::named(
                        Sheet::Repair(source.clone()),
                        "form.repair",
                        &[Button::Ok, Button::Close],
                    );
                    d.message(Message::new(
                        "display.source",
                        [("path", Argument::Raw(source.display().to_string()))],
                    ));
                    d.message(Message::text("recovery.wait"));
                    d.binding = Binding {
                        external: None,
                        source: self.browser.snapshot(false),
                        engine: self.rar_identity.clone(),
                    };
                    let control = Control::default();
                    let worker = control.clone();
                    let (tx, rx) = mpsc::channel();
                    d.suggestion = Some(Suggestion(control, rx));
                    self.readers.latest(ReadKind::Recovery, move || {
                        if worker.check().is_err() {
                            return;
                        }
                        let _ = tx.send(rar::recovery_plan(&source, &worker).map(|plan| {
                            let target = match &plan {
                                Some(plan) => Some(plan.output.clone()),
                                None if !rev => Some(source.with_extension("repaired.rar")),
                                _ => None,
                            };
                            RecoveryHint {
                                target,
                                plan: plan.map(Arc::new),
                            }
                        }));
                    });
                    d.fields = vec![Field::text("output", "form.saveas", "")];
                    self.push(d);
                }
            }
            Extract | Test | Info => {
                #[cfg(any(windows, target_os = "linux"))]
                if cmd == Cmd::Test && batch_paths.is_none() && b.place().chain.is_empty() {
                    let source = if let Some(a) = b.archive() {
                        a.path.clone()
                    } else if let Some(r) = b.package_row() {
                        b.place().source.join(&r.id)
                    } else {
                        return;
                    };
                    let mut d = Dialog::named(
                        Sheet::Test {
                            source: source.clone(),
                        },
                        "form.integrity",
                        &[Button::Ok, Button::Close],
                    );
                    d.lines.push(source.display().to_string());
                    d.message(self.prefs.bindings.hint("task.test"));
                    d.fields = vec![Field::check("background", "form.bg", false)];
                    d.focus_button(Button::Ok);
                    d.binding.source = b.snapshot(false);
                    self.push(d);
                    return;
                }
                if let Some(a) = b.archive() {
                    let a = a.clone();
                    self.archive_action(a, cmd);
                } else if let Some((paths, directories)) = batch_paths {
                    self.batch_form(paths, cmd == Cmd::Test, directories);
                } else if let Some(r) = b.package_row() {
                    let p = b.place().source.join(&r.id);
                    self.run(Operation::Read(p, cmd));
                }
            }
            Tasks => {
                if self.busy() {
                    self.progress_dialog()
                } else if self.nav.is_some() {
                    self.show_reader();
                } else {
                    self.queue_open_tasks();
                }
            }
            Help | About => {
                let title = if cmd == Help {
                    "form.help"
                } else {
                    "cmd.About"
                };
                let mut d = Dialog::named(Sheet::Help, title, &[Button::Ok]);
                d.lines = Vec::from(
                    self.events
                        .header(self.terminal, self.mouse, self.language()),
                );
                d.message(self.prefs.bindings.hint("help.appearance"));
                d.message(Message::new("help.right", []));
                let (tx, rx) = mpsc::channel();
                d.backend_lookup = Some((d.lines.len(), rx));
                d.message(Message::new("help.lookup", []));
                self.readers.latest(ReadKind::Help, move || {
                    let path = backend_path();
                    let _ = tx.send((path.is_file(), path));
                });
                for id in ["help.open", "help.keys", "help.extract", "tabs.help"] {
                    d.message(self.prefs.bindings.hint(id));
                }
                if cmd == Help && !self.terminal {
                    d.message(self.prefs.bindings.hint("transfer.batch_hint"));
                }
                if cmd == Help {
                    #[cfg(any(target_os = "linux", windows))]
                    {
                        d.message(self.prefs.bindings.hint("help.jobs"));
                        d.message(Message::text("help.job_actions"));
                    }
                    for &command in COMMANDS {
                        if self.shortcut(command).is_empty()
                            || !self.terminal && command == Mouse
                            || self.terminal && command == DetachTab
                        {
                            continue;
                        }
                        let key = if self.terminal && command == Cmd::Exit {
                            "F10 / q".to_owned()
                        } else if self.custom_key(command) || command.hint().is_empty() {
                            self.shortcut(command)
                        } else {
                            command.hint().to_owned()
                        };
                        d.message(Message::new(
                            "help.shortcut",
                            [
                                ("key", Argument::Raw(key)),
                                ("menu", Argument::Text(MENUS[command.menu()])),
                                ("action", Argument::Text(command.message_id())),
                            ],
                        ));
                    }
                }
                self.push(d)
            }
            Reset => {
                let mut p = self.prefs.clone();
                p.column_order = default_columns();
                p.tree_width = 0;
                p.widths = Preferences::default().widths;
                p.resized = [false; 6];
                p.visible = [true; 6];
                p.sort = Sort::default();
                if let Err(e) = self.persist(p, SaveGroup::Reset) {
                    self.fail(e)
                }
            }
            Add | Preview | Delete | Settings | Layout => self.extended(cmd, prepared),
        }
    }
    /// 显式目录选择和多选进入批量预览；普通包沿用单包流程。
    pub(super) fn batch_count(&self) -> Option<usize> {
        self.browser.disk_batch_count()
    }
    pub(super) fn batch_targets(&self) -> Option<(Vec<PathBuf>, bool)> {
        self.batch_count()?;
        let b = &self.browser;
        let ids = b.current_ids(true);
        let directories = ids.iter().any(|id| {
            b.view
                .pos(id)
                .and_then(|i| b.view.at(i))
                .is_some_and(|r| r.dir)
        });
        Some((
            ids.into_iter()
                .map(|id| b.place().source.join(id))
                .collect(),
            directories,
        ))
    }
    pub(super) fn archive_action(&mut self, arc: Arc<Archive>, cmd: Cmd) {
        let special = self.browser.archive().is_some_and(|a| Arc::ptr_eq(a, &arc))
            && self.browser.view.catalog.unsafe_reason.is_some()
            && !MemberPolicy::choices(arc.format).is_empty();
        self.archive_form(arc, cmd, special);
    }
    pub(super) fn archive_form(&mut self, arc: Arc<Archive>, cmd: Cmd, special: bool) {
        match cmd {
            Cmd::Test => self.run(Operation::Test(arc)),
            Cmd::Info => {
                let methods = arc
                    .entries
                    .iter()
                    .filter(|v| !v.method.is_empty())
                    .map(|v| v.method.as_str())
                    .collect::<std::collections::BTreeSet<_>>();
                let raw = arc
                    .entries
                    .iter()
                    .filter(|e| !e.dir())
                    .try_fold(0u64, |n, e| n.checked_add(e.size?));
                let packed = arc.layer_size();
                let shown = |n: Option<u64>| n.map(size).unwrap_or_else(|| "–".into());
                use Argument::{Count, Raw, Text};
                let mut info = if arc.format == Format::Zip
                    && self.browser.archive().is_some_and(|a| Arc::ptr_eq(a, &arc))
                {
                    let mut form = Dialog::named(
                        Sheet::Document(DocumentDialog::Names(arc.clone())),
                        "form.info",
                        &[Button::Ok, Button::Decode],
                    );
                    let choice = ZIP_ENCODINGS
                        .iter()
                        .position(|s| *s == arc.zip_encoding())
                        .unwrap_or_default();
                    form.fields.push(Field::choice(
                        "encoding",
                        "zip.names",
                        ZIP_ENCODINGS,
                        choice,
                    ));
                    form.focus_button(Button::Ok);
                    form
                } else {
                    Dialog::named(Sheet::Message, "form.info", &[Button::Ok])
                };
                info.lines.push(arc.logical_name());
                info.message(Message::new(
                    "archive.summary",
                    [
                        ("format", Raw(arc.format.name().into())),
                        ("entries", Count("archive.entries", arc.entries.len())),
                        ("volumes", Count("archive.volumes", arc.parts.len())),
                    ],
                ));
                info.message(Message::new(
                    "archive.size",
                    [("size", Raw(shown(raw))), ("packed", Raw(shown(packed)))],
                ));
                let methods = if methods.is_empty() {
                    "–".to_owned()
                } else {
                    methods.into_iter().collect::<Vec<_>>().join(" / ")
                };
                info.message(Message::new("archive.methods", [("methods", Raw(methods))]));
                let yes_no = |yes| Text(if yes { "form.yes" } else { "form.no" });
                info.message(Message::new(
                    "archive.encryption",
                    [
                        ("data", yes_no(arc.encrypted())),
                        ("names", yes_no(arc.header_encrypted)),
                    ],
                ));
                if arc.warnings != 0 {
                    info.message(Message::new(
                        "archive.warning",
                        [("code", Raw(format!("{:X}", arc.warnings)))],
                    ));
                }
                let problem = self
                    .browser
                    .archive()
                    .filter(|current| Arc::ptr_eq(current, &arc))
                    .and(self.browser.view.catalog.unsafe_reason.as_ref());
                if let Some(reason) = problem {
                    info.message(Message::error(reason.clone()));
                } else if let Some(reason) = arc.delete_block() {
                    info.message(Message::text(reason));
                } else {
                    info.message(Message::text("form.delete_hint"));
                }
                self.push(info);
            }
            Cmd::Extract => {
                let mut scopes = Vec::new();
                // A delayed disk Read owns a separate Arc, even if the user
                // has entered the same disk file in another navigation.
                let from_view = self
                    .browser
                    .archive()
                    .is_some_and(|current| Arc::ptr_eq(current, &arc));
                if from_view {
                    for scope in [Scope::Selected, Scope::Folder, Scope::Current] {
                        if let Ok(s) = self.browser.extraction_scope(scope) {
                            scopes.push(s)
                        }
                    }
                }
                let filtered = from_view && self.browser.view.location.filter.is_some();
                if !filtered && !(from_view && self.browser.view.catalog.unsafe_reason.is_some()) {
                    scopes.push(ExtractionScope::archive(&arc));
                }
                if special && !filtered {
                    if scopes.is_empty() {
                        scopes.push(ExtractionScope::archive(&arc));
                    }
                    for policy in MemberPolicy::choices(arc.format) {
                        scopes.push(ExtractionScope {
                            scope: Scope::Resolve(*policy),
                            selection: Arc::new(Selection::all()),
                            summary: None,
                        });
                    }
                }
                if scopes.is_empty() {
                    self.fail(Error::option("hint.range"));
                    return;
                }
                let choice = Field::choice(
                    "scope",
                    "form.scope",
                    scopes.iter().map(ExtractionScope::label_id),
                    0,
                );
                let mut d = Dialog::named(
                    Sheet::Extract {
                        arc: arc.clone(),
                        scopes,
                    },
                    "cmd.Extract",
                    &[Button::Ok, Button::Close, Button::Roots],
                );
                d.fields = vec![
                    Field::text("path", "form.dest", arc.suggested.display().to_string()),
                    Field::link("browse", Button::Browse),
                    choice,
                    conflict_choice(self.prefs.conflict),
                ];
                #[cfg(any(windows, target_os = "linux"))]
                if arc.chain.is_empty() {
                    d.fields.push(Field::check("background", "form.bg", false));
                }
                d.fields.push(Field::check("smart", "form.smart", false));
                self.push(d);
                self.changed();
            }
            _ => (),
        }
    }
    pub fn changed(&mut self) {
        if self.dialogs.is_empty() && self.focus == Focus::Address {
            self.address_changed(false);
        }
        if self.dialogs.last().is_some_and(|d| {
            matches!(
                d.sheet,
                Sheet::Document(DocumentDialog::Names(_) | DocumentDialog::Decoded(..))
            )
        }) {
            self.press(Button::Decode);
            return;
        }
        if let Some(d) = self.dialogs.last_mut() {
            d.clear_problem();
            if d.suggestion.is_some() {
                d.target_edited = true;
            }
            d.show = d.index("show") == 1;
        }
        let lang = self.language();
        if let Some(d) = self.dialogs.last_mut()
            && d.edit_table().is_some()
        {
            d.sync_table(lang);
            self.dirty = true;
            return;
        }
        if let Some(d) = self.dialogs.last_mut()
            && let Sheet::Extract { arc, .. } = &d.sheet
        {
            let smart = d.index("smart") == 1;
            let path = Path::new(d.get("path"));
            let suggested = arc.suggested.clone();
            let replacement = if smart && d.smart_parent.is_none() && path == suggested {
                arc.path.parent().map(Path::to_owned)
            } else if !smart && d.smart_parent.as_deref() == Some(path) {
                Some(suggested)
            } else {
                None
            };
            if !smart {
                d.smart_parent = None;
            }
            if let Some(target) = replacement {
                if smart {
                    d.smart_parent = Some(target.clone());
                }
                d.set("path", target.display().to_string());
            }
            for f in &mut d.fields {
                if f.id == "path" {
                    f.label = if smart { "extract.parent" } else { "form.dest" }.into();
                }
                if f.id == "conflict" {
                    f.disabled = smart.then_some("extract.new_only");
                }
            }
        }
        self.refresh_mapping();
        self.refresh_form();
        self.refresh_space();
        self.refresh_pack_preview();
        if self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Batch { .. }))
        {
            self.refresh_batch();
        }
        self.dirty = true;
    }
    fn submit_address(&mut self) {
        let value = expand_path_text(&self.address.text);
        match Place::parse(&value, &self.current_dir()) {
            Ok(loc) => self.travel(loc.into(), None),
            Err(e) => self.fail(e),
        }
    }
    pub fn request_exit(&mut self) {
        #[cfg(feature = "integration")]
        if self.cancel_integration_write() {
            return;
        }
        self.stop_preflight();
        if self.saves.blocked() || self.pending_exit {
            return;
        }
        if self.busy() || self.is_loading() || self.dialogs.iter().any(|d| d.continuation.is_some())
        {
            if !self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.sheet, Sheet::Exit))
            {
                let mut d = Dialog::named(Sheet::Exit, "form.exit", &[Button::Close, Button::Quit]);
                d.message(Message::text("form.exitnote"));
                self.push(d)
            }
        } else {
            self.exit_after_work();
        }
    }
    pub(super) fn end_waits(&mut self) {
        if self.pending_exit {
            self.stop_navigation(false);
            self.stop_picker();
            for d in std::mem::take(&mut self.dialogs) {
                if let Some((c, _)) = d.continuation {
                    match d.sheet {
                        Sheet::Extract { arc, .. } => self.cancel_form(&c, &arc, "cmd.Extract"),
                        Sheet::Delete { arc, .. } => self.cancel_form(&c, &arc, "cmd.Delete"),
                        _ => {
                            c.cancel();
                            c.finish(Phase::Cancelled);
                        }
                    }
                }
            }
            self.pending_exit = false;
        }
    }
    pub(super) fn exit_after_work(&mut self) {
        self.end_waits();
        if self.confirm_transfer_exit() {
            return;
        }
        if !self.terminal
            && self.prefs.remember_directory
            && self.last_open.is_some()
            && self.last_open != self.prefs.last
        {
            self.prefs.last = self.last_open.clone();
            if let Err(e) = self.persist(self.prefs.clone(), SaveGroup::Recent) {
                self.fail(e);
            }
            return;
        }
        self.exit = true;
    }
}
pub const POLICIES: [Conflict; 6] = [
    Conflict::Ask,
    Conflict::Fail,
    Conflict::Skip,
    Conflict::Rename,
    Conflict::Overwrite,
    Conflict::Newer,
];
pub(crate) fn conflict_choice(value: Conflict) -> Field {
    Field::choice(
        "conflict",
        "form.conflict",
        POLICIES.map(Conflict::label_id),
        POLICIES.iter().position(|&p| p == value).unwrap(),
    )
}
impl Ui {
    fn select_folder(&mut self, p: PathBuf) {
        self.pop();
        self.finish_native(Some(p));
    }
    pub fn close_dialog(&mut self) {
        #[cfg(feature = "integration")]
        if self.cancel_integration_write() {
            return;
        }
        if self.saves.blocked() {
            self.saves.cancel();
            return;
        }
        if let Some(d) = self.dialogs.last_mut()
            && d.options.take().is_some()
        {
            self.invalidate_input();
            return;
        }
        if self.manage_button(Button::Close) {
            return;
        }
        if let Some(d) = self.pop() {
            match d.sheet {
                Sheet::Password { job } => {
                    if job {
                        self.cancel_job()
                    } else {
                        self.stop_navigation(true)
                    }
                    self.message = self.language().text("form.password_cancel").into();
                }
                Sheet::Directory { .. } => self.stop_picker(),
                Sheet::Open => self.stop_navigation(true),
                Sheet::Batch { .. } => self.stop_batch(),
                Sheet::Tasks => {
                    self.queue_manager_open = false;
                    self.queue_rows.clear();
                }
                Sheet::Extract { arc, .. } => {
                    if let Some((control, _)) = d.continuation {
                        self.cancel_form(&control, &arc, "cmd.Extract")
                    }
                }
                Sheet::Delete { arc, .. } => {
                    if let Some((control, _)) = d.continuation {
                        self.cancel_form(&control, &arc, "cmd.Delete")
                    }
                }
                Sheet::Packing(_) => {
                    if let Some((control, _)) = d.continuation {
                        control.finish(Phase::Cancelled);
                    }
                }
                Sheet::Conflict => {
                    if let Some(j) = &self.job {
                        j.control.cancel();
                    }
                }
                _ => (),
            }
        }
    }
    fn button(&mut self, b: Button) -> Result<()> {
        use Button::*;
        use std::result::Result::Ok as Success;
        if b == Ok && self.dialogs.last().is_some_and(|d| !d.range_ready()) {
            return Success(());
        }
        let queue_manager = self.queue_manager_open
            && self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.sheet, Sheet::Tasks | Sheet::QueueActions { .. }));
        if !queue_manager
            && matches!(b, Pause | Resume | Cancel)
            && !b.enabled(self.progress().map(|p| p.phase))
        {
            return Success(());
        }
        if b == Close {
            let returning = self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.sheet, Sheet::Exit));
            self.close_dialog();
            if returning && self.dialogs.is_empty() {
                if self.busy() {
                    self.progress_dialog()
                } else if self.nav.is_some() {
                    self.show_reader()
                }
            }
            return Success(());
        }
        if b == Explain {
            if let Some(d) = self.dialogs.last().filter(|d| !d.error.is_empty()) {
                let mut detail = Dialog::named(Sheet::Message, "button.details", &[Button::Ok]);
                detail.title(Message::text(Button::Explain.label_id()));
                if let Some((_, msg)) = &d.problem {
                    detail.message(msg.clone());
                } else {
                    detail.lines.push(d.error.clone());
                }
                detail.message(Message::text("form.close_back"));
                self.push(detail);
            }
            return Success(());
        }
        if self.queue_handle_button(b)? {
            return Success(());
        }
        #[cfg(feature = "integration")]
        if self.integration_button(b)? {
            return Success(());
        }
        if self.view_button(b)?
            || self.manage_button(b)
            || self.transfer_button(b)?
            || self.document_button(b)?
            || self.business(b)?
        {
            return Success(());
        }
        let language = self.language();
        let Some(d) = self.dialogs.last_mut() else {
            return Success(());
        };
        let dir = d.directory.clone();
        d.clear_problem();
        match b {
            Rescue => {
                if let Sheet::Repair(source) = &d.sheet {
                    let form = Dialog::salvage(
                        source.clone(),
                        Binding {
                            external: None,
                            source: d.binding.source.clone(),
                            engine: None,
                        },
                    );
                    self.pop();
                    self.push(form);
                }
            }
            Browse | ChooseFile => {
                if !self.terminal {
                    self.native = Some(if b == ChooseFile {
                        PlatformRequest::File
                    } else {
                        PlatformRequest::Folder
                    });
                    return Success(());
                }
                let path = resolve_input(&dir, d.get(d.browse_key));
                self.picker(path, false);
            }
            OpenFolder if d.delivery.is_some() => {
                let path = d.delivery.take().unwrap();
                self.pop();
                self.travel(Place::disk(path).into(), None);
            }
            Roots if matches!(d.sheet, Sheet::Extract { .. }) => {
                let Sheet::Extract { arc, .. } = &d.sheet else {
                    unreachable!()
                };
                let mut choices = Vec::new();
                for path in std::iter::once(d.directory.as_path())
                    .chain((d.index("smart") == 0).then_some(arc.suggested.as_path()))
                    .chain(self.browser.directory_history())
                {
                    if path.is_absolute() && !choices.iter().any(|p| p == path) {
                        choices.push(path.to_owned());
                    }
                }
                let lines = choices.iter().map(|p| p.display().to_string()).collect();
                let mut places = Dialog::named(
                    Sheet::Destinations(choices),
                    "extract.locations",
                    &[Button::Close, Button::Ok, Button::Go],
                );
                places.lines = lines;
                places.focus = 1;
                let base = d.directory.clone();
                let input = expand_path_text(d.get("path"));
                self.complete_destination(base, input, places);
            }
            Go if matches!(d.sheet, Sheet::Destinations(_)) => {
                let Sheet::Destinations(paths) = &d.sheet else {
                    unreachable!()
                };
                let path = paths
                    .get(d.chosen)
                    .ok_or_else(|| Error::option("nav.history_pick"))?
                    .clone();
                self.pop();
                self.picker(path, false);
            }
            Go | Up | Roots | New | OpenFolder => {
                if let Sheet::Directory { dir: folder, paths } = &d.sheet {
                    match b {
                        Roots => self.picker(PathBuf::new(), true),
                        Up => {
                            let p = folder.parent().map(Path::to_owned).unwrap_or_default();
                            self.picker(p, true)
                        }
                        Go => {
                            let p = normal(&resolve_input(folder, d.get("path")))?;
                            self.picker(p, true)
                        }
                        New => {
                            if folder.as_os_str().is_empty() {
                                return Err(Error::option("nav.drive_error"));
                            }
                            let mut sub = Dialog::named(Sheet::NewDir, "form.newdir", &[Ok, Close]);
                            sub.fields.push(Field::text("name", "form.dirname", ""));
                            self.push(sub)
                        }
                        OpenFolder => {
                            if let Some(p) = paths.get(d.chosen).cloned() {
                                if d.lines.get(d.chosen).is_some_and(|v| {
                                    !v.starts_with('[')
                                        && v != ".."
                                        && !folder.as_os_str().is_empty()
                                }) {
                                    self.select_folder(p)
                                } else {
                                    self.picker(p, true)
                                }
                            }
                        }
                        _ => (),
                    }
                }
            }
            Ok => match &d.sheet {
                Sheet::Destinations(paths) => {
                    let path = paths
                        .get(d.chosen)
                        .ok_or_else(|| Error::option("nav.history_pick"))?
                        .clone();
                    self.select_folder(path);
                }
                Sheet::History => {
                    let address = d
                        .lines
                        .get(d.chosen)
                        .ok_or_else(|| Error::option("nav.history_pick"))?
                        .clone();
                    self.pop();
                    self.focus = Focus::Address;
                    self.address.set(address);
                }
                Sheet::Help
                | Sheet::Message
                | Sheet::QueueDetails { .. }
                | Sheet::Tasks
                | Sheet::Preview
                | Sheet::Hashes
                | Sheet::Details => {
                    self.pop();
                }
                Sheet::Directory { dir, paths } => {
                    if self.picker_job.is_some() {
                        return Err(Error::option("nav.wait_read"));
                    }
                    let p = if d.focus == 0 {
                        normal(&resolve_input(dir, d.get("path")))?
                    } else if let Some(p) = paths.get(d.chosen).filter(|_| {
                        d.lines.get(d.chosen).is_some_and(|v| v != "..") && d.focus == 1
                    }) {
                        p.clone()
                    } else {
                        dir.clone()
                    };
                    if p.as_os_str().is_empty() {
                        return Err(Error::option("nav.history_error"));
                    }
                    self.select_folder(p);
                }
                Sheet::NewDir => {
                    let name = d.get("name").to_owned();
                    validate_component(&name)?;
                    if let Some(Dialog {
                        sheet: Sheet::Directory { dir, .. },
                        ..
                    }) = self.dialogs.iter().rev().nth(1)
                    {
                        let parent = dir.clone();
                        self.pop();
                        self.picker_at(parent, true, Some(name));
                    }
                }
                Sheet::Salvage(source) => {
                    if d.get("output").trim().is_empty() {
                        return Err(Error::option("repair.destination"));
                    }
                    let source = source.clone();
                    let target = normal(&resolve_input(&dir, d.get("output")))?;
                    d.invalid_field = Some("output");
                    let form = self.pop().unwrap();
                    self.start_bound(
                        Operation::Salvage(source, target),
                        Control::default(),
                        None,
                        form.binding.clone(),
                    );
                    self.job.as_mut().unwrap().retry_form = Some(form);
                }
                Sheet::Repair(source) => {
                    if d.binding.engine != self.rar_identity {
                        return Err(preflight::engine_changed());
                    }
                    if d.suggestion.is_some() {
                        return Err(Error::option("recovery.wait"));
                    }
                    if d.get("output").trim().is_empty() {
                        return Err(Error::option("error.rev"));
                    }
                    let source = source.clone();
                    let target = normal(&resolve_input(&dir, d.get("output")))?;
                    d.invalid_field = Some("output");
                    let form = self.pop().unwrap();
                    self.start_bound(
                        Operation::Repair(source, target, form.recovery.clone()),
                        Control::default(),
                        None,
                        form.binding.clone(),
                    );
                    self.job.as_mut().unwrap().retry_form = Some(form);
                }
                Sheet::Open => {
                    let value = expand_path_text(d.get("path"));
                    let place = Place::parse(&value, &dir)?;
                    self.travel(place.into(), None);
                }
                Sheet::Password { job } => {
                    let job = *job;
                    let pass = Secret::new(d.get("pass").into());
                    validate_password(&pass)?;
                    self.pop();
                    self.retry(pass, job)
                }
                Sheet::Find => {
                    let query = d.get("query").to_owned();
                    if query.is_empty() {
                        return Err(Error::option("nav.search_query"));
                    }
                    let filter = Some(Filter {
                        query,
                        recursive: d.index("recursive") == 1,
                    });
                    self.pop();
                    self.travel(
                        Location {
                            place: self.browser.place().clone(),
                            filter,
                        },
                        None,
                    )
                }
                _ => (),
            },
            Rename | Skip | Overwrite | Newer => {
                let all = d.index("all") == 1;
                if b == Rename
                    && let Some(name) = d.manual_name()?
                {
                    self.job
                        .as_ref()
                        .ok_or_else(|| Error::option("task.stale"))?
                        .control
                        .rename_once(name)?;
                } else if let Some(j) = &self.job {
                    j.control.answer(
                        match b {
                            Rename => Conflict::Rename,
                            Skip => Conflict::Skip,
                            Newer => Conflict::Newer,
                            _ => Conflict::Overwrite,
                        },
                        all,
                    )
                }
                self.pop();
            }
            Pause | Resume => {
                if let Some(j) = &self.job {
                    if matches!(j.control.snapshot().phase, Phase::Paused | Phase::Pausing) {
                        j.control.resume()
                    } else {
                        j.control.try_pause()?
                    }
                }
            }
            Cancel if matches!(d.sheet, Sheet::Reading(_)) => {
                self.stop_navigation(true);
                self.message = self.language().text("nav.stop_read").into()
            }
            Cancel | Quit => {
                if b == Quit {
                    self.pending_exit = true;
                    self.pop();
                    if !self.busy() {
                        self.exit_after_work();
                        return Success(());
                    }
                }
                self.cancel_job()
            }
            Hide => {
                self.pop();
            }
            Expand | Collapse => {
                if let Sheet::Delete {
                    summary, hidden, ..
                } = &mut d.sheet
                    && let Some(item) = d.buttons.iter_mut().find(|item| **item == b)
                {
                    if b == Expand {
                        d.lines.append(hidden);
                        *item = Collapse;
                    } else {
                        *hidden = d.lines.split_off(*summary);
                        *item = Expand;
                    }
                    d.top = 0;
                    self.invalidate_input();
                }
            }
            Details if matches!(d.sheet, Sheet::Tasks) => {
                if let Some(record) = self.history.iter().rev().nth(d.chosen) {
                    let mut view = Dialog::named(Sheet::Message, "form.task", &[Ok, Copy]);
                    for line in record {
                        view.message(line.clone());
                    }
                    self.push(view);
                }
            }
            Details => {
                let mut details = Dialog::named(Sheet::Details, "form.detail", &[Ok]);
                details.lines = self.progress_details();
                self.push(details)
            }
            Copy => {
                self.clipboard = Some(d.copy_text.clone().unwrap_or_else(|| {
                    d.lines
                        .iter()
                        .enumerate()
                        .map(|(i, s)| localized_line(language, d, i, s))
                        .collect::<Vec<_>>()
                        .join("\n")
                }));
                self.message = language
                    .text(if self.terminal {
                        "nav.copied_hint"
                    } else {
                        "nav.copied"
                    })
                    .into();
                d.clear_problem();
            }
            _ => (),
        }
        Success(())
    }
    pub fn press(&mut self, b: Button) {
        if self.saves.blocked() {
            if matches!(b, Button::Close | Button::Cancel) {
                self.saves.cancel();
            }
            return;
        }
        self.dirty = true;
        if let Err(e) = self.button(b) {
            if b == Button::Ok
                && let Some(d) = self.dialogs.last_mut()
            {
                d.focus_pack_error(&e);
            }
            self.fail(e)
        }
    }
    fn pack_help(&mut self) {
        let mut help = Dialog::named(Sheet::Message, "compact.pack.help", &[Button::Ok]);
        for id in [
            "compact.pack.instructions",
            "form.password_note",
            "form.pattern_hint",
            "pack.unavailable",
        ] {
            help.message(Message::text(id));
        }
        if let Some(d) = self.dialogs.last()
            && let Sheet::Add { sources } = &d.sheet
        {
            if let Some(input) = &d.binding.external {
                help.lines.extend(input.names().iter().cloned());
            } else {
                help.lines
                    .extend(sources.iter().map(|p| p.display().to_string()));
            }
        }
        self.push(help);
    }
    fn pack_page(&mut self, page: usize) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if !matches!(d.sheet, Sheet::Add { .. }) || d.options.is_some() {
            return;
        }
        if page >= 4 {
            d.set_problem(
                self.prefs.language.current(),
                Message::text("pack.unavailable"),
            );
            return;
        }
        d.pack_focus[d.pack_page] = d.focus;
        d.pack_page = page;
        d.first_field_row = 0;
        d.focus = d.pack_focus[page];
        if d.focus == 0 && page != 0 {
            d.focus = d
                .fields
                .iter()
                .position(|f| {
                    d.visible_field(f)
                        && f.disabled.is_none()
                        && !matches!(f.id, "name" | "path" | "browse" | "preset" | "advanced")
                })
                .unwrap_or(0);
        }
        if d.fields
            .get(d.focus)
            .is_some_and(|f| !d.visible_field(f) || f.disabled.is_some())
        {
            d.tab(1);
        }
        self.invalidate_input();
    }
    fn dialog_key(&mut self, k: &str) {
        if self.view_key(k) || self.table_key(k) {
            return;
        }
        if self.queue_handle_key(k) {
            return;
        }
        if self.bound(Cmd::Help, k)
            && self.dialogs.last().is_some_and(|d| {
                matches!(d.sheet, Sheet::Add { .. }) && d.options.is_none() && d.error.is_empty()
            })
        {
            self.pack_help();
            return;
        }
        let d = self.dialogs.last_mut().unwrap();
        if k == "escape" {
            self.close_dialog();
            return;
        }
        if matches!(d.sheet, Sheet::Extract { .. })
            && d.focus == 0
            && matches!(k, "ctrl-space" | "alt-/")
        {
            self.press(Button::Roots);
            return;
        }
        if let Some(i) = d.options {
            if let Value::Option(values, n) = &mut d.fields[i].value {
                match k {
                    "enter" | "space" => {
                        *n = d.option_cursor;
                        d.options = None;
                        self.invalidate_input();
                        self.changed();
                    }
                    "up" | "left" | "shift-tab" => {
                        d.option_cursor = (d.option_cursor + values.len() - 1) % values.len()
                    }
                    "down" | "right" | "tab" => {
                        d.option_cursor = (d.option_cursor + 1) % values.len()
                    }
                    _ => (),
                }
            }
            return;
        }
        if matches!(d.sheet, Sheet::Add { .. }) && matches!(k, "ctrl-pageup" | "ctrl-pagedown") {
            let page = (d.pack_page + if k == "ctrl-pageup" { 3 } else { 1 }) % 4;
            self.pack_page(page);
            return;
        }
        if k == "f1" && !d.error.is_empty() {
            self.press(Button::Explain);
            return;
        }
        let directory = matches!(d.sheet, Sheet::Directory { .. });
        if k == "tab" || k == "shift-tab" {
            d.tab(if k == "tab" { 1 } else { -1 });
            return;
        }
        if directory && d.focus == 1 && k == "enter" {
            self.press(Button::OpenFolder);
            return;
        }
        if directory && d.focus != 0 && k == "backspace" {
            self.press(Button::Up);
            return;
        }
        let records = d.selectable_records();
        if !directory && !records && matches!(k, "pageup" | "pagedown") {
            let step = self.dialog_page as isize;
            d.move_lines(if k == "pageup" { -step } else { step });
            return;
        }
        // A batch destination is previewed live, so every edit has to rebuild
        // the plan list.
        let batch = matches!(d.sheet, Sheet::Batch { .. });
        if k == "enter" && d.fields.get(d.focus).is_some_and(|f| f.id == "rename_to") {
            if !d.get("rename_to").is_empty() {
                self.press(Button::Rename);
            }
            return;
        }
        if let Some(ed) = d.edit() {
            if k == "enter" {
                self.press(if directory { Button::Go } else { Button::Ok });
            } else {
                ed.key(k);
                if batch || matches!(k.trim_start_matches("shift-"), "backspace" | "delete") {
                    self.changed();
                }
            }
            return;
        }
        if matches!(k, "pageup" | "pagedown" | "home" | "end" | "up" | "down")
            && (directory || d.fields.is_empty())
        {
            if d.windowed() {
                match k {
                    "home" | "end" => d.edge(k == "end"),
                    "up" => d.move_lines(-1),
                    _ => d.move_lines(1),
                }
                return;
            }
            let last = d.scroll_last();
            let first = d.scroll_first();
            let n = if directory || records {
                &mut d.chosen
            } else {
                &mut d.top
            };
            *n = match k {
                "home" => 0,
                "end" => last,
                "up" => n.saturating_sub(1),
                "down" => *n + 1,
                "pageup" => n.saturating_sub(self.dialog_page),
                _ => *n + self.dialog_page,
            }
            .clamp(first, last);
            if directory || records {
                d.focus = 1;
            }
            return;
        }
        if matches!(k, "enter" | "space") {
            let btn = d.button().or_else(|| {
                if let Some(Field {
                    value: Value::Link(b),
                    ..
                }) = d.fields.get(d.focus)
                {
                    Some(*b)
                } else {
                    None
                }
            });
            if let Some(b) = btn {
                self.press(b)
            } else if k == "enter"
                && let Some(Field {
                    value: Value::Option(_, n),
                    ..
                }) = d.fields.get(d.focus)
            {
                d.option_cursor = *n;
                d.options = Some(d.focus);
                self.invalidate_input()
            } else if d.step(1) {
                self.changed()
            }
        } else if matches!(k, "left" | "right" | "up" | "down") {
            let delta = if matches!(k, "left" | "up") { -1 } else { 1 };
            if d.step(delta) {
                self.changed()
            } else {
                d.tab(delta)
            }
        }
    }
}
impl Ui {
    pub fn key(&mut self, k: &str, repeat: bool) {
        let k = k.trim_start_matches("plain-");
        if self.saves.blocked() {
            if matches!(k, "escape" | "ctrl-c") {
                self.saves.cancel();
            }
            return;
        }
        if repeat
            && !matches!(
                k,
                "up" | "down"
                    | "left"
                    | "right"
                    | "shift-up"
                    | "shift-down"
                    | "pageup"
                    | "pagedown"
                    | "backspace"
            )
        {
            return;
        }
        // Appearance shortcuts also work over an open menu or a form.
        // Preserve that surface and its current selection in this case.
        if let Some(cmd) = [Cmd::CycleTheme, Cmd::CycleLanguage]
            .into_iter()
            .find(|cmd| self.bound(*cmd, k))
        {
            if self.menu.is_some() || !self.dialogs.is_empty() {
                self.cycle_appearance(cmd == Cmd::CycleTheme);
            } else {
                self.execute(cmd);
            }
            return;
        }
        if matches!(k, "escape" | "ctrl-c")
            && self.preflight.is_some()
            && self.menu.is_none()
            && self.dialogs.is_empty()
        {
            self.stop_preflight();
            return;
        }
        // A keyboard action between two clicks starts a new interaction.
        self.last_click = None;
        self.capture = None;
        self.dirty = true;
        if self.terminal
            && k == "ctrl-v"
            && let Some(text) = self.clipboard.clone()
            && let Some(ed) = self.editor()
        {
            ed.insert(&text);
            self.changed();
            return;
        }
        if self.dialogs.is_empty() && self.menu.is_none() && self.focus == Focus::List {
            if k == "escape" && self.transferring(None) {
                self.cancel_job();
                return;
            }
            if k == "escape" && (self.cancel_paste() || self.stop_file_drag()) {
                return;
            }
            if !self.busy() && !self.is_loading() {
                if k == "alt-c"
                    && !self.terminal
                    && self.browser.archive().is_some()
                    && self.reason(Cmd::CopyFiles).is_none()
                {
                    self.choose_copy_range();
                    return;
                }
                // An unmarked disk row in a terminal keeps the existing
                // interrupt/exit shortcut. Use the menu to copy that row.
                if k == "ctrl-c"
                    && (!self.terminal
                        || self.browser.archive().is_some()
                        || !self.browser.pos.marked.is_empty())
                    && self.reason(Cmd::CopyFiles).is_none()
                {
                    self.execute(Cmd::CopyFiles);
                    return;
                }
                if k == "ctrl-v" {
                    self.execute(Cmd::PasteFiles);
                    return;
                }
            }
        }
        if k == "ctrl-c" {
            if self.terminal
                && self
                    .dialogs
                    .last()
                    .is_some_and(|d| matches!(d.sheet, Sheet::Exit))
            {
                self.pop();
            }
            if let Some(copy) = self.editor().and_then(|e| e.copy()) {
                self.clipboard = Some(copy);
                return;
            }
            if self.terminal
                && self
                    .dialogs
                    .last()
                    .is_some_and(|d| matches!(d.sheet, Sheet::Password { .. }))
            {
                self.close_dialog();
                return;
            }
            if self.terminal {
                if self.busy() {
                    if self.dialogs.last().is_some_and(|d| {
                        matches!(d.sheet, Sheet::Conflict | Sheet::Password { .. })
                    }) {
                        self.close_dialog();
                    } else {
                        self.cancel_job()
                    }
                } else if let Some(waiting) =
                    self.dialogs.iter().rposition(|d| d.continuation.is_some())
                {
                    while self.dialogs.len() > waiting {
                        self.close_dialog();
                    }
                } else if self.nav.is_some() {
                    self.stop_navigation(true);
                    self.message = self.language().text("nav.stop_read").into();
                } else if self.editor().is_none() {
                    // An empty text selection is a no-op. Preserve Ctrl+C as
                    // interrupt for active tasks and password continuations.
                    self.request_exit()
                }
            }
            return;
        }
        if self.terminal && k == "f10" && self.menu.is_none() && self.dialogs.is_empty() {
            // F10 must not close the app while a menu is open or a form is
            // waiting for an answer. The list shortcut "q" behaves the same.
            self.request_exit();
            return;
        }
        if let Some(menu) = self.menu {
            if self.menu_changed() {
                return;
            }
            let commands = &self.menu_snapshot;
            let n = commands.len();
            if n == 0 {
                self.close_menu();
                return;
            }
            self.menu_item %= n;
            match k {
                "escape" => self.return_context(),
                "left" if self.menu_parent.is_some() => self.return_context(),
                "right" if menu == Menu::Context && commands[self.menu_item] == Cmd::Actions => {
                    self.activate_menu(self.menu_item)
                }
                "tab" if menu == Menu::Context => self.menu_item = (self.menu_item + 1) % n,
                "shift-tab" if menu == Menu::Context => {
                    self.menu_item = (self.menu_item + n - 1) % n
                }
                "up" => self.menu_item = (self.menu_item + n - 1) % n,
                "down" => self.menu_item = (self.menu_item + 1) % n,
                "left" | "right" | "tab" | "shift-tab" => {
                    let idx = if let Menu::Main(i) = menu { i } else { 0 };
                    self.select_menu(
                        Menu::Main(
                            (idx + if k == "left" || k == "shift-tab" {
                                MENUS.len() - 1
                            } else {
                                1
                            }) % MENUS.len(),
                        ),
                        0,
                        0,
                    )
                }
                "enter" | "space" => self.activate_menu(self.menu_item),
                _ => (),
            }
            return;
        }
        if !self.dialogs.is_empty() {
            self.dialog_key(k);
            return;
        }
        if let Some(n) = k.strip_prefix("alt-").and_then(|s| s.parse::<usize>().ok())
            && (1..=9).contains(&n)
            && let Some(&id) = self.tabs.order.get(n - 1)
        {
            self.activate_tab(id);
            return;
        }
        if let Some(&cmd) = COMMANDS
            .iter()
            .find(|cmd| cmd.menu() == 5 && self.bound(**cmd, k))
            && !(self.focus == Focus::Address
                && matches!(k, "ctrl-shift-left" | "ctrl-shift-right"))
        {
            self.execute(cmd);
            return;
        }
        if self.focus == Focus::Tree && self.tree_key(k) {
            return;
        }
        if self.focus == Focus::Address && self.completion_key(k) {
            return;
        }
        if self.focus == Focus::Address && !matches!(k, "tab" | "shift-tab") {
            match k {
                "escape" => {
                    self.address.set(self.browser.address());
                    self.focus = Focus::List
                }
                "enter" => self.submit_address(),
                "down" | "alt-down" => self.execute(Cmd::History),
                _ => {
                    self.address.key(k);
                    if matches!(k, "backspace" | "delete") {
                        self.address_changed(false);
                    }
                }
            }
            return;
        }
        if k == "tab" || k == "shift-tab" {
            let mut zones = vec![
                Focus::List,
                Focus::Menu,
                Focus::Tools,
                Focus::Address,
                Focus::Header,
                Focus::Status,
            ];
            if !self.terminal && !self.prefs.show_toolbar {
                zones.retain(|z| *z != Focus::Tools);
            }
            if self.sidebar.visible {
                zones.push(Focus::Tree);
            }
            self.focus = zones[(zones.iter().position(|&v| v == self.focus).unwrap_or(0)
                + if k == "tab" { 1 } else { zones.len() - 1 })
                % zones.len()];
            self.active = 0;
            if self.focus == Focus::Address {
                self.address.select()
            }
            return;
        }
        if k == "escape" {
            #[cfg(feature = "integration")]
            if self.shell_loading() {
                self.stop_shell();
                self.stop_navigation(true);
                self.message = self.language().text("nav.stop_read").into();
                return;
            }
            if self.nav.is_some() {
                self.stop_navigation(true);
                self.message = self.language().text("nav.stop_read").into();
            } else if self.focus != Focus::List {
                self.focus = Focus::List
            } else if self.browser.view.location.filter.is_some() {
                self.execute(Cmd::Unfilter)
            } else {
                self.execute(Cmd::Clear)
            }
            return;
        }
        if self.focus != Focus::List && matches!(k, "left" | "right" | "enter" | "space" | "down") {
            let n = match self.focus {
                Focus::Tools => {
                    self.visible_tools
                        + usize::from(self.terminal || self.visible_tools < TOOLBAR.len())
                }
                Focus::Menu => MENUS.len(),
                Focus::Header => {
                    if self.browser.archive().is_some() {
                        6
                    } else {
                        4
                    }
                }
                _ => 1,
            };
            if k == "left" || k == "right" {
                if self.focus == Focus::Header {
                    let order = self.prefs.column_order;
                    let mut pos = order.iter().position(|&i| i == self.active).unwrap_or(0);
                    for _ in 0..order.len() {
                        pos = (pos + if k == "left" { order.len() - 1 } else { 1 }) % order.len();
                        let col = order[pos];
                        if col < n && self.prefs.visible[col] {
                            self.active = col;
                            break;
                        }
                    }
                } else {
                    self.active = (self.active + if k == "left" { n - 1 } else { 1 }) % n;
                }
            } else {
                match self.focus {
                    Focus::Menu => self.select_menu(Menu::Main(self.active % MENUS.len()), 0, 0),
                    Focus::Tools if self.active >= self.visible_tools => {
                        self.select_menu(Menu::More, 0, 0)
                    }
                    Focus::Tools => self.execute(self.toolbar()[self.active]),
                    Focus::Header => self.sort_by(self.active % n),
                    Focus::Status => self.execute(Cmd::Tasks),
                    _ => (),
                }
            }
            return;
        }
        // A chord the carrier cannot honor stays silent. The desktop has no
        // mouse capture, so Ctrl+G must not answer with an error either.
        if let Some(command) = COMMANDS.iter().find(|cmd| {
            !matches!(cmd, Cmd::CopyFiles | Cmd::PasteFiles)
                && self.bound(**cmd, k)
                && !(**cmd == Cmd::Mouse && !self.terminal)
        }) {
            self.execute(*command);
            return;
        }
        match k {
            "m" | "f9" => self.select_menu(Menu::Main(0), 0, 0),
            "q" | "f10" if self.terminal && self.focus == Focus::List => self.request_exit(),
            "left" => self.horizontal = self.horizontal.saturating_sub(4),
            "right" => self.horizontal = (self.horizontal + 4).min(768),
            _ => {
                let i = self.browser.pos.cursor;
                let next = match k.trim_start_matches("shift-") {
                    "up" => i.saturating_sub(1),
                    "down" => i + 1,
                    "home" => 0,
                    "end" => self.browser.count(),
                    "pageup" => i.saturating_sub(self.page),
                    "pagedown" => i + self.page,
                    _ => {
                        if self.focus == Focus::List {
                            self.type_to_locate(k.trim_start_matches("shift-"), Instant::now());
                        }
                        return;
                    }
                };
                self.browser.cursor(next, k.starts_with("shift-"));
                self.browser.ensure_visible(self.page);
            }
        }
    }
    fn text_pointer(&mut self, x: i32, left: i32, offset: usize, shift: bool) {
        let show = self.dialogs.last().is_some_and(|d| d.show);
        if let Some(ed) = self.editor() {
            let cell = offset.saturating_add_signed((x - left) as isize);
            ed.move_to(ed.byte_for_cell(cell, show), shift);
            self.dirty = true;
        }
    }
    pub fn pointer(&mut self, scene: &Scene, x: i32, y: i32, event: Pointer, mods: Mods) {
        if self.saves.blocked() {
            if event == Pointer::Up
                && matches!(
                    scene.hit(x, y),
                    Target::Cancel | Target::Button(Button::Close)
                )
            {
                self.saves.cancel();
            }
            return;
        }
        let hit = scene.hit(x, y);
        match event {
            Pointer::Left => self.events.left += 1,
            Pointer::Up => self.events.left_up += 1,
            Pointer::Right => self.events.right += 1,
            Pointer::RightUp => self.events.right_up += 1,
            Pointer::Wheel(_) | Pointer::Pan(_) => self.events.wheels += 1,
            Pointer::Move => (),
        }
        if matches!(event, Pointer::Wheel(_) | Pointer::Pan(_)) {
            self.capture = None;
            self.last_click = None;
        }
        if let Pointer::Pan(delta) = event {
            // A horizontal wheel must never act like Left or Right inside a
            // form, change a drop-down choice or move the edit caret.
            if self.menu.is_none() && self.dialogs.is_empty() && scene.list.contains(x, y) {
                self.horizontal = self.horizontal.saturating_add_signed(delta).min(768);
                self.dirty = true;
            }
            return;
        }
        if let Pointer::Wheel(n) = event {
            if self.menu.is_some() {
                if scene.terminal
                    && self.menu_snapshot.len() >= scene.h as usize
                    && matches!(hit, Target::MenuItem(_) | Target::Popup)
                {
                    self.menu_item = self
                        .menu_item
                        .saturating_add_signed(n.signum() as isize)
                        .min(self.menu_snapshot.len() - 1);
                    self.dirty = true;
                }
                return;
            }
            if let Some(d) = self.dialogs.last_mut() {
                if let Some(i) = d.options {
                    // A dropdown may extend beyond the parent dialog. No wheel
                    // input may reach the form or its list through the overlay.
                    if matches!(hit, Target::Option(_))
                        && let Value::Option(values, _) = &d.fields[i].value
                    {
                        d.option_cursor = d
                            .option_cursor
                            .saturating_add_signed(n.signum() as isize)
                            .min(values.len().saturating_sub(1));
                        self.dirty = true;
                    }
                } else if scene.modal_content.contains(x, y) {
                    if d.edit_table().is_some() {
                        d.table_step(n as isize);
                    } else if matches!(d.sheet, Sheet::Directory { .. }) || d.selectable_records() {
                        d.chosen = d
                            .chosen
                            .saturating_add_signed(n as isize)
                            .clamp(d.scroll_first(), d.scroll_last());
                        d.focus = 1;
                    } else {
                        d.move_lines(n as isize);
                    }
                    self.dirty = true;
                } else if scene.modal.contains(x, y) && d.scroll_fields(n as isize) {
                    self.invalidate_input();
                }
            } else if matches!(hit, Target::TreeNode(_)) {
                let s = &mut self.sidebar;
                s.top = s
                    .top
                    .saturating_add_signed(n as isize)
                    .min(s.len().saturating_sub(s.page));
                self.dirty = true;
            } else if matches!(hit, Target::Tab(_) | Target::CloseTab(_)) {
                self.execute(if n > 0 { Cmd::NextTab } else { Cmd::PrevTab });
            } else if scene.list.contains(x, y) {
                self.browser.scroll(n as isize, self.page);
                self.dirty = true
            }
            return;
        }
        if event == Pointer::Move {
            if let Some((left, offset)) = self.capture.as_ref().and_then(|c| c.text_drag) {
                self.text_pointer(x, left, offset, true);
                return;
            }
            if let Some(c) = &mut self.capture {
                if hit != c.target
                    || (x - c.at.0).abs() > scene.unit
                    || (y - c.at.1).abs() > scene.unit
                {
                    if !c.moved {
                        self.events.drags += 1;
                    }
                    c.moved = true;
                }
                match c.target {
                    Target::ResizeDialog if !c.right && c.moved && !self.terminal => {
                        if let Some(d) = self.dialogs.last_mut() {
                            d.extent = Some((
                                (2 * x - scene.w + 16).clamp(480, scene.w.max(480)),
                                (2 * y - scene.h + 16).clamp(300, scene.h.max(300)),
                            ));
                            self.dirty = true;
                        }
                    }
                    Target::TreeDivider => {
                        self.prefs.tree_width = (x / scene.unit).clamp(12, 64) as usize;
                        self.dirty = true;
                    }
                    Target::Divider(i) => {
                        self.prefs.resized[i] = true;
                        self.prefs.widths[i] =
                            (c.width as i32 + (x - c.at.0) / scene.unit).clamp(6, 128) as usize;
                        self.dirty = true;
                    }
                    Target::Scroll => {
                        self.browser.pos.top =
                            scene.scroll_to(y, self.browser.count() + 1, self.page);
                        self.dirty = true;
                    }
                    _ => (),
                }
            } else if let Some(Menu::Main(i)) = self.menu
                && let Target::Menu(j) = hit
                && i != j
            {
                self.select_menu(Menu::Main(j), x, y)
            } else if let Target::MenuItem(i) = hit {
                self.menu_item = i;
                self.dirty = true
            }
            return;
        }
        let right = matches!(event, Pointer::Right | Pointer::RightUp);
        if matches!(event, Pointer::Left | Pointer::Right) {
            let width = if let Target::Divider(i) = hit {
                scene
                    .tiles
                    .iter()
                    .find(|t| t.target == Target::Header(i))
                    .map_or(self.prefs.widths[i], |t| (t.area.w / scene.unit) as usize)
            } else {
                0
            };
            let mut text_drag = None;
            if self.terminal
                && !right
                && let Some(tile) =
                    scene.tiles.iter().rev().find(|t| {
                        t.area.contains(x, y) && t.role == Role::Editing && t.target == hit
                    })
                && matches!(hit, Target::Address | Target::Field(_))
            {
                let show = self.dialogs.last().is_some_and(|d| d.show);
                if let Some(ed) = self.editor() {
                    let offset = ed.first_cell(tile.area.w as usize, show);
                    text_drag = Some((tile.area.x, offset));
                    self.text_pointer(x, tile.area.x, offset, mods.shift);
                }
            }
            self.capture = Some(Capture {
                modifiers: mods,
                target: hit,
                right,
                at: (x, y),
                moved: false,
                width,
                text_drag,
            });
            return;
        }
        let Some(c) = self.capture.take() else { return };
        if !right
            && !c.right
            && (c.moved || c.target != hit)
            && self.dialogs.is_empty()
            && self.menu.is_none()
        {
            if !self.terminal && self.prefs.show_toolbar && c.target != hit && c.moved {
                let tool_at = |at: (i32, i32)| {
                    scene.tiles.iter().find_map(|tile| {
                        if let Decoration::Tool(cmd, _) = tile.decoration
                            && tile.area.contains(at.0, at.1)
                        {
                            self.toolbar().iter().position(|&v| v == cmd)
                        } else {
                            None
                        }
                    })
                };
                if let (Some(from), Some(to)) = (tool_at(c.at), tool_at((x, y))) {
                    let mut draft = self.prefs.clone();
                    if from < to {
                        draft.tool_order[from..=to].rotate_left(1);
                    } else {
                        draft.tool_order[to..=from].rotate_right(1);
                    }
                    if let Err(e) =
                        self.persist(draft, SaveGroup::Settings(Box::new(self.prefs.clone())))
                    {
                        self.fail(e);
                    }
                    return;
                }
            }
            match (&c.target, &hit) {
                (Target::Header(from), Target::Header(to))
                    if *from != 0 && *to != 0 && from != to =>
                {
                    let order = &mut self.prefs.column_order;
                    if let (Some(a), Some(b)) = (
                        order.iter().position(|i| i == from),
                        order.iter().position(|i| i == to),
                    ) {
                        if a < b {
                            order[a..=b].rotate_left(1);
                        } else {
                            order[b..=a].rotate_right(1);
                        }
                        self.dirty = true;
                    }
                    return;
                }
                (Target::Tab(id), Target::Tab(dest) | Target::CloseTab(dest)) => {
                    self.reorder_tab(*id, *dest);
                    return;
                }
                (Target::Tab(id), _)
                    if !self.terminal
                        && (x < 0
                            || x >= scene.w
                            || y < 0
                            || y >= scene.h
                            || y > scene.list.y + scene.row) =>
                {
                    self.activate_tab(*id);
                    self.execute(Cmd::DetachTab);
                    return;
                }
                (Target::Row(pos), Target::Tab(dest) | Target::CloseTab(dest))
                    if *pos > 0 && *dest != self.tab_id() =>
                {
                    self.browser.cursor(*pos, false);
                    if self
                        .browser
                        .row()
                        .is_some_and(|r| !self.browser.pos.marked.contains(&r.id))
                    {
                        self.browser.clear_marks();
                    }
                    self.transfer_to_tab(*dest, c.modifiers.shift || mods.shift);
                    return;
                }
                _ => (),
            }
        }
        if c.target != hit || c.right != right || c.moved || c.text_drag.is_some() {
            return;
        }
        self.dirty = true;
        if self.menu.is_some() && !matches!(hit, Target::MenuItem(_) | Target::Menu(_)) {
            self.close_menu();
            return;
        }
        if right && self.dialogs.is_empty() {
            if let Target::Tab(id) | Target::CloseTab(id) = hit {
                self.activate_tab(id);
                self.select_menu(Menu::Main(5), x, y);
                return;
            }
            if let Target::Row(pos) | Target::Mark(pos) = hit
                && pos > 0
            {
                self.browser.cursor(pos, false);
                if !self
                    .browser
                    .row()
                    .is_some_and(|r| self.browser.pos.marked.contains(&r.id))
                {
                    self.browser.pos.marked = Arc::default();
                    self.browser.toggle(pos)
                }
                self.focus = Focus::List;
                self.select_menu(Menu::Context, x, y);
            } else {
                self.select_menu(Menu::Blank, x, y)
            }
            return;
        }
        if right {
            return;
        }
        // Windows and VT hosts can omit modifier bits on release. A
        // modified selection gesture must never complete an opening click.
        let mods = Mods {
            ctrl: mods.ctrl || c.modifiers.ctrl,
            shift: mods.shift || c.modifiers.shift,
        };
        let simple = !mods.ctrl && !mods.shift;
        let double = self.last_click.take().is_some_and(|(t, time, g)| {
            simple
                && t == hit
                && time.elapsed() < Duration::from_millis(500)
                && g == self.browser.generation
        });
        if !double && simple {
            self.last_click = Some((hit.clone(), Instant::now(), self.browser.generation))
        }
        match hit {
            Target::Tab(id) => self.activate_tab(id),
            Target::CloseTab(id) => self.close_tab(id, true),
            Target::Completion(i) => self.accept_completion(i),
            Target::TreeNode(i) | Target::Branch(i) => self.visit_tree(i),
            Target::Menu(i) => {
                if self.menu == Some(Menu::Main(i)) {
                    self.close_menu()
                } else {
                    self.select_menu(Menu::Main(i), x, y)
                }
            }
            Target::MenuItem(i) => self.activate_menu(i),
            Target::More => self.select_menu(Menu::More, x, y),
            Target::Command(cmd) => self.execute(cmd),
            Target::Address => {
                if self.focus != Focus::Address {
                    self.execute(Cmd::Address)
                }
            }
            Target::EditSelectAll => {
                if let Some(ed) = self.editor() {
                    ed.select()
                }
            }
            Target::EditCopy => {
                if let Some(s) = self.editor().and_then(|ed| ed.copy()) {
                    self.clipboard = Some(s);
                    self.message = self.language().text("nav.copied_buffer").into();
                }
            }
            Target::EditPaste => self.key("ctrl-v", false),
            Target::ClearAddress => {
                self.address.set("");
                self.focus = Focus::Address;
                self.invalidate_input();
            }
            Target::ClearField(i) => {
                if let Some(d) = self.dialogs.last_mut() {
                    d.focus = i;
                    if let Some(ed) = d.edit() {
                        ed.set("")
                    }
                }
                self.invalidate_input();
                self.changed()
            }
            Target::OnlyCurrent => {
                if let Some(d) = self.dialogs.last_mut()
                    && let Sheet::Extract { scopes, .. } = &d.sheet
                    && let Some(n) = scopes.iter().position(|s| s.scope == Scope::Current)
                    && let Some(Field {
                        value: Value::Option(_, v),
                        ..
                    }) = d.fields.iter_mut().find(|f| f.id == "scope")
                {
                    *v = n;
                    d.focus_button(Button::Ok);
                    self.changed();
                }
            }
            Target::Go => self.submit_address(),
            Target::Restore => self.key("escape", false),
            Target::Row(pos) => {
                self.focus = Focus::List;
                let b = &mut self.browser;
                b.cursor(pos, mods.shift && pos > 0);
                if double {
                    self.events.doubles += 1;
                    self.open_row(false)
                } else if mods.ctrl && !mods.shift {
                    b.toggle(pos)
                } else if simple {
                    b.pos.marked = Arc::default();
                    b.toggle(pos);
                    if pos == 0 {
                        b.clear_marks()
                    }
                }
            }
            Target::Mark(pos) => {
                self.focus = Focus::List;
                if !double {
                    self.browser.toggle(pos);
                }
            }
            Target::All => {
                if self.browser.pos.marked.len() == self.browser.count() {
                    self.execute(Cmd::Clear)
                } else {
                    self.execute(Cmd::All)
                }
            }
            Target::TreeDivider if double => self.toggle_tree(),
            Target::Divider(i) if double => {
                use unicode_width::UnicodeWidthStr;
                let view = &self.browser.view;
                let lang = self.language();
                let col = COLUMNS[i];
                let mut width = lang.text(col.label_id()).width() + 4;
                let top = self
                    .browser
                    .pos
                    .top
                    .min((self.browser.count() + 1).saturating_sub(self.page));
                for row in (top..=self.browser.count())
                    .take(self.page)
                    .filter_map(|n| view.at(n))
                {
                    let cells = match i {
                        0 if view.location.filter.is_some() => view.partial(&row.id).width() + 5,
                        0 => row.name().width() + 5,
                        2 => row.kind_in(lang).width() + 3,
                        _ => row.value(col).width() + 3,
                    };
                    width = width.max(cells);
                }
                self.prefs.widths[i] = width.clamp(6, 128);
                self.prefs.resized[i] = true;
            }
            Target::Header(i) => self.sort_by(i),
            Target::Scroll => {
                self.browser.pos.top = scene.scroll_to(y, self.browser.count() + 1, self.page)
            }
            Target::ScrollBy(n) => self.browser.scroll(n, self.page),
            Target::Horizontal(n) => {
                self.horizontal = self.horizontal.saturating_add_signed(n).min(768)
            }
            Target::Cancel => self.close_dialog(),
            Target::Button(b) => self.press(b),
            Target::Field(i) => {
                if let Some(d) = self.dialogs.last_mut() {
                    if let Some(why) = d.fields[i].disabled {
                        d.set_problem(self.prefs.language.current(), Message::text(why));
                        return;
                    }
                    if matches!(d.fields[i].value, Value::Line(_)) {
                        return;
                    }
                    d.focus = i;
                    match &d.fields[i].value {
                        Value::Check(_) => {
                            d.step(1);
                            self.changed()
                        }
                        Value::Link(b) => {
                            let b = *b;
                            self.press(b)
                        }
                        Value::Option(_, n) => {
                            d.options = Some(i);
                            d.option_cursor = *n;
                            self.invalidate_input()
                        }
                        _ => (),
                    }
                }
            }
            Target::Option(i) => {
                if let Some(d) = self.dialogs.last_mut()
                    && let Some(f) = d.options.take()
                    && let Value::Option(_, n) = &mut d.fields[f].value
                {
                    *n = i;
                    self.invalidate_input();
                    self.changed()
                }
            }
            Target::EditMark(i) => self.table_click(i, true, false),
            Target::EditColumn(i) => self.sort_table(i),
            Target::Item(i) => {
                if self
                    .dialogs
                    .last()
                    .is_some_and(|d| d.edit_table().is_some())
                {
                    self.table_click(i, mods.ctrl, double);
                } else if let Some(d) = self.dialogs.last_mut() {
                    d.chosen = i;
                    d.focus = 1;
                    if matches!(d.sheet, Sheet::History | Sheet::Destinations(_)) {
                        self.press(Button::Ok)
                    } else if matches!(d.sheet, Sheet::Tasks) {
                        self.press(Button::Details)
                    } else if double {
                        self.press(Button::OpenFolder)
                    }
                }
            }
            Target::PackHelp => self.pack_help(),
            Target::PackPage(page) => self.pack_page(page),
            Target::FieldPage(n) => {
                if let Some(d) = self.dialogs.last_mut() {
                    let step = d.visible_field_rows.saturating_sub(1).max(1) as isize;
                    if d.scroll_fields(n * step) {
                        self.invalidate_input();
                    }
                }
            }
            Target::Page(n) => {
                if let Some(d) = self.dialogs.last_mut() {
                    if d.edit_table().is_some() {
                        d.table_step(n);
                    } else if matches!(d.sheet, Sheet::Directory { .. }) || d.selectable_records() {
                        d.chosen = d
                            .chosen
                            .saturating_add_signed(n)
                            .clamp(d.scroll_first(), d.scroll_last());
                        d.focus = 1;
                    } else {
                        d.move_lines(n);
                    }
                }
            }
            Target::Popup => {
                if let Some(d) = self.dialogs.last_mut()
                    && d.options.take().is_some()
                {
                    self.invalidate_input()
                }
            }
            Target::Background => {
                self.focus = Focus::List;
            }
            _ => (),
        }
    }
}
