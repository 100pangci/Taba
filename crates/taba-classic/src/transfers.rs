//! Transfer state belongs to a window. The command captures its source and
//! destination here; neither the OS callback nor a later keystroke retargets it.
use crate::*;
use std::collections::{HashSet, VecDeque};
use transfer::{FileSet, Incoming};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropZone {
    Open,
    Create,
    Append,
    Disk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SendKind {
    Clipboard,
    Drag,
}

pub enum FileRequest {
    CancelDrag,
    Begin(u64, SendKind),
    Publish(u64, SendKind, Arc<FileSet>),
    Read(u64),
}

#[derive(Clone)]
struct Clip {
    archive: Arc<Archive>,
    scope: Arc<Selection>,
    host: Option<String>,
    files: Option<Arc<FileSet>>,
}
#[derive(Default)]
pub(super) struct Session {
    pub native: bool,
    next: u64,
    read: Option<(u64, u64, DropZone)>,
    pub outgoing: VecDeque<FileRequest>,
    prepared: Option<(u64, SendKind, Clip)>,
    clipboard: Option<(u64, Clip)>,
    drag: Option<u64>,
    drag_error: Option<Error>,
}
pub(super) enum Action {
    Send {
        archive: Arc<Archive>,
        base: String,
        marked: Arc<HashSet<String>>,
        current: Option<String>,
        serial: u64,
        kind: SendKind,
        native: bool,
    },
    Import {
        paths: Vec<PathBuf>,
        zone: DropZone,
        generation: u64,
    },
}
pub(super) enum Event {
    Ready {
        archive: Arc<Archive>,
        scope: Arc<Selection>,
        host: Option<String>,
        serial: u64,
        kind: SendKind,
        data: Option<Arc<FileSet>>,
    },
    Input {
        input: Arc<Incoming>,
        paths: Vec<PathBuf>,
        open: bool,
        generation: u64,
    },
}

fn local_machine() -> String {
    #[cfg(target_os = "linux")]
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    safe_text(host.trim()).chars().take(128).collect()
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Send { .. } => "cmd.CopyFiles",
            Self::Import { .. } => "cmd.PasteFiles",
        }
    }
    pub fn object(&self) -> String {
        match self {
            Self::Send { archive, .. } => archive.logical_name(),
            Self::Import { paths, .. } => paths.len().to_string(),
        }
    }
    pub fn run(&self, pass: Option<&str>, c: &Control) -> Result<Event> {
        match self {
            Self::Send {
                archive,
                base,
                marked,
                current,
                serial,
                kind,
                native,
            } => {
                let mut entries = Vec::new();
                for id in marked.iter().chain(current.iter()) {
                    c.check()?;
                    let part = if base.is_empty() {
                        id.as_str()
                    } else {
                        id.strip_prefix(base)
                            .and_then(|s| s.strip_prefix('/'))
                            .ok_or_else(|| Error::option("hint.range"))?
                    };
                    entries.push(part.to_owned());
                }
                if entries.is_empty() {
                    return Err(Error::option("hint.range"));
                }
                let scope = Arc::new(Selection {
                    base: base.clone(),
                    entries,
                });
                let data = if *native {
                    Some(Arc::new(FileSet::prepare(archive, &scope, pass, c)?))
                } else {
                    archive.check_source_with(c)?;
                    mapping_summary_with_control(archive, &scope, c)?;
                    None
                };
                Ok(Event::Ready {
                    archive: archive.clone(),
                    scope,
                    host: (!native).then(local_machine),
                    serial: *serial,
                    kind: *kind,
                    data,
                })
            }
            Self::Import {
                paths,
                zone,
                generation,
            } => {
                let input = Arc::new(Incoming::read(paths.clone(), c)?);
                let open = match zone {
                    DropZone::Open => {
                        if paths.len() != 1 {
                            return Err(Error::option("error.single"));
                        }
                        true
                    }
                    DropZone::Disk => input.looks_like_archive()?,
                    _ => false,
                };
                let paths = input.paths().to_vec();
                Ok(Event::Input {
                    input,
                    paths,
                    open,
                    generation: *generation,
                })
            }
        }
    }
}

