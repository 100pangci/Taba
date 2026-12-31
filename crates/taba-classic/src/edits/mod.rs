//! Shared document commands. All filesystem, association, digest and codec
//! work runs on the existing cancellable job runner or the edit monitor.
use crate::*;
mod manage;
mod watch;
use watch::{Monitor, Notice, Request};

#[derive(Default)]
pub(super) struct Session {
    monitor: Option<Monitor>,
    pending: std::collections::VecDeque<Arc<edit::Snapshot>>,
    notice: Option<Message>,
    terminal: Option<Box<edit::Launch>>,
    terminal_copy: Option<Arc<edit::Copy>>,
}

#[derive(Clone)]
pub enum Origin {
    Disk(PathBuf),
    Member(Arc<Archive>, String),
    Saved(Arc<edit::Copy>),
}
impl Origin {
    fn label(&self) -> String {
        match self {
            Self::Disk(p) => p.display().to_string(),
            Self::Member(a, path) => {
                format!("{} » \\{}", a.logical_name(), path.replace('/', "\\"))
            }
            Self::Saved(copy) => copy.logical_name(),
        }
    }
}
pub enum DocumentDialog {
    Names(Arc<Archive>),
    Decoded(Arc<Archive>, Arc<Archive>),
    With(Origin),
    Pending(Vec<Arc<edit::Copy>>),
    Filter(Vec<Arc<edit::Copy>>),
    Batch(Vec<Arc<edit::Snapshot>>),
    Cleanup(Vec<Arc<edit::Snapshot>>),
    Check(Arc<edit::Snapshot>),
    Export(Arc<edit::Snapshot>),
    Discard(Arc<edit::Snapshot>),
    Append(Arc<Archive>, String),
    Confirm(Arc<Archive>, Arc<UpdatePlan>),
}

