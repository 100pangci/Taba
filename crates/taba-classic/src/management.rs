use crate::*;
use std::collections::HashSet;
use taba_core::manage;

#[derive(Default)]
pub(super) struct Session {
    next: u64,
    clipboard: Option<Arc<Clipboard>>,
    prepared: Option<(u64, Arc<Clipboard>, Arc<transfer::FileSet>)>,
    published: Option<u64>,
}

struct Source {
    location: manage::Location,
    selection: Selected,
    snapshot: Option<SourceSnapshot>,
}

enum Selected {
    Single(String, bool),
    Marked {
        catalog: Arc<Catalog>,
        order: Arc<Vec<usize>>,
        names: Arc<HashSet<String>>,
    },
    Relative(Arc<Selection>),
}

impl Source {
    fn len(&self) -> usize {
        match &self.selection {
            Selected::Single(..) => 1,
            Selected::Marked { names, .. } => names.len(),
            Selected::Relative(selection) => selection.entries.len(),
        }
    }

    fn binding(&self) -> Binding {
        Binding {
            source: self.snapshot.clone(),
            ..Default::default()
        }
    }

    fn verify(&self, control: &Control) -> Result<()> {
        self.binding().verify(control)
    }

    fn entries(&self, control: &Control) -> Result<Vec<String>> {
        let mut entries = Vec::new();
        let mut push = |id: &str, link: bool, relative: bool| -> Result<()> {
            control.check()?;
            if link {
                return Err(Error::msg(Code::UnsafePath, "transfer.invalid"));
            }
            let entry = match &self.location {
                manage::Location::Archive(_, base) if !base.is_empty() && !relative => id
                    .strip_prefix(base)
                    .and_then(|tail| tail.strip_prefix('/'))
                    .ok_or_else(|| Error::option("error.context"))?,
                _ => id,
            };
            entries.push(entry.to_owned());
            Ok(())
        };
        match &self.selection {
            Selected::Single(id, link) => push(id, *link, false)?,
            Selected::Marked {
                catalog,
                order,
                names,
            } => {
                for (position, &index) in order.iter().enumerate() {
                    if position.is_multiple_of(256) {
                        control.check()?;
                    }
                    let row = catalog
                        .rows
                        .get(index)
                        .ok_or_else(|| Error::option("error.context"))?;
                    if names.contains(&row.id) {
                        push(&row.id, row.link, false)?;
                    }
                }
                if entries.len() != names.len() {
                    return Err(Error::msg(Code::Changed, "error.context"));
                }
            }
            Selected::Relative(selection) => {
                for entry in &selection.entries {
                    push(entry, false, true)?;
                }
            }
        }
        if entries.is_empty() {
            return Err(Error::option("error.source"));
        }
        Ok(entries)
    }

    fn clipboard_directory(&self, directory: &Path, control: &Control) -> Result<PathBuf> {
        use std::path::Component;

        if !directory
            .components()
            .any(|part| part == Component::ParentDir)
        {
            return Ok(directory.to_owned());
        }
        self.verify(control)?;
        let resolved = resolve_parent_directory(directory, control)?;
        self.verify(control)?;
        Ok(resolved)
    }
}

fn resolve_parent_directory(directory: &Path, control: &Control) -> Result<PathBuf> {
    use std::path::Component;

    if !directory
        .components()
        .any(|part| part == Component::ParentDir)
    {
        return Ok(directory.to_owned());
    }
    if !directory.is_absolute() {
        return Err(Error::msg(Code::UnsafePath, "transfer.invalid").at(directory));
    }
    let mut spelling = PathBuf::new();
    let mut resolved = PathBuf::new();
    let mut ancestors = Vec::new();
    for component in directory.components() {
        control.check()?;
        spelling.push(component.as_os_str());
        ancestors.push((spelling.clone(), stamp(&spelling)?.id));
        match component {
            Component::ParentDir => {
                if resolved.file_name().is_some() {
                    resolved.pop();
                }
            }
            Component::CurDir => (),
            _ => resolved.push(component.as_os_str()),
        }
    }
    let changed = || Error::msg(Code::Changed, "paths.identity").at(directory);
    let original = ancestors.last().ok_or_else(changed)?.1;
    if stamp(&resolved)?.id != original {
        return Err(changed());
    }
    for (path, identity) in ancestors {
        control.check()?;
        if stamp(&path)?.id != identity {
            return Err(changed());
        }
    }
    if stamp(&resolved)?.id != original {
        return Err(changed());
    }
    Ok(resolved)
}

struct Clipboard {
    source: Arc<Source>,
    cut: bool,
    token: u64,
}

enum Intent {
    Rename(String),
    Delete,
    Transfer(manage::Location, bool),
}

struct Request {
    source: Arc<Source>,
    intent: Intent,
    label: &'static str,
    clipboard: Option<u64>,
}

impl Request {
    fn object(&self) -> String {
        let source = location_name(&self.source.location);
        match &self.intent {
            Intent::Rename(name) => format!("{source} → {name}"),
            Intent::Delete => source,
            Intent::Transfer(destination, _) => {
                format!("{source} → {}", location_name(destination))
            }
        }
    }

    fn plan(&self, control: &Control) -> Result<manage::Plan> {
        self.source.verify(control)?;
        let entries = self.source.entries(control)?;
        let source = match &self.source.location {
            manage::Location::Disk(directory) => {
                manage::Location::Disk(self.source.clipboard_directory(directory, control)?)
            }
            location => location.clone(),
        };
        match &self.intent {
            Intent::Rename(name) => {
                let [entry] = entries.as_slice() else {
                    return Err(Error::option("manage.single"));
                };
                manage::Plan::rename(source, entry, name, control)
            }
            Intent::Delete => manage::Plan::delete(source, entries, control),
            Intent::Transfer(destination, cut) => {
                let destination = match destination {
                    manage::Location::Disk(directory) => {
                        manage::Location::Disk(resolve_parent_directory(directory, control)?)
                    }
                    destination => destination.clone(),
                };
                manage::Plan::transfer(source, entries, destination, *cut, control)
            }
        }
    }
}

struct Prepared {
    request: Arc<Request>,
    plan: Arc<manage::Plan>,
    details: Vec<Message>,
}

type Destination = (u64, String, manage::Location);

enum Form {
    Rename(Arc<Source>),
    Destination(Arc<Source>, Vec<Destination>, bool),
    Preview(Arc<Prepared>),
    Confirm(Arc<Prepared>),
}

pub struct DialogState {
    form: Form,
}

impl DialogState {
    fn sheet(form: Form) -> Sheet {
        Sheet::Management(Arc::new(Self { form }))
    }
}

enum ActionKind {
    Capture(Arc<Clipboard>, Option<u64>),
    Inspect(Arc<Request>),
    Commit(Arc<Prepared>, bool),
}

pub(super) struct Action {
    kind: ActionKind,
}

pub(super) struct ClipboardEvent {
    clipboard: Arc<Clipboard>,
    serial: Option<u64>,
    files: Option<Arc<transfer::FileSet>>,
}

pub(super) enum Event {
    Preview(Box<Dialog>),
    Clipboard(Box<ClipboardEvent>),
    Written(Box<Report>),
}