impl Ui {
    pub(super) fn begin_management_offer(&mut self) -> Option<u64> {
        if !self.transfers.native {
            return None;
        }
        self.transfers.next += 1;
        let serial = self.transfers.next;
        self.transfers
            .outgoing
            .push_back(FileRequest::Begin(serial, SendKind::Clipboard));
        Some(serial)
    }
    pub(super) fn copied_management_selection(&self) -> Option<(Arc<Archive>, Arc<Selection>)> {
        self.transfers
            .clipboard
            .as_ref()
            .map(|(_, clip)| (clip.archive.clone(), clip.scope.clone()))
    }
    pub fn enable_file_transfers(&mut self) {
        self.transfers.native = true
    }
    pub fn take_file_request(&mut self) -> Option<FileRequest> {
        self.transfers.outgoing.pop_front()
    }
    pub fn offer_feedback(&mut self, serial: u64, kind: SendKind, result: Result<()>) {
        if self.management_offer_feedback(serial, kind, &result) {
            if result.is_ok() {
                self.transfers.clipboard = None;
            }
            return;
        }
        if self
            .transfers
            .prepared
            .as_ref()
            .is_some_and(|(id, k, _)| *id == serial && *k == kind)
        {
            let (_, _, clip) = self.transfers.prepared.take().unwrap();
            match result {
                Ok(()) => {
                    if kind == SendKind::Clipboard {
                        self.clear_management_clipboard();
                        self.transfers.clipboard = Some((serial, clip));
                    } else {
                        self.transfers.drag = Some(serial);
                        self.transfers.drag_error = None;
                    }
                    self.message = self
                        .language()
                        .text(if kind == SendKind::Clipboard {
                            "transfer.ready"
                        } else {
                            "transfer.dragging"
                        })
                        .into();
                }
                Err(e) => self.message = self.language().diagnostic(&e),
            }
            self.dirty = true;
        }
    }
    /// An application can request an offer long after publication. A failed
    /// request doesn't transfer clipboard ownership or retire other offers.
    pub fn offer_send_failed(&mut self, serial: u64, error: Error) {
        if self.management_offer_failed(serial, &error) {
            return;
        }
        let drag = self.transfers.drag == Some(serial);
        if !drag
            && self
                .transfers
                .clipboard
                .as_ref()
                .is_none_or(|(id, _)| *id != serial)
        {
            return;
        }
        self.message = self.language().diagnostic(&error);
        if drag {
            self.transfers.drag_error = Some(error);
        }
        self.dirty = true;
    }
    pub fn offer_ended(&mut self, serial: u64, success: bool) {
        self.management_offer_ended(serial);
        if self
            .transfers
            .clipboard
            .as_ref()
            .is_some_and(|(id, _)| *id == serial)
        {
            self.transfers.clipboard = None;
            self.message = self.language().text("transfer.released").into();
        }
        if self.transfers.drag == Some(serial) {
            self.transfers.drag = None;
            self.message = if let Some(error) = self.transfers.drag_error.take() {
                self.language().diagnostic(&error)
            } else {
                self.language()
                    .text(if success {
                        "transfer.dropped"
                    } else {
                        "transfer.interrupted"
                    })
                    .into()
            };
        }
        self.dirty = true;
    }
    pub(super) fn has_session_files(&self) -> bool {
        self.transfers.clipboard.is_some()
    }
    pub fn can_receive_files(&self, zone: DropZone) -> bool {
        if self.busy() || self.is_loading() || !self.dialogs.is_empty() || self.menu.is_some() {
            return false;
        }
        match zone {
            DropZone::Open => true,
            DropZone::Append => self.reason(Cmd::Append).is_none(),
            DropZone::Create | DropZone::Disk => self.browser.archive().is_none(),
        }
    }
    pub fn receive_files(&mut self, zone: DropZone, generation: u64, paths: Result<Vec<PathBuf>>) {
        if generation != self.browser.generation || !self.can_receive_files(zone) {
            self.message = if zone == DropZone::Append {
                self.reason(Cmd::Append)
                    .unwrap_or_else(|| self.language().text("error.context").into())
            } else {
                self.language().text("error.context").into()
            };
            self.dirty = true;
            return;
        }
        let paths = match paths {
            Ok(v) => v,
            Err(e) => {
                self.message = self.language().diagnostic(&e);
                self.dirty = true;
                return;
            }
        };
        self.invalidate_input();
        self.focus = Focus::List;
        if zone == DropZone::Append {
            if let Some(a) = self.browser.archive().cloned() {
                self.plan_append(a, self.browser.place().base.clone(), paths)
            }
        } else {
            self.run(Operation::Transfer(Box::new(Action::Import {
                paths,
                zone,
                generation,
            })));
        }
    }
    pub fn files_read(&mut self, serial: u64, paths: Result<Vec<PathBuf>>) {
        if self.transfers.read.is_some_and(|(id, _, _)| id == serial) {
            let (_, generation, zone) = self.transfers.read.take().unwrap();
            if self.focus != Focus::List {
                self.message = self.language().text("error.context").into();
                self.dirty = true;
                return;
            }
            self.receive_files(zone, generation, paths);
        }
    }
    pub(super) fn choose_copy_range(&mut self) {
        let b = &self.browser;
        let count = b.pos.marked.len();
        if count == 0 || b.view.location.filter.is_some() {
            self.message = self
                .prefs
                .bindings
                .hint("transfer.batch_hint")
                .render(self.language());
            self.dirty = true;
            return;
        }
        let mut d = Dialog::named(
            Sheet::CopyRange(b.generation, b.selection_revision),
            "transfer.batch",
            &[Button::Ok, Button::Close],
        );
        d.message(Message::pair("transfer.total", count));
        d.message(self.prefs.bindings.hint("transfer.batch_hint"));
        d.fields.push(Field::text("first", "transfer.first", "1"));
        d.fields.push(Field::text("last", "transfer.last", ""));
        self.push(d)
    }