pub(super) enum Action {
    Decode(Arc<Archive>, usize),
    Install(Arc<Archive>, Arc<Archive>, Location, Sort),
    Open(Origin, edit::Editor),
    Pending,
    Inspect(Vec<Arc<edit::Copy>>, String),
    Clean(Vec<Arc<edit::Snapshot>>),
    Check(Arc<edit::Copy>),
    Write(Arc<edit::Snapshot>),
    Export(Arc<edit::Snapshot>, PathBuf),
    Discard(Arc<edit::Snapshot>),
    Plan(
        Arc<Archive>,
        String,
        Vec<PathBuf>,
        Option<(UpdateMode, String, String)>,
    ),
    Commit(Arc<Archive>, Arc<UpdatePlan>, bool),
}
pub(super) enum Event {
    Reindex(Arc<Archive>, Box<View>),
    Launched(Option<Arc<edit::Copy>>, Option<Box<edit::Launch>>),
    Dialog(Box<Dialog>),
    Updated(Arc<edit::Copy>),
    Discarded(String),
    Cleaned(Vec<String>, Box<Dialog>, bool),
    MemberChanges(PathBuf),
    Exported,
}
impl Action {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Decode(..) | Self::Install(..) => "zip.preview",
            Self::Open(..) => "cmd.OpenWith",
            Self::Inspect(..) => "edit.checking",
            Self::Clean(_) => "edit.clean",
            Self::Pending | Self::Check(_) => "cmd.Edits",
            Self::Write(_) => "edit.write",
            Self::Export(..) => "edit.save",
            Self::Discard(_) => "edit.discard",
            Self::Plan(..) | Self::Commit(..) => "cmd.Append",
        }
    }
    pub(super) fn object(&self) -> String {
        match self {
            Self::Decode(a, _) | Self::Install(a, ..) => a.logical_name(),
            Self::Open(origin, _) => origin.label(),
            Self::Inspect(..) | Self::Clean(_) | Self::Pending => String::new(),
            Self::Check(copy) => copy.logical_name(),
            Self::Write(snapshot) | Self::Discard(snapshot) | Self::Export(snapshot, _) => {
                snapshot.copy.logical_name()
            }
            Self::Plan(a, ..) | Self::Commit(a, ..) => a.logical_name(),
        }
    }
    pub(super) fn run(
        &self,
        password: Option<&str>,
        c: &Control,
        binding: &Binding,
    ) -> Result<Event> {
        match self {
            Self::Decode(a, index) => {
                let decoded = a.zip_names(ZIP_ENCODINGS[*index], c)?;
                let mut d = Dialog::named(
                    Sheet::Document(DocumentDialog::Decoded(a.clone(), decoded.clone())),
                    "zip.preview",
                    &[Button::Close, Button::Apply],
                );
                d.fields.push(Field::choice(
                    "encoding",
                    "zip.names",
                    ZIP_ENCODINGS,
                    *index,
                ));
                d.focus_button(Button::Close);
                d.message(Message::text("zip.rules"));
                for (i, entry) in decoded.entries.iter().enumerate() {
                    if d.lines.len() >= 26 {
                        break;
                    }
                    if i % 256 == 0 {
                        c.check()?
                    }
                    let old = &a.entries[i];
                    if entry.path != old.path || i < 3 {
                        d.lines.push(format!(
                            "{} → {}",
                            safe_text(&old.path),
                            safe_text(&entry.path)
                        ));
                    }
                }
                Ok(Event::Dialog(Box::new(d)))
            }
            Self::Install(old, new, loc, sort) => {
                let cat = Catalog::from_archive(new.clone(), c)?;
                let view = View::read(cat, loc.clone(), *sort, c)?;
                new.check_source_with(c)?;
                Ok(Event::Reindex(old.clone(), Box::new(view)))
            }
            Self::Open(origin, editor) => {
                let (copy, launch) = match origin {
                    Origin::Disk(path) => (None, edit::Launch::prepare(path, editor, c)?),
                    Origin::Member(a, path) => {
                        let (copy, launch) =
                            edit::Store::system()?.prepare_member(a, path, password, editor, c)?;
                        (Some(Arc::new(copy)), launch)
                    }
                    Origin::Saved(item) => {
                        item.file_stamp()?;
                        let launch = edit::Launch::prepare(&item.path(), editor, c)?;
                        (Some(item.clone()), launch)
                    }
                };
                let start = || -> Result<_> {
                    binding.verify(c)?;
                    c.check()?;
                    if launch.terminal() {
                        Ok(Some(Box::new(launch)))
                    } else {
                        launch.desktop()?;
                        Ok(None)
                    }
                };
                let terminal = start().map_err(|e| match &copy {
                    Some(item) => item.launch_error(e),
                    None => e,
                })?;
                Ok(Event::Launched(copy, terminal))
            }
            Self::Inspect(items, q) => manage::inspect(items, q, c),
            Self::Clean(items) => Ok(manage::clean(items, c)),
            Self::Pending => {
                let saved = edit::Store::existing()?
                    .map(|store| store.inventory(c))
                    .transpose()?
                    .unwrap_or_default();
                let count = saved.copies.len() + saved.damaged.len();
                let mut used = 0u64;
                let mut unknown = saved.damaged.len();
                let mut choices = Vec::with_capacity(saved.copies.len());
                for (i, item) in saved.copies.iter().enumerate() {
                    c.check()?;
                    let tag = match item.file_stamp() {
                        Ok(info) => {
                            used = used.saturating_add(info.size);
                            reference(item, &info)
                        }
                        Err(_) => {
                            unknown += 1;
                            format!("{}  ?", item.id())
                        }
                    };
                    choices.push(format!("{}.  {tag}  {}", i + 1, item.logical_name()));
                }
                let mut d = if saved.copies.is_empty() {
                    let mut d = Dialog::named(Sheet::Message, "cmd.Edits", &[Button::Ok]);
                    d.message(Message::text("edit.none"));
                    d
                } else {
                    let items = saved.copies.into_iter().map(Arc::new).collect();
                    let mut d = Dialog::named(
                        Sheet::Document(DocumentDialog::Pending(items)),
                        "cmd.Edits",
                        &[
                            Button::Ok,
                            Button::Reopen,
                            Button::Reveal,
                            Button::Inspect,
                            Button::Close,
                        ],
                    );
                    d.message(Message::text("edit.unchecked"));
                    d.message(Message::text("edit.retain"));
                    d.fields
                        .push(Field::choice("member", "edit.document", choices, 0));
                    d.focus_button(Button::Ok);
                    d
                };
                if count > 0 {
                    d.message(Message::new(
                        "edit.usage",
                        [
                            ("count", Argument::Raw(count.to_string())),
                            ("maximum", Argument::Raw(edit::MAX_COPIES.to_string())),
                            ("used", Argument::Raw(size(used))),
                            ("total", Argument::Raw(size(edit::TOTAL_BYTES))),
                            (
                                "left",
                                Argument::Raw(if unknown == 0 {
                                    size(edit::TOTAL_BYTES.saturating_sub(used))
                                } else {
                                    "?".into()
                                }),
                            ),
                            ("unknown", Argument::Raw(unknown.to_string())),
                        ],
                    ));
                    if count >= (edit::MAX_COPIES * 9).div_ceil(10)
                        || used >= edit::TOTAL_BYTES * 9 / 10
                    {
                        d.message(Message::text("edit.near_limit"));
                    }
                }
                if !saved.damaged.is_empty() {
                    d.message(Message::text("edit.invalid"));
                    d.lines
                        .extend(saved.damaged.into_iter().map(|p| p.display().to_string()));
                }
                Ok(Event::Dialog(Box::new(d)))
            }
            Self::Check(copy) => Ok(Event::Dialog(Box::new(review(Arc::new(copy.snapshot(c)?))))),
            Self::Write(snapshot) => Ok(Event::Updated(Arc::new(snapshot.apply(c)?))),
            Self::Export(snapshot, target) => {
                snapshot.export(target, c)?;
                Ok(Event::Exported)
            }
            Self::Discard(snapshot) => {
                snapshot.discard(c)?;
                Ok(Event::Discarded(snapshot.copy.id().into()))
            }
            Self::Plan(a, base, paths, mode) => {
                let input = transfer::Incoming::read(paths.clone(), c)?;
                let plan = Arc::new(if let Some((mode, include, exclude)) = mode {
                    let masks = |v: &String| {
                        if v.is_empty() {
                            vec![]
                        } else {
                            vec![v.clone()]
                        }
                    };
                    let filter = NameFilter::new(&masks(include), &masks(exclude))?;
                    input.verify(c)?;
                    let plan = UpdatePlan::append_mode(a, *mode, base, input.paths(), &filter, c)?;
                    input.verify(c)?;
                    plan
                } else {
                    input.append(a, base, c)?
                });
                let mut d = Dialog::named(
                    Sheet::Document(DocumentDialog::Confirm(a.clone(), plan.clone())),
                    "cmd.Append",
                    &[Button::Close, Button::Apply],
                );
                d.lines.push(a.logical_name());
                let preview = plan.preview();
                if !preview.deletions.is_empty() {
                    d.fields
                        .push(Field::check("sync_delete", "update.allow_delete", false));
                    d.message(Message::new(
                        "update.delete_count",
                        [("count", Argument::Raw(preview.deletions.len().to_string()))],
                    ));
                    d.lines
                        .extend(preview.deletions.iter().map(|name| format!("− {name}")));
                }
                d.message(Message::new(
                    "update.scope",
                    [
                        ("count", Argument::Raw(plan.targets().len().to_string())),
                        ("replace", Argument::Raw(plan.replacements().to_string())),
                    ],
                ));
                d.message(Message::new(
                    "update.required",
                    [("size", Argument::Raw(size(plan.required())))],
                ));
                // The scene formats only visible targets from this immutable plan.
                c.check()?;
                Ok(Event::Dialog(Box::new(d)))
            }
            Self::Commit(a, plan, allow_delete) => {
                let authorization = allow_delete.then(|| plan.confirmation_id());
                plan.commit_confirmed(a, true, authorization.as_deref(), c)?;
                Ok(Event::MemberChanges(a.path.clone()))
            }
        }
    }
}