impl Action {
    pub(super) fn label(&self) -> &'static str {
        match &self.kind {
            ActionKind::Capture(clipboard, _) if clipboard.cut => "cmd.CutFiles",
            ActionKind::Capture(..) => "cmd.CopyFiles",
            ActionKind::Inspect(request) => request.label,
            ActionKind::Commit(prepared, _) => prepared.request.label,
        }
    }

    pub(super) fn object(&self) -> String {
        match &self.kind {
            ActionKind::Capture(clipboard, _) => location_name(&clipboard.source.location),
            ActionKind::Inspect(request) => request.object(),
            ActionKind::Commit(prepared, _) => prepared.request.object(),
        }
    }

    // Inspect produces a confirmation for the view where it was requested.
    // Capture owns a snapshot of its source and belongs to the window.
    pub(super) fn inspecting(&self) -> bool {
        matches!(self.kind, ActionKind::Inspect(..))
    }

    pub(super) fn committing(&self) -> bool {
        matches!(self.kind, ActionKind::Commit(..))
    }

    pub(super) fn run(&self, control: &Control) -> Result<Event> {
        match &self.kind {
            ActionKind::Capture(clipboard, serial) => {
                let source = &clipboard.source;
                source.verify(control)?;
                let entries = source.entries(control)?;
                let files = match &source.location {
                    manage::Location::Disk(directory) => {
                        let directory = source.clipboard_directory(directory, control)?;
                        let paths = entries.iter().map(|entry| directory.join(entry)).collect();
                        if serial.is_some() {
                            Some(Arc::new(transfer::FileSet::local(paths, control)?))
                        } else {
                            transfer::Incoming::read(paths, control)?;
                            None
                        }
                    }
                    manage::Location::Archive(archive, base) => {
                        archive.check_source_with(control)?;
                        mapping_summary_with_control(
                            archive,
                            &Selection {
                                base: base.clone(),
                                entries,
                            },
                            control,
                        )?;
                        None
                    }
                };
                source.verify(control)?;
                control.check()?;
                Ok(Event::Clipboard(Box::new(ClipboardEvent {
                    clipboard: clipboard.clone(),
                    serial: *serial,
                    files,
                })))
            }
            ActionKind::Inspect(request) => {
                let plan = Arc::new(request.plan(control).map_err(|mut error| {
                    if matches!(error.code, Code::PasswordRequired | Code::WrongPassword) {
                        let path = error.path.take();
                        error = Error::msg(Code::Unsupported, "manage.encrypted");
                        error.path = path;
                    }
                    error
                })?);
                let mut details = vec![Message::raw(request.object())];
                let affected = plan.affected();
                details.push(Message::pair("manage.affected", affected.len()));
                for path in affected {
                    control.check()?;
                    details.push(Message::raw(safe_text(path)));
                }
                if !plan.conflicts().is_empty() {
                    details.push(Message::pair("manage.conflicts", plan.conflicts().len()));
                    for path in plan.conflicts() {
                        control.check()?;
                        details.push(Message::raw(safe_text(path)));
                    }
                }
                let prepared = Arc::new(Prepared {
                    request: request.clone(),
                    plan,
                    details,
                });
                let mut dialog = Dialog::named(
                    DialogState::sheet(Form::Preview(prepared.clone())),
                    request.label,
                    &[Button::Close, Button::Confirm, Button::Details],
                );
                describe(&mut dialog, &prepared, false);
                dialog.message(Message::text("manage.preview"));
                dialog.focus_button(Button::Close);
                control.check()?;
                Ok(Event::Preview(Box::new(dialog)))
            }
            ActionKind::Commit(prepared, overwrite) => Ok(Event::Written(Box::new(
                prepared.plan.commit(*overwrite, control)?,
            ))),
        }
    }
}

fn location_name(location: &manage::Location) -> String {
    match location {
        manage::Location::Disk(directory) => directory.display().to_string(),
        manage::Location::Archive(archive, base) => {
            format!("{} » /{base}", archive.logical_name())
        }
    }
}

fn same_location(left: &manage::Location, right: &manage::Location) -> bool {
    match (left, right) {
        (manage::Location::Disk(left), manage::Location::Disk(right)) => left == right,
        (
            manage::Location::Archive(left, left_base),
            manage::Location::Archive(right, right_base),
        ) => {
            left.path == right.path
                && left.chain == right.chain
                && left.stamps == right.stamps
                && left_base == right_base
        }
        _ => false,
    }
}

fn describe(dialog: &mut Dialog, prepared: &Prepared, conflicts_only: bool) {
    dialog.message(Message::new(
        "display.source",
        [(
            "path",
            Argument::Raw(location_name(&prepared.request.source.location)),
        )],
    ));
    match &prepared.request.intent {
        Intent::Rename(name) => dialog.message(Message::pair("manage.new_name", safe_text(name))),
        Intent::Transfer(destination, cut) => {
            dialog.message(Message::pair(
                "manage.destination",
                location_name(destination),
            ));
            dialog.message(Message::text(if *cut {
                "manage.move_note"
            } else {
                "manage.copy_note"
            }));
        }
        Intent::Delete => dialog.message(Message::text("manage.delete_note")),
    }
    let paths = if conflicts_only {
        Box::new(prepared.plan.conflicts().iter().map(String::as_str))
            as Box<dyn ExactSizeIterator<Item = &str>>
    } else {
        prepared.plan.affected()
    };
    let count = paths.len();
    dialog.message(Message::pair(
        if conflicts_only {
            "manage.conflicts"
        } else {
            "manage.affected"
        },
        count,
    ));
    for path in paths.take(8) {
        dialog.message(Message::raw(safe_text(path)));
    }
    if count > 8 {
        dialog.message(Message::text("manage.details_note"));
    }
    if !conflicts_only && !prepared.plan.conflicts().is_empty() {
        dialog.message(Message::pair(
            "manage.conflicts",
            prepared.plan.conflicts().len(),
        ));
    }
}