    pub(super) fn copy_files(&mut self, kind: SendKind) {
        self.copy_selection(kind, self.browser.pos.marked.clone())
    }
    fn copy_selection(&mut self, kind: SendKind, marked: Arc<HashSet<String>>) {
        let b = &self.browser;
        let Some(archive) = b.archive().cloned() else {
            return;
        };
        let current = if marked.is_empty() {
            b.row().map(|r| r.id.clone())
        } else {
            None
        };
        self.transfers.next += 1;
        let serial = self.transfers.next;
        let native = self.transfers.native;
        if native {
            self.transfers
                .outgoing
                .push_back(FileRequest::Begin(serial, kind))
        }
        let action = Action::Send {
            archive,
            base: b.place().base.clone(),
            marked,
            current,
            serial,
            kind,
            native,
        };
        self.run(Operation::Transfer(Box::new(action)));
        // A press-and-drag must keep its pointer grab. The status line shows
        // live progress. F8 can still open the job, Escape cancels it.
        if self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Progress))
        {
            self.pop();
        }
        self.message = self.language().text("transfer.prepare").into();
        self.dirty = true;
    }
    pub fn start_file_drag(&mut self, pos: usize) -> bool {
        if !self.transfers.native
            || self.is_loading()
            || self.busy()
            || !self.dialogs.is_empty()
            || self.menu.is_some()
            || self.browser.archive().is_none()
            || self.browser.view.at(pos).is_none()
        {
            return false;
        }
        self.invalidate_input();
        self.focus = Focus::List;
        let b = &mut self.browser;
        b.cursor(pos, false);
        if !b.row().is_some_and(|r| b.pos.marked.contains(&r.id)) {
            b.clear_marks();
            b.toggle(pos);
        }
        if self.reason(Cmd::CopyFiles).is_some() {
            return false;
        }
        self.copy_files(SendKind::Drag);
        true
    }
    pub(super) fn stop_file_drag(&mut self) -> bool {
        if self.transfers.drag.is_some() {
            self.transfers.outgoing.push_back(FileRequest::CancelDrag);
            return true;
        }
        false
    }
    pub fn cancel_file_drag(&mut self) {
        if self.transferring(Some(SendKind::Drag)) {
            self.cancel_job();
        }
    }
    pub(super) fn transferring(&self, kind: Option<SendKind>) -> bool {
        self.job.as_ref().is_some_and(|job| {
            matches!(&*job.op,Operation::Transfer(action)
            if matches!(**action,Action::Send{kind:k,..} if kind.is_none_or(|want|want==k)))
        })
    }
    pub(super) fn cancel_paste(&mut self) -> bool {
        if self.transfers.read.take().is_none() {
            return false;
        }
        self.message = self.language().text("error.cancelled").into();
        true
    }
    pub(super) fn paste_files(&mut self) {
        if self.transfers.native {
            self.transfers.next += 1;
            let id = self.transfers.next;
            let zone = if self.browser.archive().is_some() {
                DropZone::Append
            } else {
                DropZone::Create
            };
            self.transfers.read = Some((id, self.browser.generation, zone));
            self.transfers.outgoing.push_back(FileRequest::Read(id));
            self.message = self.language().text("transfer.reading").into();
        } else {
            self.session_extract();
        }
    }
    fn session_extract(&mut self) {
        let Some((_, clip)) = self.transfers.clipboard.clone() else {
            return;
        };
        let mut d = Dialog::named(
            Sheet::Extract {
                arc: clip.archive,
                scopes: vec![ExtractionScope {
                    scope: Scope::Selected,
                    selection: clip.scope,
                    summary: None,
                }],
            },
            "cmd.Extract",
            &[Button::Ok, Button::Close, Button::Roots],
        );
        d.fields = vec![
            Field::text(
                "path",
                "form.dest",
                self.current_dir().display().to_string(),
            ),
            Field::link("browse", Button::Browse),
            Field::choice("scope", "form.scope", [Scope::Selected.label_id()], 0),
            interaction::conflict_choice(self.prefs.conflict),
            Field::check("smart", "form.smart", false),
        ];
        self.push(d);
        self.changed();
    }
    pub(super) fn transfer_event(&mut self, event: Event) {
        match event {
            Event::Ready {
                archive,
                scope,
                host,
                serial,
                kind,
                data,
            } => {
                let clip = Clip {
                    archive,
                    scope,
                    host,
                    files: data.clone(),
                };
                if let Some(files) = data {
                    self.transfers.prepared = Some((serial, kind, clip));
                    self.transfers
                        .outgoing
                        .push_back(FileRequest::Publish(serial, kind, files));
                } else {
                    if kind == SendKind::Clipboard {
                        self.clear_management_clipboard();
                    }
                    self.message = self.language().format(
                        "transfer.session",
                        &[("host", clip.host.as_deref().unwrap_or_default())],
                    );
                    self.transfers.clipboard = Some((serial, clip));
                }
            }
            Event::Input {
                input,
                paths,
                open,
                generation,
            } => {
                if self.browser.generation != generation
                    || self.is_loading()
                    || !self.dialogs.is_empty()
                {
                    self.message = self.language().text("error.context").into();
                } else if open {
                    self.load_from(
                        Place::disk(&paths[0]).into(),
                        Travel::Visit,
                        None,
                        None,
                        true,
                        OpenFrom::Incoming(input),
                    );
                } else {
                    let directory = input.directory();
                    self.extended(Cmd::Add, Some((paths, directory)));
                    let dest = self.current_dir();
                    if let Some(d) = self.dialogs.last_mut() {
                        d.binding.source = None;
                        d.binding.external = Some(input);
                        d.directory = dest;
                        // The persistent worker protocol cannot carry this
                        // live clipboard lease or its verified root layout.
                        d.fields.retain(|f| f.id != "background");
                    }
                    self.changed();
                }
            }
        }
        self.dirty = true;
    }
    pub(super) fn confirm_transfer_exit(&mut self) -> bool {
        if !self.transfers.native || !self.has_session_files() {
            return false;
        }
        if !self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::TransferExit))
        {
            let mut d = Dialog::named(
                Sheet::TransferExit,
                "cmd.CopyFiles",
                &[Button::Close, Button::SaveCopy, Button::Quit],
            );
            d.message(Message::text("transfer.exit"));
            self.push(d);
        }
        true
    }
    pub(super) fn transfer_button(&mut self, button: Button) -> Result<bool> {
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        match (&d.sheet, button) {
            (Sheet::CopyRange(g, r), Button::Ok) => {
                let b = &self.browser;
                if (*g, *r) != (b.generation, b.selection_revision)
                    || self.reason(Cmd::CopyFiles).is_some()
                {
                    return Err(Error::option("error.context"));
                }
                let count = b.pos.marked.len();
                let number = |id| {
                    d.get(id)
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|n| (1..=count).contains(n))
                        .ok_or_else(|| Error::option("hint.range"))
                };
                let first = number("first")?;
                let last = number("last")?;
                if first > last {
                    return Err(Error::option("hint.range"));
                }
                let selected = (1..=b.count())
                    .filter_map(|i| b.view.at(i))
                    .map(|row| &row.id)
                    .filter(|name| b.pos.marked.contains(*name))
                    .skip(first - 1)
                    .take(last - first + 1)
                    .collect::<Vec<_>>();
                if selected.len() != last - first + 1 {
                    return Err(Error::option("error.context"));
                }
                let names = selected.iter().map(|s| (*s).clone()).collect();
                let mut prompt = Dialog::named(
                    Sheet::CopyConfirm(*g, *r, Arc::new(names)),
                    "transfer.batch",
                    &[Button::Close, Button::Apply],
                );
                prompt.message(Message::new(
                    "transfer.range",
                    [
                        ("first", Argument::Raw(first.to_string())),
                        ("last", Argument::Raw(last.to_string())),
                        ("count", Argument::Raw(selected.len().to_string())),
                        ("left", Argument::Raw((count - last).to_string())),
                    ],
                ));
                prompt.lines.push(safe_text(selected[0]));
                if selected.len() > 1 {
                    prompt.lines.push(safe_text(selected[selected.len() - 1]))
                }
                prompt.message(Message::text("transfer.next_batch"));
                prompt.focus_button(Button::Close);
                self.push(prompt)
            }
            (Sheet::CopyConfirm(g, r, selected), Button::Apply) => {
                if (*g, *r) != (self.browser.generation, self.browser.selection_revision)
                    || self.reason(Cmd::CopyFiles).is_some()
                {
                    return Err(Error::option("error.context"));
                }
                let selected = selected.clone();
                self.pop();
                self.pop();
                self.copy_selection(SendKind::Clipboard, selected);
            }
            (Sheet::TransferExit, Button::SaveCopy) => {
                self.pop();
                if let Some((_, clip)) = &self.transfers.clipboard
                    && let Some(files) = &clip.files
                {
                    let path = self.current_dir().join("Taba");
                    let mut d = Dialog::named(
                        Sheet::TransferExport(files.clone()),
                        "transfer.export",
                        &[Button::Ok, Button::Close],
                    );
                    d.lines.push(clip.archive.logical_name());
                    d.fields.push(Field::text(
                        "path",
                        "transfer.directory",
                        path.display().to_string(),
                    ));
                    self.push(d);
                } else {
                    self.message = self.language().text("transfer.released").into();
                }
            }
            (Sheet::TransferExport(files), Button::Ok) => {
                let value = d.get("path");
                if value.is_empty() {
                    return Err(Error::option("paths.empty"));
                }
                let action =
                    Operation::ExportFiles(files.clone(), resolve_input(&d.directory, value));
                let sheet = self.pop();
                self.run(action);
                self.job.as_mut().unwrap().retry_form = sheet;
            }
            (Sheet::TransferExit, Button::Quit) => {
                self.pop();
                // This is the explicit decision to close with an offer.
                // Do not call a system clipboard clear or reclaim ownership.
                self.transfers.clipboard = None;
                self.exit_after_work();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[test]
fn declined_drag_cannot_be_reported_as_a_success_after_a_send_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(
        dir.path(),
        false,
        Preferences {
            language: Language::English,
            ..Default::default()
        },
    );
    ui.transfers.drag = Some(7);
    ui.offer_send_failed(7, Error::option("transfer.pipe"));
    ui.offer_ended(7, true);
    assert_eq!(ui.message, Language::English.text("transfer.pipe"));
    assert!(!ui.stop_file_drag());
}