// A user may have several checkouts of the same logical member. Lead
// with a stable short reference so they remain distinct on narrow screens.
// Only full copy identities and validated snapshots authorize operations.
fn reference(copy: &edit::Copy, version: &Stamp) -> String {
    let id = copy.id().get(4..12).unwrap_or("–");
    let date = version.modified.map(timestamp).unwrap_or_default();
    format!("[{id}]  {}  {date}", size(version.size))
}

fn describe(d: &mut Dialog, snapshot: &edit::Snapshot) {
    if snapshot.copy.encrypted_source() {
        d.message(Message::text("edit.plaintext"));
        d.lines.push(snapshot.copy.path().display().to_string());
    }
    d.lines.push(snapshot.copy.logical_name());
    d.lines.push(reference(&snapshot.copy, &snapshot.version));
}

fn review(snapshot: Arc<edit::Snapshot>) -> Dialog {
    let mut buttons = vec![Button::Later, Button::SaveCopy, Button::Discard];
    if snapshot.modified() && snapshot.copy.writable() {
        buttons.insert(0, Button::WriteBack);
    }
    let mut d = Dialog::named(
        Sheet::Document(DocumentDialog::Check(snapshot.clone())),
        if snapshot.modified() {
            "edit.detected"
        } else {
            "edit.same"
        },
        &buttons,
    );
    describe(&mut d, &snapshot);
    if !snapshot.copy.writable() {
        d.message(Message::text("edit.readonly"));
    }
    d.message(Message::text("edit.retain"));
    d.focus_button(Button::Later);
    d
}