impl Ui {
    pub(super) fn manages_command(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Rename | Cmd::CutFiles | Cmd::CopyToTab | Cmd::MoveToTab => true,
            Cmd::Delete => self
                .browser
                .archive()
                .is_none_or(|archive| !archive.chain.is_empty()),
            Cmd::CopyFiles => self.browser.archive().is_none(),
            Cmd::PasteFiles => {
                self.management.clipboard.is_some()
                    || self.browser.archive().is_some()
                        && self.copied_management_selection().is_some()
            }
            _ => false,
        }
    }

    pub(super) fn manage_reason(&self, cmd: Cmd) -> Option<&'static str> {
        if !self.manages_command(cmd) {
            return None;
        }
        if self.busy() || self.saves.blocked() {
            return Some("error.busy");
        }
        if self.is_loading() || self.browser.place().source.as_os_str().is_empty() {
            return Some("nav.read");
        }
        let browser = &self.browser;
        if cmd == Cmd::PasteFiles {
            return if browser.archive().is_some() && browser.view.catalog.unsafe_reason.is_some() {
                Some("extract.ambiguity")
            } else if browser.archive().is_some() {
                browser.view.catalog.update_block
            } else {
                None
            };
        }
        let count = if browser.pos.marked.is_empty() {
            usize::from(browser.row().is_some())
        } else {
            browser.pos.marked.len()
        };
        if count == 0 {
            return Some("error.source");
        }
        if cmd == Cmd::Rename && count != 1 {
            return Some("manage.single");
        }
        if cmd == Cmd::Delete && browser.archive().is_some() && browser.pos.marked.is_empty() {
            return Some("error.mark");
        }
        if matches!(
            cmd,
            Cmd::Rename | Cmd::Delete | Cmd::CutFiles | Cmd::MoveToTab
        ) && browser.archive().is_some()
        {
            if browser.view.catalog.unsafe_reason.is_some() {
                return Some("extract.ambiguity");
            }
            if let Some(reason) = browser.view.catalog.update_block {
                return Some(reason);
            }
        }
        if matches!(cmd, Cmd::CopyToTab | Cmd::MoveToTab)
            && !self
                .tab_locations()
                .iter()
                .any(|(id, _, _)| *id != self.tab_id())
        {
            return Some("manage.no_tabs");
        }
        None
    }

    fn management_location(&self) -> Option<manage::Location> {
        let browser = &self.browser;
        if browser.place().source.as_os_str().is_empty() {
            return None;
        }
        Some(match browser.archive() {
            Some(archive) => {
                manage::Location::Archive(archive.clone(), browser.place().base.clone())
            }
            None => manage::Location::Disk(browser.place().source.clone()),
        })
    }

    fn management_source(&self) -> Result<Arc<Source>> {
        let browser = &self.browser;
        let location = self
            .management_location()
            .ok_or_else(|| Error::option("error.source"))?;
        let selection = if browser.pos.marked.len() > 1 {
            Selected::Marked {
                catalog: browser.view.catalog.clone(),
                order: browser.view.order.clone(),
                names: browser.pos.marked.clone(),
            }
        } else {
            let row = if let Some(id) = browser.pos.marked.iter().next() {
                browser
                    .view
                    .pos(id)
                    .and_then(|position| browser.view.at(position))
            } else {
                browser.row()
            }
            .ok_or_else(|| Error::option("error.source"))?;
            Selected::Single(row.id.clone(), row.link)
        };
        let snapshot = browser
            .snapshot(false)
            .ok_or_else(|| Error::option("error.source"))?;
        Ok(Arc::new(Source {
            location,
            selection,
            snapshot: Some(snapshot),
        }))
    }

    fn inspect_management(&mut self, request: Request) {
        let binding = request.source.binding();
        self.start_bound(
            Operation::Management(Box::new(Action {
                kind: ActionKind::Inspect(Arc::new(request)),
            })),
            Control::default(),
            None,
            binding,
        );
    }

    fn try_manage_command(&mut self, cmd: Cmd) -> Result<()> {
        if !self.dialogs.is_empty() {
            return Err(Error::option("error.context"));
        }
        if let Some(reason) = self.manage_reason(cmd) {
            return Err(Error::option(reason));
        }
        self.close_menu();
        match cmd {
            Cmd::PasteFiles => {
                let clipboard = self.management.clipboard.clone();
                let (source, cut, token) = if let Some(clipboard) = clipboard {
                    (
                        clipboard.source.clone(),
                        clipboard.cut,
                        Some(clipboard.token),
                    )
                } else {
                    let (archive, selection) = self
                        .copied_management_selection()
                        .ok_or_else(|| Error::option("transfer.empty"))?;
                    if std::env::var_os("TABA_UI_PROBE").is_some() {
                        eprintln!("TABA_UI files archive-selection resolved");
                    }
                    (
                        Arc::new(Source {
                            location: manage::Location::Archive(archive, selection.base.clone()),
                            selection: Selected::Relative(selection),
                            snapshot: None,
                        }),
                        false,
                        None,
                    )
                };
                let destination = self
                    .management_location()
                    .ok_or_else(|| Error::option("error.context"))?;
                self.inspect_management(Request {
                    source,
                    intent: Intent::Transfer(destination, cut),
                    label: cmd.message_id(),
                    clipboard: token,
                });
            }
            Cmd::Rename => {
                let source = self.management_source()?;
                let Selected::Single(entry, _) = &source.selection else {
                    return Err(Error::option("manage.single"));
                };
                let name = leaf(entry).to_owned();
                let mut dialog = Dialog::named(
                    DialogState::sheet(Form::Rename(source)),
                    cmd.message_id(),
                    &[Button::Ok, Button::Close],
                );
                dialog
                    .fields
                    .push(Field::text("name", "manage.new_name", name));
                dialog.message(Message::text("manage.rename_note"));
                self.push(dialog);
            }
            Cmd::Delete => {
                let source = self.management_source()?;
                self.inspect_management(Request {
                    source,
                    intent: Intent::Delete,
                    label: cmd.message_id(),
                    clipboard: None,
                });
            }
            Cmd::CopyFiles | Cmd::CutFiles => {
                let source = self.management_source()?;
                self.management.next = self.management.next.wrapping_add(1);
                let clipboard = Arc::new(Clipboard {
                    source: source.clone(),
                    cut: cmd == Cmd::CutFiles,
                    token: self.management.next,
                });
                let serial = if clipboard.cut {
                    None
                } else {
                    self.begin_management_offer()
                };
                self.start_bound(
                    Operation::Management(Box::new(Action {
                        kind: ActionKind::Capture(clipboard, serial),
                    })),
                    Control::default(),
                    None,
                    source.binding(),
                );
            }
            Cmd::CopyToTab | Cmd::MoveToTab => {
                let source = self.management_source()?;
                let source_label = location_name(&source.location);
                let affected = source.len();
                let destinations: Vec<_> = self
                    .tab_locations()
                    .into_iter()
                    .filter(|(id, _, _)| *id != self.tab_id())
                    .collect();
                if destinations.is_empty() {
                    return Err(Error::option("manage.no_tabs"));
                }
                let labels: Vec<_> = destinations
                    .iter()
                    .map(|(_, label, _)| safe_text(label))
                    .collect();
                let mut dialog = Dialog::named(
                    DialogState::sheet(Form::Destination(
                        source,
                        destinations,
                        cmd == Cmd::MoveToTab,
                    )),
                    cmd.message_id(),
                    &[Button::Ok, Button::Close],
                );
                dialog
                    .fields
                    .push(Field::choice("member", "manage.destination", labels, 0));
                dialog.focus_button(Button::Ok);
                dialog.message(Message::new(
                    "display.source",
                    [("path", Argument::Raw(source_label))],
                ));
                dialog.message(Message::pair("manage.affected", affected));
                dialog.message(Message::text("manage.target_note"));
                self.push(dialog);
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn manage_command(&mut self, cmd: Cmd) -> bool {
        if !self.manages_command(cmd) {
            return false;
        }
        if let Err(error) = self.try_manage_command(cmd) {
            self.fail(error);
        }
        true
    }

    pub(super) fn transfer_to_tab(&mut self, id: u64, cut: bool) {
        let command = if cut { Cmd::MoveToTab } else { Cmd::CopyToTab };
        let result = (|| {
            if self.busy() || self.is_loading() || !self.dialogs.is_empty() {
                return Err(Error::option("error.busy"));
            }
            if let Some(reason) = self.manage_reason(command) {
                return Err(Error::option(reason));
            }
            let (_, _, destination) = self
                .tab_locations()
                .into_iter()
                .find(|(target, _, _)| *target == id && *target != self.tab_id())
                .ok_or_else(|| Error::option("error.context"))?;
            let source = self.management_source()?;
            self.close_menu();
            self.inspect_management(Request {
                source,
                intent: Intent::Transfer(destination, cut),
                label: command.message_id(),
                clipboard: None,
            });
            Ok(())
        })();
        if let Err(error) = result {
            self.fail(error);
        }
    }

    fn try_manage_button(&mut self, button: Button) -> Result<bool> {
        let Some(dialog) = self.dialogs.last() else {
            return Ok(false);
        };
        let Sheet::Management(state) = &dialog.sheet else {
            return Ok(false);
        };
        let state = state.clone();
        if button == Button::Close {
            let dialog = self.pop().unwrap();
            if let Some((control, _)) = dialog.continuation
                && !control.snapshot().phase.terminal()
            {
                control.cancel();
                control.finish(Phase::Cancelled);
                if let Form::Preview(prepared) = &state.form {
                    self.management_cancelled(&control, &prepared.request);
                }
            }
            return Ok(true);
        }
        if !dialog.buttons.contains(&button) {
            return Ok(false);
        }
        match (&state.form, button) {
            (Form::Rename(source), Button::Ok) => {
                let name = dialog.get("name").to_owned();
                if let Err(error) = validate_component(&name) {
                    self.dialogs.last_mut().unwrap().invalid_field = Some("name");
                    return Err(error);
                }
                let request = Request {
                    source: source.clone(),
                    intent: Intent::Rename(name),
                    label: "cmd.Rename",
                    clipboard: None,
                };
                self.pop();
                self.inspect_management(request);
            }
            (Form::Destination(source, destinations, cut), Button::Ok) => {
                let (id, _, destination) = destinations
                    .get(dialog.index("member"))
                    .ok_or_else(|| Error::option("error.context"))?;
                if !self.tab_locations().iter().any(|(current, _, location)| {
                    current == id && same_location(location, destination)
                }) {
                    return Err(Error::option("error.context"));
                }
                let request = Request {
                    source: source.clone(),
                    intent: Intent::Transfer(destination.clone(), *cut),
                    label: if *cut {
                        "cmd.MoveToTab"
                    } else {
                        "cmd.CopyToTab"
                    },
                    clipboard: None,
                };
                self.pop();
                self.inspect_management(request);
            }
            (Form::Preview(prepared), Button::Confirm) => {
                let conflict = !prepared.plan.conflicts().is_empty();
                let mut dialog = Dialog::named(
                    DialogState::sheet(Form::Confirm(prepared.clone())),
                    if conflict {
                        "manage.confirm_overwrite"
                    } else {
                        "manage.confirm"
                    },
                    if conflict {
                        &[Button::Close, Button::Overwrite, Button::Details]
                    } else {
                        &[Button::Close, Button::Confirm]
                    },
                );
                describe(&mut dialog, prepared, conflict);
                if conflict {
                    dialog.message(Message::text("manage.overwrite_note"));
                }
                dialog.focus_button(Button::Close);
                self.push(dialog);
            }
            (Form::Preview(prepared) | Form::Confirm(prepared), Button::Details) => {
                let mut dialog = Dialog::named(
                    Sheet::Message,
                    "form.detail",
                    &[Button::Close, Button::Copy],
                );
                for message in &prepared.details {
                    dialog.message(message.clone());
                }
                self.push(dialog);
            }
            (Form::Confirm(prepared), Button::Confirm | Button::Overwrite) => {
                let parent = self
                    .dialogs
                    .iter()
                    .rev()
                    .nth(1)
                    .ok_or_else(|| Error::option("task.stale"))?;
                if !matches!(&parent.sheet, Sheet::Management(parent) if matches!(&parent.form, Form::Preview(current) if Arc::ptr_eq(current, prepared)))
                    || parent
                        .continuation
                        .as_ref()
                        .is_none_or(|(control, _)| control.snapshot().phase != Phase::Form)
                {
                    return Err(Error::option("task.stale"));
                }
                let prepared = prepared.clone();
                self.pop();
                let dialog = self.pop().unwrap();
                let (control, _) = dialog.continuation.unwrap();
                control.resume();
                let binding = prepared.request.source.binding();
                self.start_bound(
                    Operation::Management(Box::new(Action {
                        kind: ActionKind::Commit(prepared, button == Button::Overwrite),
                    })),
                    control,
                    None,
                    binding,
                );
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn manage_button(&mut self, button: Button) -> bool {
        match self.try_manage_button(button) {
            Ok(handled) => handled,
            Err(error) => {
                self.fail(error);
                true
            }
        }
    }

    fn management_cancelled(&mut self, control: &Control, request: &Request) {
        let progress = control.snapshot();
        let title = Message::new(
            "display.status",
            [
                ("action", Argument::Text(request.label)),
                ("phase", Argument::Text("phase.stopped")),
            ],
        );
        let history = vec![
            Message::new(
                "task.history",
                [
                    ("id", Argument::Raw(progress.id.to_string())),
                    ("title", Argument::Series(vec![title], "")),
                    (
                        "seconds",
                        Argument::Raw(format!("{:.1}", progress.elapsed.as_secs_f64())),
                    ),
                ],
            ),
            Message::raw(request.object()),
        ];
        if self.history.len() >= 20 {
            self.history.remove(0);
        }
        self.history.push(history);
        self.message = self.language().text("error.cancelled").into();
    }

    pub(super) fn management_event(&mut self, event: ClipboardEvent) {
        if let (Some(serial), Some(files)) = (event.serial, event.files) {
            self.management.prepared = Some((serial, event.clipboard, files.clone()));
            self.transfers.outgoing.push_back(FileRequest::Publish(
                serial,
                SendKind::Clipboard,
                files,
            ));
        } else {
            self.message = self
                .language()
                .text(if event.clipboard.cut {
                    "manage.cut_ready"
                } else {
                    "manage.copy_ready"
                })
                .into();
            self.management.clipboard = Some(event.clipboard);
            self.management.prepared = None;
            self.management.published = None;
        }
        self.dirty = true;
    }

    pub(super) fn clear_management_clipboard(&mut self) {
        self.management.clipboard = None;
        self.management.prepared = None;
        self.management.published = None;
    }

    pub(super) fn management_offer_feedback(
        &mut self,
        serial: u64,
        kind: SendKind,
        result: &Result<()>,
    ) -> bool {
        if kind != SendKind::Clipboard
            || !self
                .management
                .prepared
                .as_ref()
                .is_some_and(|(id, _, _)| *id == serial)
        {
            return false;
        }
        let (_, clipboard, _) = self.management.prepared.take().unwrap();
        match result {
            Ok(()) => {
                self.management.clipboard = Some(clipboard);
                self.management.published = Some(serial);
                self.message = self.language().text("manage.copy_ready").into();
            }
            Err(error) => self.message = self.language().diagnostic(error),
        }
        self.dirty = true;
        true
    }

    pub(super) fn management_offer_ended(&mut self, serial: u64) {
        if self.management.published == Some(serial) {
            self.clear_management_clipboard();
            self.message = self.language().text("transfer.released").into();
            self.dirty = true;
        }
    }

    pub(super) fn management_offer_failed(&mut self, serial: u64, error: &Error) -> bool {
        if self.management.published != Some(serial) {
            return false;
        }
        self.message = self.language().diagnostic(error);
        self.dirty = true;
        true
    }

    pub(super) fn management_written(&mut self, action: &Action, complete: bool) {
        if let ActionKind::Commit(prepared, _) = &action.kind {
            if complete
                && matches!(prepared.request.intent, Intent::Transfer(_, true))
                && self
                    .management
                    .clipboard
                    .as_ref()
                    .is_some_and(|clipboard| Some(clipboard.token) == prepared.request.clipboard)
            {
                self.clear_management_clipboard();
            }
            self.refresh_tabs();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread, time::Duration};

    fn settle(ui: &mut Ui) {
        let started = Instant::now();
        loop {
            ui.poll();
            if !ui.busy() && !ui.is_loading() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "{}",
                ui.message
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn open(path: &Path, terminal: bool) -> Ui {
        let mut ui = Ui::new(
            path,
            terminal,
            Preferences {
                language: Language::English,
                ..Default::default()
            },
        );
        settle(&mut ui);
        ui.prefs.last = ui.last_open.clone();
        ui
    }

    fn focus(ui: &mut Ui, name: &str) {
        let position = ui.browser.view.pos(name).unwrap();
        ui.browser.cursor(position, false);
        ui.browser.ensure_visible(ui.page);
    }

    fn click(ui: &mut Ui, button: Button) {
        let scene = scene(ui);
        let point = point_at(&scene, &Target::Button(button));
        ui.pointer(&scene, point.0, point.1, Pointer::Left, Mods::default());
        ui.pointer(&scene, point.0, point.1, Pointer::Up, Mods::default());
    }

    fn scene(ui: &mut Ui) -> Scene {
        let (width, height) = if ui.terminal { (100, 32) } else { (920, 720) };
        Scene::build(ui, width, height)
    }

    fn drag_row_to_tab(ui: &mut Ui, row: &str, destination: u64, shift: bool) {
        let position = ui.browser.view.pos(row).unwrap();
        ui.browser.cursor(position, false);
        ui.browser.ensure_visible(ui.page);
        let scene = scene(ui);
        let from = point_at(&scene, &Target::Row(position));
        let to = point_at(&scene, &Target::Tab(destination));
        let modifiers = Mods {
            shift,
            ..Default::default()
        };
        ui.pointer(&scene, from.0, from.1, Pointer::Left, modifiers);
        ui.pointer(&scene, to.0, to.1, Pointer::Move, modifiers);
        ui.pointer(&scene, to.0, to.1, Pointer::Up, modifiers);
    }

    fn point_at(scene: &Scene, target: &Target) -> (i32, i32) {
        scene
            .tiles
            .iter()
            .filter(|tile| tile.target == *target)
            .map(|tile| (tile.area.x + tile.area.w / 2, tile.area.y + tile.area.h / 2))
            .find(|&(left, top)| scene.hit(left, top) == *target)
            .unwrap_or_else(|| panic!("unreachable {target:?}"))
    }

    fn driver_zip(root: &Path, name: &str) -> std::path::PathBuf {
        let destination = root.join(name);
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../taba-core/tests/data/打印机驱动.zip");
        fs::copy(source, &destination).unwrap();
        destination
    }

    fn synthetic_zip(
        root: &Path,
        archive: &str,
        folder: &str,
        files: &[(&str, &[u8])],
    ) -> std::path::PathBuf {
        let seed = root.join(format!(".seed-{archive}"));
        let source = seed.join(folder);
        fs::create_dir_all(&source).unwrap();
        for (relative, bytes) in files {
            let path = source.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }
        let output = root.join(archive);
        create(
            &output,
            &[source],
            &CreateOptions::default(),
            &Control::default(),
        )
        .unwrap();
        fs::remove_dir_all(seed).unwrap();
        output
    }

    fn enter_driver_x64(ui: &mut Ui) {
        focus(ui, "Drivers");
        ui.key("enter", false);
        settle(ui);
        focus(ui, "Drivers/x64");
        ui.key("enter", false);
        settle(ui);
        assert_eq!(ui.browser.place().base, "Drivers/x64");
    }

    fn mark(ui: &mut Ui, ids: &[&str]) {
        for id in ids {
            focus(ui, id);
            ui.key("space", false);
        }
    }

    fn archive_bytes(path: &Path, entries: &[&str]) -> Vec<Vec<u8>> {
        let archive = list(path, None, &Control::default()).unwrap();
        entries
            .iter()
            .map(|entry| {
                let output = tempfile::tempdir().unwrap();
                extract(
                    &archive,
                    &ExtractRequest {
                        selection: Selection {
                            base: String::new(),
                            entries: vec![(*entry).to_owned()],
                        },
                        dest: output.path().to_path_buf(),
                        conflict: Conflict::Overwrite,
                    },
                    None,
                    &Control::default(),
                )
                .unwrap();
                fs::read(output.path().join(entry)).unwrap()
            })
            .collect()
    }

    fn confirm(ui: &mut Ui, overwrite: bool) {
        assert_eq!(
            ui.dialogs.last().unwrap().button(),
            Some(Button::Close),
            "{}",
            ui.message
        );
        click(ui, Button::Confirm);
        assert!(!ui.busy());
        assert_eq!(
            ui.dialogs.last().unwrap().button(),
            Some(Button::Close),
            "{}",
            ui.message
        );
        click(
            ui,
            if overwrite {
                Button::Overwrite
            } else {
                Button::Confirm
            },
        );
        settle(ui);
    }

    #[test]
    fn disk_rename_uses_the_captured_row_on_both_surfaces() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join("first.txt"), b"first").unwrap();
            fs::write(root.path().join("other.txt"), b"other").unwrap();
            let mut ui = open(root.path(), terminal);
            focus(&mut ui, "first.txt");
            assert!(ui.manage_command(Cmd::Rename));
            ui.editor().unwrap().insert("renamed.txt");
            focus(&mut ui, "other.txt");
            ui.key("enter", false);
            settle(&mut ui);
            assert!(root.path().join("first.txt").exists());
            assert!(!root.path().join("renamed.txt").exists());
            confirm(&mut ui, false);
            assert_eq!(fs::read(root.path().join("renamed.txt")).unwrap(), b"first");
            assert_eq!(fs::read(root.path().join("other.txt")).unwrap(), b"other");
            assert!(!root.path().join("first.txt").exists());
        }
    }

    #[test]
    fn rename_rejects_paths_and_keeps_the_editable_draft() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let mut ui = open(root.path(), true);
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::Rename));
        let token = ui.dialogs.last().unwrap().token;
        for name in ["", "../escape.txt", "child/file.txt", "child\\file.txt"] {
            ui.dialogs.last_mut().unwrap().set("name", name);
            ui.press(Button::Ok);
            assert!(!ui.busy());
            let dialog = ui.dialogs.last().unwrap();
            assert_eq!(dialog.token, token);
            assert_eq!(dialog.get("name"), name);
            assert!(!dialog.error.is_empty());
        }
        assert_eq!(fs::read(root.path().join("first.txt")).unwrap(), b"first");
    }

    #[test]
    fn disk_delete_requires_both_confirmations_and_escape_cancels_the_plan() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join("first.txt"), b"first").unwrap();
            let mut ui = open(root.path(), terminal);
            focus(&mut ui, "first.txt");
            assert!(ui.manage_command(Cmd::Delete));
            let control = ui.job.as_ref().unwrap().control.clone();
            settle(&mut ui);
            assert_eq!(control.snapshot().phase, Phase::Form);
            click(&mut ui, Button::Confirm);
            assert!(root.path().join("first.txt").exists());
            ui.key("escape", false);
            assert_eq!(control.snapshot().phase, Phase::Form);
            ui.key("escape", false);
            assert_eq!(control.snapshot().phase, Phase::Cancelled);
            assert!(ui.dialogs.is_empty());
            assert_eq!(fs::read(root.path().join("first.txt")).unwrap(), b"first");
            assert!(ui.manage_command(Cmd::Delete));
            settle(&mut ui);
            confirm(&mut ui, false);
            assert!(!root.path().join("first.txt").exists());
        }
    }

    #[test]
    fn cancelling_an_already_delivered_management_preview_never_reopens_it() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let mut ui = open(root.path(), true);
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::Delete));
        let job = ui.job.as_ref().unwrap();
        let control = job.control.clone();
        let started = Instant::now();
        while !job.thread.as_ref().unwrap().is_finished() {
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(1));
        }
        ui.press(Button::Cancel);
        settle(&mut ui);
        assert_eq!(control.snapshot().phase, Phase::Cancelled);
        assert!(
            !ui.dialogs
                .iter()
                .any(|dialog| matches!(dialog.sheet, Sheet::Management(_)))
        );
        assert_eq!(fs::read(root.path().join("first.txt")).unwrap(), b"first");
    }

    #[test]
    fn disk_cut_paste_keeps_the_source_until_confirmed_and_consumes_only_success() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("first.txt"), b"first").unwrap();
            let mut ui = open(&source, terminal);
            focus(&mut ui, "first.txt");
            assert!(ui.manage_command(Cmd::CutFiles));
            settle(&mut ui);
            assert!(ui.management.clipboard.as_ref().unwrap().cut);
            assert!(ui.take_file_request().is_none());
            ui.navigate(Place::disk(&destination).into(), Travel::Visit, None);
            settle(&mut ui);
            assert!(ui.manage_command(Cmd::PasteFiles));
            settle(&mut ui);
            ui.key("escape", false);
            assert!(ui.management.clipboard.is_some());
            assert!(source.join("first.txt").exists());
            assert!(!destination.join("first.txt").exists());
            assert!(ui.manage_command(Cmd::PasteFiles));
            settle(&mut ui);
            confirm(&mut ui, false);
            assert!(!source.join("first.txt").exists());
            assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"first");
            assert!(ui.management.clipboard.is_none());
        }
    }

    #[test]
    fn replacement_after_preview_cannot_be_deleted_by_the_old_plan() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("first.txt");
        fs::write(&path, b"first").unwrap();
        let mut ui = open(root.path(), true);
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::Delete));
        settle(&mut ui);
        fs::rename(&path, root.path().join("saved.txt")).unwrap();
        fs::write(&path, b"new version").unwrap();
        confirm(&mut ui, false);
        assert_eq!(fs::read(&path).unwrap(), b"new version");
        assert_eq!(fs::read(root.path().join("saved.txt")).unwrap(), b"first");
    }

    #[test]
    fn disk_copy_native_offer_is_copy_only_and_ignores_late_feedback() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let mut ui = open(root.path(), false);
        ui.enable_file_transfers();
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::CopyFiles));
        let Some(FileRequest::Begin(serial, SendKind::Clipboard)) = ui.take_file_request() else {
            panic!("missing native clipboard begin")
        };
        settle(&mut ui);
        let Some(FileRequest::Publish(published, SendKind::Clipboard, files)) =
            ui.take_file_request()
        else {
            panic!("missing native clipboard publication")
        };
        assert_eq!(published, serial);
        assert_eq!(files.paths(), &[root.path().join("first.txt")]);
        assert!(!files.staged());
        ui.offer_feedback(serial, SendKind::Clipboard, Ok(()));
        assert!(ui.management.clipboard.is_some());
        ui.offer_ended(serial, false);
        assert!(ui.management.clipboard.is_none());
        ui.offer_feedback(serial, SendKind::Clipboard, Ok(()));
        assert!(ui.management.clipboard.is_none());
        assert_eq!(fs::read(root.path().join("first.txt")).unwrap(), b"first");
    }

    #[test]
    fn parent_components_in_internal_disk_locations_keep_copy_and_cut_working() {
        for command in [Cmd::CopyFiles, Cmd::CutFiles] {
            for terminal in [true, false] {
                let root = tempfile::tempdir().unwrap();
                let source = root.path().join("source");
                let destination = root.path().join("destination");
                fs::create_dir(&source).unwrap();
                fs::create_dir(&destination).unwrap();
                fs::create_dir(source.join("child")).unwrap();
                fs::create_dir(destination.join("child")).unwrap();
                fs::write(source.join("first.txt"), b"first").unwrap();
                // Windows resolves ".." in absolute(). Preserve the spelling we want to test.
                let spelled = std::path::absolute(&source)
                    .unwrap()
                    .join("child")
                    .join("..");
                let destination_spelled = std::path::absolute(&destination)
                    .unwrap()
                    .join("child")
                    .join("..");
                assert!(
                    spelled
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
                );
                assert!(
                    destination_spelled
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
                );
                let mut ui = open(&spelled, terminal);
                focus(&mut ui, "first.txt");
                assert!(ui.manage_command(command));
                settle(&mut ui);
                assert!(ui.management.clipboard.is_some(), "{}", ui.message);
                ui.navigate(
                    Place::disk(&destination_spelled).into(),
                    Travel::Visit,
                    None,
                );
                settle(&mut ui);
                assert!(ui.manage_command(Cmd::PasteFiles));
                settle(&mut ui);
                confirm(&mut ui, false);
                assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"first");
                assert_eq!(source.join("first.txt").exists(), command == Cmd::CopyFiles);
                assert!(
                    transfer::Incoming::read(vec![spelled.join("first.txt")], &Control::default())
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn marked_source_capture_shares_the_existing_catalog_order_and_names() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let mut ui = open(root.path(), true);
        ui.browser.pos.marked = Arc::new(
            (0..100_000)
                .map(|index| format!("synthetic-{index}.txt"))
                .collect(),
        );
        let source = ui.management_source().unwrap();
        let Selected::Marked {
            catalog,
            order,
            names,
        } = &source.selection
        else {
            panic!()
        };
        assert!(Arc::ptr_eq(catalog, &ui.browser.view.catalog));
        assert!(Arc::ptr_eq(order, &ui.browser.view.order));
        assert!(Arc::ptr_eq(names, &ui.browser.pos.marked));
        assert!(source.snapshot.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn internal_parent_resolution_refuses_a_replaced_symlink_component() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("child")).unwrap();
        fs::create_dir(root.path().join("other")).unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let spelled = root.path().join("child/..");
        let mut ui = open(&spelled, true);
        focus(&mut ui, "first.txt");
        let source = ui.management_source().unwrap();
        fs::rename(root.path().join("child"), root.path().join("saved-child")).unwrap();
        std::os::unix::fs::symlink(root.path().join("other"), root.path().join("child")).unwrap();
        let action = Action {
            kind: ActionKind::Capture(
                Arc::new(Clipboard {
                    source,
                    cut: true,
                    token: 1,
                }),
                None,
            ),
        };
        let result = action.run(&Control::default());
        assert!(
            matches!(result, Err(error) if matches!(error.code, Code::UnsafePath | Code::Changed))
        );
        assert_eq!(fs::read(root.path().join("first.txt")).unwrap(), b"first");
    }

    #[test]
    fn native_disk_copy_resolves_internal_parent_components_before_publication() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("child")).unwrap();
        fs::write(root.path().join("first.txt"), b"first").unwrap();
        let mut ui = open(&root.path().join("child/.."), false);
        ui.enable_file_transfers();
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::CopyFiles));
        assert!(matches!(
            ui.take_file_request(),
            Some(FileRequest::Begin(_, SendKind::Clipboard))
        ));
        settle(&mut ui);
        let Some(FileRequest::Publish(_, SendKind::Clipboard, files)) = ui.take_file_request()
        else {
            panic!("{}", ui.message)
        };
        assert_eq!(files.paths(), &[root.path().join("first.txt")]);
        assert!(!files.paths().iter().any(|path| {
            path.components()
                .any(|component| component == std::path::Component::ParentDir)
        }));
    }

    fn destination_tab(ui: &mut Ui, destination: &Path) -> (u64, u64) {
        let source = ui.tab_id();
        ui.execute(Cmd::NewTab);
        settle(ui);
        ui.navigate(Place::disk(destination).into(), Travel::Visit, None);
        settle(ui);
        let target = ui.tab_id();
        assert_ne!(source, target);
        ui.activate_tab(source);
        settle(ui);
        (source, target)
    }

    #[test]
    fn tab_copy_requires_explicit_overwrite_and_keeps_unrelated_contents() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("first.txt"), b"new").unwrap();
            fs::write(destination.join("first.txt"), b"old").unwrap();
            fs::write(destination.join("untouched.txt"), b"untouched").unwrap();
            let mut ui = open(&source, terminal);
            let (_, target) = destination_tab(&mut ui, &destination);
            focus(&mut ui, "first.txt");
            assert!(ui.manage_command(Cmd::CopyToTab));
            assert_eq!(ui.dialogs.last().unwrap().index("member"), 0);
            click(&mut ui, Button::Ok);
            settle(&mut ui);
            click(&mut ui, Button::Confirm);
            assert!(
                ui.dialogs
                    .last()
                    .unwrap()
                    .buttons
                    .contains(&Button::Overwrite)
            );
            ui.press(Button::Confirm);
            assert!(!ui.busy());
            assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"old");
            click(&mut ui, Button::Close);
            assert!(matches!(
                ui.dialogs.last().unwrap().sheet,
                Sheet::Management(_)
            ));
            confirm(&mut ui, true);
            assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"new");
            assert_eq!(
                fs::read(destination.join("untouched.txt")).unwrap(),
                b"untouched"
            );
            assert_eq!(fs::read(source.join("first.txt")).unwrap(), b"new");
            assert_ne!(ui.tab_id(), target);
        }
    }

    #[test]
    fn switching_then_closing_the_source_during_capture_retains_only_the_requested_files() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("first.txt"), b"first").unwrap();
            fs::write(source.join("second.txt"), b"second").unwrap();
            let mut ui = open(&source, terminal);
            if !terminal {
                ui.enable_file_transfers();
            }
            let (origin, target) = destination_tab(&mut ui, &destination);
            focus(&mut ui, "first.txt");
            assert!(ui.manage_command(Cmd::CopyFiles));
            click(&mut ui, Button::Hide);
            ui.activate_tab(target);
            ui.close_tab(origin, true);
            settle(&mut ui);
            assert_eq!(ui.tab_id(), target);
            assert_eq!(ui.tab_count(), 1);
            if !terminal {
                let Some(FileRequest::Begin(serial, SendKind::Clipboard)) = ui.take_file_request()
                else {
                    panic!("missing clipboard begin")
                };
                let Some(FileRequest::Publish(id, SendKind::Clipboard, files)) =
                    ui.take_file_request()
                else {
                    panic!("missing clipboard offer")
                };
                assert_eq!(id, serial);
                assert_eq!(files.paths(), &[source.join("first.txt")]);
                ui.offer_feedback(serial, SendKind::Clipboard, Ok(()));
            }
            assert!(ui.management.clipboard.is_some());
            assert!(ui.manage_command(Cmd::PasteFiles));
            settle(&mut ui);
            confirm(&mut ui, false);
            assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"first");
            assert!(!destination.join("second.txt").exists());
            assert!(source.join("first.txt").exists());
        }
    }

    #[test]
    fn a_committed_move_reports_actual_results_on_the_tab_active_at_completion() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("first.txt"), b"first").unwrap();
        let mut ui = open(&source, true);
        let (_, target) = destination_tab(&mut ui, &destination);
        focus(&mut ui, "first.txt");
        ui.transfer_to_tab(target, true);
        settle(&mut ui);
        click(&mut ui, Button::Confirm);
        click(&mut ui, Button::Confirm);
        click(&mut ui, Button::Hide);
        ui.activate_tab(target);
        settle(&mut ui);
        assert_eq!(ui.tab_id(), target);
        assert!(!source.join("first.txt").exists());
        assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"first");
        let dialog = ui.dialogs.last().unwrap();
        assert!(matches!(dialog.sheet, Sheet::Message));
        assert!(dialog.lines.iter().any(|line| line.starts_with("✓  ")));
        assert!(dialog.lines.iter().any(|line| line.contains("first.txt")));
    }

    #[test]
    fn disk_source_replaced_after_cut_keeps_the_clipboard_and_both_real_versions() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("first.txt"), b"first").unwrap();
        let mut ui = open(&source, true);
        focus(&mut ui, "first.txt");
        assert!(ui.manage_command(Cmd::CutFiles));
        settle(&mut ui);
        fs::rename(source.join("first.txt"), source.join("saved.txt")).unwrap();
        fs::write(source.join("first.txt"), b"replacement").unwrap();
        ui.navigate(Place::disk(&destination).into(), Travel::Visit, None);
        settle(&mut ui);
        assert!(ui.manage_command(Cmd::PasteFiles));
        settle(&mut ui);
        assert!(ui.management.clipboard.is_some());
        assert_eq!(fs::read(source.join("first.txt")).unwrap(), b"replacement");
        assert_eq!(fs::read(source.join("saved.txt")).unwrap(), b"first");
        assert!(!destination.join("first.txt").exists());
        assert!(
            !ui.dialogs
                .iter()
                .any(|dialog| matches!(dialog.sheet, Sheet::Management(_)))
        );
    }

    #[test]
    fn read_only_archive_multiselect_copies_to_disk_tab() {
        const CAT: &[u8] = b"CAT x64: not a signed catalog.\n";
        const INF: &[u8] = b"Taba demo, inert x64 text\r\n";

        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let archive = driver_zip(root.path(), "打印机驱动.zip");
            let destination = root.path().join("disk");
            fs::create_dir(&destination).unwrap();
            let before = fs::read(&archive).unwrap();
            let original = fs::metadata(&archive).unwrap().permissions();
            let mut readonly = original.clone();
            readonly.set_readonly(true);
            fs::set_permissions(&archive, readonly).unwrap();

            let mut ui = open(&archive, terminal);
            let (source_tab, target) = destination_tab(&mut ui, &destination);
            enter_driver_x64(&mut ui);
            mark(
                &mut ui,
                &["Drivers/x64/打印机.cat", "Drivers/x64/打印机.inf"],
            );
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert!(!ui.manages_command(Cmd::CopyFiles));
            assert!(ui.manages_command(Cmd::CutFiles));
            assert!(ui.manages_command(Cmd::CopyToTab));
            assert!(ui.manages_command(Cmd::MoveToTab));
            assert!(ui.reason(Cmd::CopyFiles).is_none(), "{}", ui.message);
            assert!(ui.reason(Cmd::CopyToTab).is_none(), "{}", ui.message);
            assert_eq!(
                ui.reason(Cmd::CutFiles),
                Some(ui.language().text("model.readonly").into())
            );
            assert_eq!(
                ui.reason(Cmd::MoveToTab),
                Some(ui.language().text("model.readonly").into())
            );

            ui.execute(Cmd::CopyToTab);
            let dialog = ui.dialogs.last().unwrap();
            assert!(matches!(dialog.sheet, Sheet::Management(_)));
            assert_eq!(dialog.button(), Some(Button::Ok));
            ui.key("enter", false);
            settle(&mut ui);
            confirm(&mut ui, false);
            settle(&mut ui);

            assert_eq!(fs::read(destination.join("打印机.cat")).unwrap(), CAT);
            assert_eq!(fs::read(destination.join("打印机.inf")).unwrap(), INF);
            assert_eq!(fs::read(&archive).unwrap(), before);
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert_eq!(ui.tab_id(), source_tab);

            click(&mut ui, Button::Ok);
            ui.activate_tab(target);
            settle(&mut ui);
            let rows: Vec<_> = ui
                .browser
                .view
                .order
                .iter()
                .map(|&index| ui.browser.view.catalog.rows[index].id.clone())
                .collect();
            assert_eq!(
                rows,
                vec!["打印机.cat".to_owned(), "打印机.inf".to_owned()],
                "tab {} target {target} at {}",
                ui.tab_id(),
                ui.browser.address()
            );
            drop(ui);
            fs::set_permissions(&archive, original).unwrap();
        }
    }

    #[test]
    fn archive_multiselect_across_pages_copies_only_selected_cat_and_inf() {
        let cat: &[u8] = b"cross-page catalog";
        let inf: &[u8] = b"cross-page driver";
        let filler: &[u8] = b"unrelated";
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let destination = root.path().join("disk");
            fs::create_dir(&destination).unwrap();
            let mut names = Vec::new();
            for index in 0..60 {
                names.push((format!("x64/50-{index:03}.bin"), filler));
            }
            let mut files: Vec<(String, &[u8])> = Vec::new();
            files.push(("x64/00-打印机.cat".to_owned(), cat));
            files.extend(names);
            files.push(("x64/99-打印机.inf".to_owned(), inf));
            let borrowed: Vec<_> = files
                .iter()
                .map(|(name, bytes)| (name.as_str(), *bytes))
                .collect();
            let archive = synthetic_zip(root.path(), "打印机驱动.zip", "Drivers", &borrowed);
            let before_archive = fs::read(&archive).unwrap();

            let mut ui = open(&archive, terminal);
            let (source_tab, target) = destination_tab(&mut ui, &destination);
            focus(&mut ui, "Drivers");
            ui.key("enter", false);
            settle(&mut ui);
            focus(&mut ui, "Drivers/x64");
            ui.key("enter", false);
            settle(&mut ui);
            assert_eq!(ui.browser.place().base, "Drivers/x64");
            scene(&mut ui);
            assert!(ui.page > 1);

            focus(&mut ui, "Drivers/x64/00-打印机.cat");
            ui.key("space", false);
            ui.key("end", false);
            assert!(ui.browser.pos.top > 0);
            assert_eq!(ui.browser.row().unwrap().id, "Drivers/x64/99-打印机.inf");
            ui.key("space", false);
            assert_eq!(ui.browser.pos.marked.len(), 2);

            ui.execute(Cmd::CopyToTab);
            let dialog = ui.dialogs.last().unwrap();
            assert_eq!(dialog.button(), Some(Button::Ok));
            ui.key("enter", false);
            settle(&mut ui);
            confirm(&mut ui, false);
            settle(&mut ui);

            assert_eq!(fs::read(destination.join("00-打印机.cat")).unwrap(), cat);
            assert_eq!(fs::read(destination.join("99-打印机.inf")).unwrap(), inf);
            assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
            assert_eq!(fs::read(&archive).unwrap(), before_archive);
            assert_eq!(ui.tab_id(), source_tab);
            assert_eq!(ui.browser.pos.marked.len(), 2);

            click(&mut ui, Button::Ok);
            ui.activate_tab(target);
            settle(&mut ui);
            let rows: Vec<_> = ui
                .browser
                .view
                .order
                .iter()
                .map(|&index| ui.browser.view.catalog.rows[index].id.clone())
                .collect();
            assert_eq!(
                rows,
                vec!["00-打印机.cat".to_owned(), "99-打印机.inf".to_owned()]
            );

            ui.activate_tab(source_tab);
            settle(&mut ui);
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert!(ui.browser.pos.marked.contains("Drivers/x64/00-打印机.cat"));
            assert!(ui.browser.pos.marked.contains("Drivers/x64/99-打印机.inf"));
        }
    }

    #[test]
    fn archive_selection_pastes_into_another_zip() {
        const CAT: &[u8] = b"CAT x64: not a signed catalog.\n";
        const INF: &[u8] = b"Taba demo, inert x64 text\r\n";

        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = driver_zip(root.path(), "源包.zip");
            let target = driver_zip(root.path(), "目标包.zip");
            let before_source = fs::read(&source).unwrap();
            let before_target = fs::read(&target).unwrap();
            let mut ui = open(&source, terminal);
            let source_tab = ui.tab_id();
            enter_driver_x64(&mut ui);
            mark(
                &mut ui,
                &["Drivers/x64/打印机.cat", "Drivers/x64/打印机.inf"],
            );
            ui.key("ctrl-c", false);
            settle(&mut ui);
            let (_, selection) = ui.copied_management_selection().unwrap();
            let mut copied = selection.entries.clone();
            copied.sort();
            assert_eq!(
                copied,
                vec!["打印机.cat".to_owned(), "打印机.inf".to_owned()]
            );

            ui.execute(Cmd::NewTab);
            settle(&mut ui);
            ui.navigate(Place::disk(&target).into(), Travel::Visit, None);
            settle(&mut ui);
            assert!(ui.manages_command(Cmd::PasteFiles));
            assert!(ui.reason(Cmd::PasteFiles).is_none(), "{}", ui.message);
            ui.key("ctrl-v", false);
            settle(&mut ui);
            confirm(&mut ui, false);
            settle(&mut ui);

            assert_eq!(
                archive_bytes(&target, &["打印机.cat", "打印机.inf"]),
                vec![CAT.to_vec(), INF.to_vec()]
            );
            assert_eq!(
                archive_bytes(&target, &["Drivers/x64/打印机.cat"]),
                vec![CAT.to_vec()]
            );
            assert_eq!(
                archive_bytes(&target, &["Drivers/arm64/打印机.inf"]),
                vec![b"Taba demo, inert ARM64 text\r\n".to_vec()]
            );
            assert_eq!(fs::read(&source).unwrap(), before_source);
            assert_ne!(fs::read(&target).unwrap(), before_target);

            click(&mut ui, Button::Ok);
            ui.activate_tab(source_tab);
            settle(&mut ui);
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert!(ui.browser.pos.marked.contains("Drivers/x64/打印机.cat"));
            assert!(ui.browser.pos.marked.contains("Drivers/x64/打印机.inf"));
        }
    }

    #[test]
    fn copy_to_tab_dialog_keyboard_chooses_second_tab_and_copies_all_marked() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let first = root.path().join("first");
            let second = root.path().join("second");
            for directory in [&source, &first, &second] {
                fs::create_dir(directory).unwrap();
            }
            fs::write(source.join("CAT"), b"catalog").unwrap();
            fs::write(source.join("INF"), b"driver").unwrap();

            let mut ui = open(&source, terminal);
            let _ = destination_tab(&mut ui, &first);
            let _ = destination_tab(&mut ui, &second);
            mark(&mut ui, &["CAT", "INF"]);
            assert_eq!(ui.browser.pos.marked.len(), 2);

            let targets = ui.tab_locations();
            let destinations: Vec<_> = targets
                .iter()
                .filter(|(id, _, _)| *id != ui.tab_id())
                .collect();
            let second_index = destinations
                .iter()
                .find(|(_, _, location)| {
                    matches!(location, manage::Location::Disk(path) if path == &second)
                })
                .and_then(|(id, _, _)| {
                    destinations
                        .iter()
                        .position(|(other, _, _)| other == id)
                })
                .unwrap();
            ui.execute(Cmd::CopyToTab);
            let dialog = ui.dialogs.last().unwrap();
            assert_eq!(dialog.button(), Some(Button::Ok));
            assert_eq!(targets.len(), 3);
            assert_eq!(dialog.fields[0].index(), 0);
            ui.key("shift-tab", false);
            assert_eq!(ui.dialogs.last().unwrap().focus, 0);
            ui.key("enter", false);
            assert_eq!(ui.dialogs.last().unwrap().options, Some(0));
            for _ in 0..second_index {
                ui.key("down", false);
            }
            ui.key("enter", false);
            assert_eq!(ui.dialogs.last().unwrap().index("member"), second_index);
            ui.key("tab", false);
            assert_eq!(ui.dialogs.last().unwrap().button(), Some(Button::Ok));
            ui.key("enter", false);
            settle(&mut ui);
            confirm(&mut ui, false);
            settle(&mut ui);

            assert_eq!(fs::read(second.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(second.join("INF")).unwrap(), b"driver");
            assert_eq!(fs::read_dir(&first).unwrap().count(), 0);
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert!(fs::read(source.join("CAT")).is_ok());
            assert!(fs::read(source.join("INF")).is_ok());
        }
    }

    #[test]
    fn command_reasons_follow_selection_and_available_tabs() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("CAT"), b"catalog").unwrap();
        fs::write(source.join("INF"), b"driver").unwrap();

        let mut ui = open(&source, true);
        focus(&mut ui, "CAT");
        assert!(ui.manages_command(Cmd::Rename));
        assert!(ui.manages_command(Cmd::CutFiles));
        assert!(ui.manages_command(Cmd::CopyToTab));
        assert!(ui.manages_command(Cmd::MoveToTab));
        assert!(ui.manages_command(Cmd::CopyFiles));
        assert!(ui.manages_command(Cmd::Delete));
        assert!(!ui.manages_command(Cmd::PasteFiles));
        assert_eq!(ui.reason(Cmd::Rename), None);
        assert_eq!(ui.reason(Cmd::CutFiles), None);
        assert_eq!(ui.reason(Cmd::CopyFiles), None);
        assert_eq!(
            ui.reason(Cmd::CopyToTab),
            Some(ui.language().text("manage.no_tabs").into())
        );
        assert_eq!(
            ui.reason(Cmd::MoveToTab),
            Some(ui.language().text("manage.no_tabs").into())
        );

        mark(&mut ui, &["CAT", "INF"]);
        assert_eq!(ui.browser.pos.marked.len(), 2);
        assert_eq!(
            ui.reason(Cmd::Rename),
            Some(ui.language().text("manage.single").into())
        );
        assert_eq!(ui.reason(Cmd::CutFiles), None);
        assert_eq!(ui.reason(Cmd::Delete), None);

        let _ = destination_tab(&mut ui, &destination);
        assert_eq!(ui.reason(Cmd::CopyToTab), None);
        assert_eq!(ui.reason(Cmd::MoveToTab), None);
        assert_eq!(ui.browser.pos.marked.len(), 2);
    }

    #[test]
    fn shift_drag_to_tab_moves_marked_selection_and_refreshes_destination() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("CAT"), b"catalog").unwrap();
            fs::write(source.join("INF"), b"driver").unwrap();

            let mut ui = open(&source, terminal);
            let (source_tab, target) = destination_tab(&mut ui, &destination);
            mark(&mut ui, &["CAT", "INF"]);
            drag_row_to_tab(&mut ui, "CAT", target, true);
            settle(&mut ui);
            assert!(matches!(
                ui.dialogs.last().map(|dialog| &dialog.sheet),
                Some(Sheet::Management(_))
            ));
            assert_eq!(source_tab, ui.tab_id());
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert_eq!(fs::read(source.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(source.join("INF")).unwrap(), b"driver");
            confirm(&mut ui, false);
            settle(&mut ui);

            assert!(!source.join("CAT").exists());
            assert!(!source.join("INF").exists());
            assert_eq!(fs::read(destination.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(destination.join("INF")).unwrap(), b"driver");
            assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
            assert_eq!(ui.tab_id(), source_tab);
            click(&mut ui, Button::Ok);
            ui.activate_tab(target);
            settle(&mut ui);
            assert_eq!(fs::read(destination.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(destination.join("INF")).unwrap(), b"driver");
        }
    }

    #[test]
    fn overwrite_after_target_replacement_keeps_new_target_and_source_selection() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("CAT"), b"catalog").unwrap();
            fs::write(source.join("INF"), b"driver").unwrap();
            fs::write(destination.join("CAT"), b"old target").unwrap();

            let mut ui = open(&source, terminal);
            let (source_tab, target) = destination_tab(&mut ui, &destination);
            mark(&mut ui, &["CAT", "INF"]);
            drag_row_to_tab(&mut ui, "CAT", target, true);
            settle(&mut ui);
            click(&mut ui, Button::Confirm);
            assert_eq!(ui.dialogs.last().unwrap().button(), Some(Button::Close));
            fs::write(destination.join("CAT"), b"replacement").unwrap();
            click(&mut ui, Button::Overwrite);
            settle(&mut ui);

            assert_eq!(fs::read(destination.join("CAT")).unwrap(), b"replacement");
            assert!(!destination.join("INF").exists());
            assert_eq!(fs::read(source.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(source.join("INF")).unwrap(), b"driver");
            assert!(!ui.dialogs.is_empty());
            click(&mut ui, Button::Ok);
            assert_eq!(ui.browser.pos.marked.len(), 2);

            ui.activate_tab(target);
            settle(&mut ui);
            ui.activate_tab(source_tab);
            settle(&mut ui);
            assert_eq!(fs::read(source.join("CAT")).unwrap(), b"catalog");
            assert_eq!(ui.browser.pos.marked.len(), 2);
            assert!(ui.browser.pos.marked.contains("CAT"));
            assert!(ui.browser.pos.marked.contains("INF"));
        }
    }

    #[test]
    fn replaced_destination_directory_rejects_commit_after_preview() {
        for terminal in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            let destination = root.path().join("destination");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(source.join("CAT"), b"catalog").unwrap();
            fs::write(source.join("INF"), b"driver").unwrap();

            let mut ui = open(&source, terminal);
            let (source_tab, target) = destination_tab(&mut ui, &destination);
            mark(&mut ui, &["CAT", "INF"]);
            drag_row_to_tab(&mut ui, "CAT", target, true);
            settle(&mut ui);
            fs::rename(&destination, root.path().join("saved-destination")).unwrap();
            fs::create_dir(&destination).unwrap();
            fs::write(destination.join("keep.txt"), b"replacement target").unwrap();
            click(&mut ui, Button::Confirm);
            click(&mut ui, Button::Confirm);
            settle(&mut ui);

            assert_eq!(
                fs::read(destination.join("keep.txt")).unwrap(),
                b"replacement target"
            );
            assert!(!destination.join("CAT").exists());
            assert!(!destination.join("INF").exists());
            assert_eq!(fs::read(source.join("CAT")).unwrap(), b"catalog");
            assert_eq!(fs::read(source.join("INF")).unwrap(), b"driver");
            assert!(!ui.dialogs.is_empty());
            click(&mut ui, Button::Ok);
            assert_eq!(ui.tab_id(), source_tab);
            assert_eq!(ui.browser.pos.marked.len(), 2);
        }
    }
}