impl Ui {
    // A shell must opt into process launch and recovery. Embedded views
    // without an edit session can still provide the built-in viewer.
    pub(super) fn can_launch(&self) -> bool {
        self.edits.monitor.is_some() && !self.browser.view.catalog.private_stage
    }
    pub fn resume_edits(&mut self) {
        self.edits.monitor.get_or_insert_with(Monitor::start);
    }
    fn track(&mut self, copy: Arc<edit::Copy>) {
        self.resume_edits();
        self.edits.pending.retain(|it| it.copy.id() != copy.id());
        if let Some(m) = &self.edits.monitor {
            let _ = m.tx.send(Request::Track(copy));
        }
    }
    pub(super) fn poll_edits(&mut self) {
        if let Some(m) = &self.edits.monitor {
            while let Ok(event) = m.rx.try_recv() {
                match event {
                    Notice::Recovered(count, false) => {
                        self.edits.notice = Some(Message::new(
                            "edit.recovered",
                            [("count", Argument::Raw(count.to_string()))],
                        ))
                    }
                    Notice::Recovered(_, true) => {
                        self.edits.notice = Some(Message::text("edit.invalid"))
                    }
                    Notice::Problem(e) => self.edits.notice = Some(Message::error(e)),
                    Notice::Stable { snapshot, prompt } => {
                        let id = snapshot.copy.id();
                        let reviewing = self.dialogs.iter().any(|d| {
                            matches!(&d.sheet, Sheet::Document(DocumentDialog::Check(old))
                                if old.copy.id() == id)
                        });
                        let pending = &mut self.edits.pending;
                        if !snapshot.modified() && !reviewing {
                            pending.retain(|item| item.copy.id() != id);
                        } else if let Some(old) = pending.iter_mut().find(|s| s.copy.id() == id) {
                            *old = snapshot;
                        } else if prompt || reviewing {
                            pending.push_back(snapshot);
                        }
                    }
                }
            }
        }
        if self.busy()
            || self.is_loading()
            || self.edits.terminal.is_some()
            || self.pending_exit
            || self.menu.is_some()
            || self.focus != Focus::List
            || self.capture.is_some()
        {
            return;
        }
        if let Some(d) = self.dialogs.last_mut() {
            if let Sheet::Document(DocumentDialog::Check(old)) = &d.sheet
                && let Some(i) = self
                    .edits
                    .pending
                    .iter()
                    .position(|state| state.copy.id() == old.copy.id())
                && let Some(new) = self.edits.pending.remove(i)
            {
                // Preserve the single prompt. Its controls now refer to the
                // latest stable version, so clear any earlier pointer capture.
                let token = d.token;
                *d = review(new);
                d.token = token;
                self.invalidate_input();
                self.dirty = true;
            }
            return;
        }
        if let Some(state) = self.edits.pending.pop_front() {
            self.push(review(state));
        } else if let Some(message) = self.edits.notice.take() {
            self.message = message.render(self.language());
            self.dirty = true;
        }
    }
    pub fn take_terminal_editor(&mut self) -> Option<edit::Launch> {
        self.edits.terminal.take().map(|launch| *launch)
    }
    pub fn editor_returned(&mut self, result: Result<()>) {
        self.invalidate_input();
        let saved = self.edits.terminal_copy.take();
        if let Err(e) = result {
            self.fail(match saved {
                Some(item) => item.launch_error(e),
                None => e,
            });
        }
        self.dirty = true;
    }
    fn document_action(&mut self, action: Action, binding: Binding) {
        self.start_bound(
            Operation::Document(Box::new(action)),
            Control::default(),
            None,
            binding,
        )
    }
    pub(super) fn document_event(&mut self, event: Event) {
        let mut refresh = None;
        let notice = match event {
            Event::Reindex(old, view) => {
                if self
                    .browser
                    .archive()
                    .is_some_and(|current| Arc::ptr_eq(current, &old))
                {
                    self.invalidate_input();
                    self.browser.install_decoded(*view);
                    self.address.set(self.browser.address());
                    self.browser.ensure_visible(self.page);
                    self.focus = Focus::List;
                }
                return;
            }
            Event::Dialog(d) => {
                self.push(*d);
                return;
            }
            Event::Launched(copy, editor) => {
                self.edits.terminal_copy = editor.as_ref().and(copy.clone());
                self.edits.terminal = editor;
                if let Some(copy) = copy {
                    let writable = copy.writable();
                    self.track(copy);
                    if writable {
                        "edit.launched"
                    } else {
                        "edit.open_readonly"
                    }
                } else {
                    "edit.local"
                }
            }
            Event::Updated(copy) => {
                refresh = Some(copy.location().source);
                self.track(copy);
                "edit.success"
            }
            Event::Exported => "edit.exported",
            Event::Cleaned(ids, dialog, _) => {
                for id in ids {
                    if let Some(m) = &self.edits.monitor {
                        let _ = m.tx.send(Request::Forget(id.clone()));
                    }
                    self.edits.pending.retain(|item| item.copy.id() != id);
                }
                self.push(*dialog);
                return;
            }
            Event::Discarded(id) => {
                if let Some(m) = &self.edits.monitor {
                    let _ = m.tx.send(Request::Forget(id.clone()));
                }
                self.edits.pending.retain(|item| item.copy.id() != id);
                "edit.removed"
            }
            Event::MemberChanges(path) => {
                refresh = Some(path);
                "update.success"
            }
        };
        if refresh.as_ref().is_some_and(|path| {
            let current = &self.browser.place().source;
            path == current || self.browser.archive().is_none() && path.parent() == Some(current)
        }) {
            self.load(
                self.browser.view.location.clone(),
                Travel::Refresh,
                None,
                None,
                true,
            );
            self.edits.notice = Some(Message::text(notice));
        } else {
            self.message = self.language().text(notice).into();
        }
        self.dirty = true;
    }
    pub(super) fn open_document(&mut self, explicit: bool) {
        let b = &self.browser;
        let Some(r) = b.row() else {
            return;
        };
        if self.busy() {
            self.message = self.language().text("error.busy").into();
            return;
        }
        let source = match b.archive() {
            Some(a) => Origin::Member(a.clone(), r.id.clone()),
            None => Origin::Disk(b.place().source.join(&r.id)),
        };
        let binding = Binding {
            external: None,
            source: b.snapshot(true),
            engine: None,
        };
        if explicit
            || self.terminal
            || r.encrypted
            || b.archive().is_some_and(|a| edit::protected_chain(a))
        {
            self.choose_application(source, binding);
        } else {
            self.document_action(Action::Open(source, edit::Editor::Default), binding);
        }
    }
    fn choose_application(&mut self, source: Origin, binding: Binding) {
        let title = source.label();
        let saved = !matches!(source, Origin::Disk(_));
        let protected = match &source {
            Origin::Member(a, _) => {
                edit::protected_chain(a) || self.browser.row().is_some_and(|r| r.encrypted)
            }
            Origin::Saved(copy) => copy.encrypted_source(),
            Origin::Disk(_) => false,
        };
        let read_only = match &source {
            Origin::Disk(_) => false,
            Origin::Saved(copy) => !copy.writable(),
            Origin::Member(..) => {
                self.browser.view.catalog.update_block.is_some()
                    || self.browser.view.catalog.unsafe_reason.is_some()
            }
        };
        let mut d = Dialog::named(
            Sheet::Document(DocumentDialog::With(source)),
            "cmd.OpenWith",
            &[Button::Ok, Button::Close],
        );
        d.binding = binding;
        d.lines.push(title);
        if protected {
            let Ok(root) = edit::Store::system_path() else {
                self.fail(Error::option("service.state"));
                return;
            };
            d.message(Message::text("edit.plaintext"));
            d.lines.push(root.display().to_string());
        }
        if read_only {
            d.message(Message::text("edit.readonly"));
        }
        if saved {
            d.message(Message::text("edit.retain"));
        }
        d.message(Message::text(if self.terminal {
            "edit.term_hint"
        } else {
            "edit.desktop_hint"
        }));
        let app = if self.terminal {
            std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "vim".into())
        } else {
            String::new()
        };
        d.fields.push(Field::text("program", "edit.app", app));
        if protected {
            d.focus_button(Button::Close);
        }
        self.push(d);
    }
    pub(super) fn show_edits(&mut self) {
        self.document_action(Action::Pending, Binding::default())
    }
    pub(super) fn append_prompt(&mut self) {
        let Some(a) = self.browser.archive().cloned() else {
            return;
        };
        let mut d = Dialog::named(
            Sheet::Document(DocumentDialog::Append(a, self.browser.place().base.clone())),
            "cmd.Append",
            &[Button::Ok, Button::Close],
        );
        d.lines.push(self.browser.address());
        d.message(Message::text("update.prompt"));
        d.fields.push(Field::text("path", "update.input", ""));
        d.fields.push(Field::link("browse", Button::Browse));
        if !self.terminal {
            d.fields.push(Field::link("file", Button::ChooseFile));
        }
        d.fields.push(Field::choice(
            "mode",
            "update.mode",
            [
                "update.add",
                "update.replace",
                "update.newer",
                "update.sync",
            ],
            0,
        ));
        d.fields.push(Field::text("include", "form.include", ""));
        d.fields.push(Field::text("exclude", "form.exclude", ""));
        self.push(d)
    }
    pub(super) fn plan_append(&mut self, a: Arc<Archive>, base: String, paths: Vec<PathBuf>) {
        self.document_action(Action::Plan(a, base, paths, None), Binding::default());
    }
    pub(super) fn document_button(&mut self, b: Button) -> Result<bool> {
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        let Sheet::Document(sheet) = &d.sheet else {
            return Ok(false);
        };
        use DocumentDialog::*;
        let action = match (sheet, b) {
            (Names(_), Button::Ok) => {
                self.pop();
                return Ok(true);
            }
            (Names(a) | Decoded(a, _), Button::Decode) => {
                Action::Decode(a.clone(), d.index("encoding"))
            }
            (Decoded(old, new), Button::Apply) => {
                if !self
                    .browser
                    .archive()
                    .is_some_and(|current| Arc::ptr_eq(current, old))
                {
                    return Err(Error::msg(Code::Changed, "model.changed"));
                }
                let mut loc = self.browser.view.location.clone();
                loc.place.base.clear();
                loc.filter = None;
                Action::Install(old.clone(), new.clone(), loc, self.browser.view.sort)
            }
            (With(source), Button::Ok) => {
                let program = d.get("program").trim();
                let editor = if self.terminal {
                    edit::Editor::Terminal(program.into())
                } else if program.is_empty() {
                    edit::Editor::Default
                } else {
                    edit::Editor::Desktop(program.into())
                };
                Action::Open(source.clone(), editor)
            }
            (Append(arc, base), Button::Ok) => {
                if d.get("path").trim().is_empty() {
                    return Err(Error::option("create.source"));
                }
                let path = resolve_input(&d.directory, d.get("path"));
                let arc = arc.clone();
                let base = base.clone();
                let mode = [
                    UpdateMode::Add,
                    UpdateMode::Replace,
                    UpdateMode::Update,
                    UpdateMode::Sync,
                ][d.index("mode")];
                let rules = (
                    mode,
                    d.get("include").to_owned(),
                    d.get("exclude").to_owned(),
                );
                self.pop();
                self.document_action(
                    Action::Plan(arc, base, vec![path], Some(rules)),
                    Binding::default(),
                );
                return Ok(true);
            }
            (Confirm(a, plan), Button::Apply) => {
                let allow = d.index("sync_delete") == 1;
                if d.fields.iter().any(|f| f.id == "sync_delete") && !allow {
                    return Err(Error::option("update.allow_delete"));
                }
                Action::Commit(a.clone(), plan.clone(), allow)
            }
            (Pending(entries), Button::Inspect) => {
                let mut form = Dialog::named(
                    Sheet::Document(Filter(entries.clone())),
                    "edit.inspect",
                    &[Button::Inspect, Button::Close],
                );
                form.fields.push(Field::text("query", "edit.filter", ""));
                form.message(Message::text("edit.scan"));
                self.pop();
                self.push(form);
                return Ok(true);
            }
            (Filter(items), Button::Inspect) => {
                Action::Inspect(items.clone(), d.get("query").to_owned())
            }
            (Batch(items), Button::Clean) => {
                let form = manage::confirm(items, d.get("numbers"))?;
                self.push(form);
                return Ok(true);
            }
            (Cleanup(items), Button::Clean) => {
                if d.index("closed") != 1 {
                    return Err(Error::option("edit.close_note"));
                }
                Action::Clean(items.clone())
            }
            (Pending(entries), Button::Ok | Button::Reopen | Button::Reveal) => {
                let item = entries[d.index("member")].clone();
                if b == Button::Reopen {
                    self.pop();
                    self.choose_application(Origin::Saved(item), Binding::default());
                    return Ok(true);
                }
                if b == Button::Reveal {
                    self.pop();
                    self.load(
                        item.location().into(),
                        Travel::Visit,
                        Some(item.member().path.clone()),
                        None,
                        true,
                    );
                    return Ok(true);
                }
                Action::Check(item)
            }
            (Check(_), Button::Later) => {
                self.pop();
                return Ok(true);
            }
            (Check(state), Button::WriteBack) if state.copy.writable() && state.modified() => {
                Action::Write(state.clone())
            }
            (Check(state), Button::SaveCopy) => {
                let mut d = Dialog::named(
                    Sheet::Document(Export(state.clone())),
                    "edit.save",
                    &[Button::Ok, Button::Close],
                );
                describe(&mut d, state);
                let name = leaf(&state.copy.member().path);
                let path = self.current_dir().join(name);
                d.fields.push(Field::text(
                    "path",
                    "form.saveas",
                    path.display().to_string(),
                ));
                self.push(d);
                return Ok(true);
            }
            (Check(state), Button::Discard) => {
                let mut d = Dialog::named(
                    Sheet::Document(Discard(state.clone())),
                    "edit.discard",
                    &[Button::Close, Button::Discard],
                );
                describe(&mut d, state);
                d.message(Message::text("edit.discard_note"));
                self.push(d);
                return Ok(true);
            }
            (Export(state), Button::Ok) => {
                if d.get("path").trim().is_empty() {
                    return Err(Error::option("edit.location"));
                }
                Action::Export(state.clone(), resolve_input(&d.directory, d.get("path")))
            }
            (Discard(state), Button::Discard) => Action::Discard(state.clone()),
            _ => return Ok(false),
        };
        let nested = matches!(sheet, Export(_) | Discard(_) | Cleanup(_));
        let binding = d.binding.clone();
        self.pop();
        if nested {
            self.pop();
        }
        self.document_action(action, binding);
        Ok(true)
    }
}
