use crate::*;
#[derive(Clone, Default)]
pub(super) enum OpenFrom {
    #[default]
    Direct,
    Incoming(Arc<transfer::Incoming>),
    Recent {
        home: PathBuf,
    },
}
pub(super) struct Navigation {
    pub control: Control,
    pub loc: Location,
    origin: OpenFrom,
    travel: Travel,
    locate: Option<String>,
    pub restore_top: Option<usize>,
    rx: mpsc::Receiver<Result<View>>,
    observed: bool,
    last_draw: Instant,
}
impl Navigation {
    pub(super) fn restart(&self) -> Option<(Location, Travel, Option<String>)> {
        matches!(self.origin, OpenFrom::Direct)
            .then(|| (self.loc.clone(), self.travel, self.locate.clone()))
    }
    fn label_id(&self) -> &'static str {
        if self.loc.filter.is_some() {
            "cmd.Find"
        } else {
            "nav.open"
        }
    }
    fn object(&self) -> Message {
        let p = &self.loc.place;
        let address = p.address(!p.base.is_empty());
        if let Some(f) = &self.loc.filter {
            Message::new(
                "archive.paths",
                [
                    ("path", Argument::Raw(address)),
                    ("query", Argument::Raw(f.query.clone())),
                ],
            )
        } else {
            Message::raw(address)
        }
    }
}
pub(super) enum Operation {
    Packing(Box<packing::Action>),
    Management(Box<management::Action>),
    Transfer(Box<transfers::Action>),
    ExportFiles(Arc<transfer::FileSet>, PathBuf),
    Document(Box<edits::Action>),
    Enqueue(Box<Operation>),
    Create(PathBuf, Vec<PathBuf>, CreateOptions),
    InspectDeletion(Arc<Archive>, Selection),
    Delete(Arc<Archive>, DeleteRequest),
    View(Box<view_ui::Work>),
    Read(PathBuf, Cmd),
    Salvage(PathBuf, PathBuf),
    Repair(PathBuf, PathBuf, Option<Arc<rar::RecoveryPlan>>),
    Test(Arc<Archive>),
    Extract(Arc<Archive>, ExtractRequest, Option<MemberPolicy>),
    Batch(batch::BatchPlans),
}
impl Operation {
    // These requests can only produce a UI continuation for their exact
    // source view. A confirmed write or a launched editor belongs to the
    // window and must still complete when that tab disappears.
    fn page_read(&self) -> bool {
        match self {
            Self::Packing(a) => a.read_only(),
            Self::View(_) | Self::InspectDeletion(..) => true,
            Self::Read(_, cmd) => *cmd != Cmd::Test,
            Self::Management(action) => action.inspecting(),
            Self::Document(action) => matches!(
                action.as_ref(),
                edits::Action::Decode(..) | edits::Action::Install(..) | edits::Action::Plan(..)
            ),
            _ => false,
        }
    }

    fn label_id(&self) -> &'static str {
        match self {
            Self::Packing(a) => a.label(),
            Self::Management(action) => action.label(),
            Self::Document(action) => action.label(),
            Self::Transfer(action) => action.label(),
            Self::ExportFiles(..) => "transfer.export",
            Self::Enqueue(op) => op.label_id(),
            Self::Salvage(..) => "salvage.title",
            Self::Repair(..) => "form.repair",
            Self::Create(..) => "cmd.Add",
            Self::InspectDeletion(..) | Self::Delete(..) => "cmd.Delete",
            Self::View(work) => work.label(),
            Self::Read(_, Cmd::Test) | Self::Test(_) => "cmd.Test",
            Self::Read(_, Cmd::Extract) => "cmd.Extract",
            Self::Read(_, _) => "task.read",
            Self::Extract(..) => "cmd.Extract",
            Self::Batch(_) => "task.batch",
        }
    }
    fn object(&self) -> Message {
        match self {
            Self::Packing(a) => Message::raw(a.object()),
            Self::Management(action) => Message::raw(action.object()),
            Self::Document(action) => Message::raw(action.object()),
            Self::Transfer(action) => Message::raw(action.object()),
            Self::ExportFiles(_, p) | Self::Read(p, _) => Message::raw(p.display().to_string()),
            Self::Enqueue(op) => op.object(),
            Self::Create(p, sources, _) => Message::new(
                "task.create",
                [
                    ("sources", Argument::Count("sources", sources.len())),
                    ("path", Argument::Raw(p.display().to_string())),
                ],
            ),
            Self::InspectDeletion(a, _) | Self::Delete(a, _) | Self::Test(a) => {
                Message::raw(a.logical_name())
            }
            Self::View(work) => Message::raw(work.name()),
            Self::Salvage(src, dst) | Self::Repair(src, dst, _) => {
                Message::raw(format!("{} → {}", src.display(), dst.display()))
            }
            Self::Extract(a, r, _) => {
                Message::raw(format!("{} → {}", a.logical_name(), r.dest.display()))
            }
            Self::Batch(plans) => Message::value(Argument::Count("archives", plans.infos().len())),
        }
    }
    fn details(&self, lang: Language) -> Vec<String> {
        let number = |id: &str, n: usize| lang.format(id, &[("count", &n.to_string())]);
        let mut lines = Vec::new();
        match self {
            Self::Enqueue(op) => return op.details(lang),
            Self::Create(_, sources, options) => {
                lines.push(format!(
                    "{} · {} · {}",
                    options.format.name(),
                    lang.text(options.level.label_id()),
                    crate::actions::options_message(options).render(lang)
                ));
                lines.push(number("task.source_count", sources.len()));
                lines.extend(sources.iter().take(64).map(|s| s.display().to_string()));
                if sources.len() > 64 {
                    lines.push(lang.text("batch.limit").into());
                }
            }
            Self::Extract(_, r, policy) => {
                if let Some(policy) = policy {
                    lines.push(lang.text(policy.label()).to_owned());
                }
                lines.push(lang.format(
                    "task.location",
                    &[
                        ("base", &r.selection.base),
                        ("conflict", lang.text(r.conflict.label_id())),
                    ],
                ));
                if r.selection.entries.is_empty() {
                    lines.push(lang.text("task.exact_scope").into());
                } else {
                    lines.push(number("task.selected", r.selection.entries.len()));
                    lines.extend(r.selection.entries.iter().take(64).cloned());
                    if r.selection.entries.len() > 64 {
                        lines.push(lang.text("batch.limit").into());
                    }
                }
            }
            Self::InspectDeletion(a, s) => {
                lines.push(a.logical_name());
                lines.push(number("task.inspect", s.entries.len()));
                lines.extend(s.entries.iter().take(64).cloned());
            }
            Self::Delete(a, r) => {
                lines.push(number("task.erase", r.indices.len()));
                lines.extend(
                    r.indices
                        .iter()
                        .take(64)
                        .filter_map(|&i| a.entries.get(i as usize).map(|e| e.path.clone())),
                );
                if r.indices.len() > 64 {
                    lines.push(lang.text("batch.limit").into());
                }
            }
            Self::Batch(plans) => {
                let infos = plans.infos();
                lines.push(number("task.plans", infos.len()));
                lines.extend(infos.iter().take(64).map(|info| {
                    let dest = info
                        .dest
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| lang.text("task.test_memory").into());
                    format!("{} → {dest}", info.source.display())
                }));
                if infos.len() > 64 {
                    lines.push(lang.text("batch.limit").into());
                }
            }
            Self::Test(a) => lines.push(lang.format(
                "task.volumes",
                &[
                    ("format", a.format.name()),
                    ("volumes", &lang.count("archive.volumes", a.parts.len())),
                    ("entries", &lang.count("archive.entries", a.entries.len())),
                ],
            )),
            _ => (),
        }
        lines
    }
    fn run(
        &self,
        pass: Option<&str>,
        c: &Control,
        terminal: bool,
        binding: &Binding,
    ) -> Result<Outcome> {
        match self {
            Self::Packing(action) => Ok(match action.run(c, pass, binding)? {
                packing::Event::Review(d) => Outcome::Plan(d),
                packing::Event::Written(report) => Outcome::Written(*report),
            }),
            Self::Management(action) => Ok(match action.run(c)? {
                management::Event::Preview(dialog) => Outcome::Plan(dialog),
                management::Event::Clipboard(event) => Outcome::Management(event),
                management::Event::Written(report) => Outcome::Written(*report),
            }),
            Self::ExportFiles(files, p) => Ok(Outcome::Written(files.export(p, c)?)),
            Self::Transfer(action) => Ok(Outcome::Transfer(Box::new(action.run(pass, c)?))),
            Self::Document(action) => {
                Ok(Outcome::Document(Box::new(action.run(pass, c, binding)?)))
            }
            #[cfg(any(windows, target_os = "linux"))]
            Self::Enqueue(op) => {
                let (plans, secret) = match op.as_ref() {
                    Self::Read(source, Cmd::Test) => {
                        (vec![queue::Plan::read_with(source.clone(), None, c)?], None)
                    }
                    Self::Batch(plans) => (plans.plans.clone(), pass),
                    Self::Create(output, sources, options) => (
                        vec![queue::Plan::create_with(
                            output.clone(),
                            sources.clone(),
                            options,
                            c,
                        )?],
                        options.password.as_ref().map(|p| p.as_str()),
                    ),
                    Self::Extract(a, req, None) if a.chain.is_empty() => {
                        let plan = queue::Plan::from_archive(a, req, None, c)?;
                        (vec![plan], pass)
                    }
                    Self::Packing(action) => {
                        let packing::Action::Extract(a, req, None, layout) = action.as_ref() else {
                            return Err(Error::option("task.background_unsupported"));
                        };
                        (
                            vec![queue::Plan::from_archive(a, req, Some(layout), c)?],
                            pass,
                        )
                    }
                    _ => return Err(Error::option("task.background_unsupported")),
                };
                binding.verify(c)?;
                c.commit()?;
                Ok(Outcome::Submitted(queue::submit(plans, None, secret)?))
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            Self::Enqueue(_) => Err(Error::msg(Code::Unsupported, "queue.linux")),
            Self::Salvage(src, dst) => Ok(Outcome::Written(salvage(src, dst, pass, c)?)),
            Self::Repair(src, dst, plan) => Ok(Outcome::Written(rar::repair_with(
                src,
                dst,
                plan.as_ref().is_some_and(|p| !p.single()),
                plan.as_deref(),
                c,
            )?)),
            Self::Create(p, sources, settings) if binding.external.is_some() => {
                let input = binding.external.as_ref().unwrap();
                if input.paths() != sources {
                    return Err(Error::option("error.context"));
                }
                Ok(Outcome::Written(input.create(
                    p,
                    settings,
                    binding.engine.as_ref().map(rar::ProbeIdentity::path),
                    c,
                    |_| {
                        if binding.engine.as_ref().is_some_and(|e| !e.current()) {
                            Err(preflight::engine_changed())
                        } else {
                            Ok(())
                        }
                    },
                )?))
            }
            Self::Create(p, sources, settings) => Ok(Outcome::Written(create_guarded(
                p,
                sources,
                settings,
                c,
                binding.engine.as_ref().map(rar::ProbeIdentity::path),
                |control| binding.verify(control),
            )?)),
            Self::InspectDeletion(a, s) => {
                let req = DeleteRequest::prepare_with_control(a, s.clone(), c)?;
                Ok(Outcome::Plan(Box::new(crate::actions::delete_plan(
                    a.clone(),
                    req,
                    terminal,
                    c,
                )?)))
            }
            Self::Delete(a, request) => Ok(Outcome::Written(delete(a, request, c)?)),
            Self::View(work) => Ok(Outcome::Viewed(work.perform(pass, c, terminal)?)),
            Self::Read(p, cmd) => {
                let archive = Arc::new(list(p, pass, c)?);
                let mut special = false;
                if *cmd == Cmd::Extract
                    && let Err(e) = validate_index_with_control(&archive, c)
                {
                    if MemberPolicy::choices(archive.format).is_empty()
                        || !matches!(e.code, Code::Ambiguous | Code::UnsafePath)
                    {
                        return Err(e);
                    }
                    special = true;
                }
                if *cmd == Cmd::Test {
                    Self::Test(archive).run(pass, c, terminal, binding)
                } else {
                    Ok(Outcome::Archive(
                        archive,
                        *cmd,
                        special,
                        pass.map(|s| Secret::new(s.to_owned())),
                    ))
                }
            }
            Self::Test(a) => {
                test(a, pass, c)?;
                Ok(Outcome::Summary(
                    a.warnings,
                    vec![
                        if a.warnings != 0 {
                            Message::new(
                                "task.verify_ok",
                                [("warning", Argument::Raw(format!("{:X}", a.warnings)))],
                            )
                        } else {
                            Message::text("task.check")
                        },
                        Message::raw(a.logical_name()),
                        Message::new(
                            "task.total",
                            [("count", Argument::Raw(a.entries.len().to_string()))],
                        ),
                    ],
                ))
            }
            Self::Extract(a, r, policy) => Ok(Outcome::Written(extract_with_policy(
                a, r, *policy, pass, c,
            )?)),
            Self::Batch(plans) => Ok(Outcome::Batch(Box::new(crate::batch::run_plans(
                plans, pass, c,
            )?))),
        }
    }
}
enum Outcome {
    Management(Box<management::ClipboardEvent>),
    Transfer(Box<transfers::Event>),
    Document(Box<edits::Event>),
    #[cfg(any(windows, target_os = "linux"))]
    Submitted(serde_json::Value),
    Plan(Box<Dialog>),
    Viewed(Box<Dialog>),
    Archive(Arc<Archive>, Cmd, bool, Option<Secret>),
    Summary(u64, Vec<Message>),
    Written(Report),
    Batch(Box<batch::BatchReport>),
}
fn result_phase(res: &Result<Outcome>) -> Phase {
    match res {
        Ok(Outcome::Summary(warnings, _)) if *warnings != 0 => Phase::Partial,
        Ok(Outcome::Batch(batch)) => batch.phase(),
        Ok(Outcome::Document(e)) if matches!(**e, edits::Event::Cleaned(_, _, true)) => {
            Phase::Partial
        }
        Ok(Outcome::Written(r)) if r.is_partial() => Phase::Partial,
        Ok(_) => Phase::Completed,
        Err(e) if e.code == Code::Cancelled => Phase::Cancelled,
        Err(e) if e.exit_code() == 4 => Phase::Partial,
        Err(_) => Phase::Failed,
    }
}
pub(super) struct Job {
    last_frame: Option<(Phase, Instant)>,
    origin: (u64, u64),
    binding: Binding,
    pub control: Control,
    pub(super) op: Arc<Operation>,
    /// Held only until completion, for editable retry if no volume was delivered.
    pub(super) retry_form: Option<Dialog>,
    rx: mpsc::Receiver<Result<Outcome>>,
    pub thread: Option<std::thread::JoinHandle<()>>,
}
impl Job {
    pub(super) fn cancel_page_read(&self) {
        if self.op.page_read() {
            self.control.cancel();
        }
    }

    pub(super) fn shutdown(mut self) {
        self.control.cancel();
        let phase = if let Some(t) = self.thread.take() {
            let _ = t.join();
            match self.rx.try_recv() {
                Ok(res) => result_phase(&self.final_result(res)),
                Err(_) => Phase::Failed,
            }
        } else {
            Phase::Cancelled
        };
        self.control.finish(phase);
    }
    fn final_result(&self, res: Result<Outcome>) -> Result<Outcome> {
        if matches!(&res,Ok(Outcome::Document(e)) if matches!(**e,edits::Event::Cleaned(..))) {
            return res;
        }
        let waiting = matches!(
            &res,
            Ok(Outcome::Plan(_)
                | Outcome::Viewed(_)
                | Outcome::Management(_)
                | Outcome::Archive(..)
                | Outcome::Transfer(_)
                | Outcome::Document(_))
        ) || matches!(&res,Err(e) if matches!(e.code, Code::PasswordRequired | Code::WrongPassword));
        if waiting && self.control.snapshot().phase == Phase::Cancelling {
            Err(Error::cancelled())
        } else {
            res
        }
    }
}
fn report_lines(r: &Report, issues: Vec<Message>) -> Vec<Message> {
    use Argument::*;
    let mut lines = vec![Message::new(
        "task.result",
        [
            ("done", Raw(r.completed.len().to_string())),
            ("skipped", Raw(r.skipped.len().to_string())),
            ("renamed", Raw(r.renamed.len().to_string())),
            ("failed", Raw((r.failed.len() + issues.len()).to_string())),
        ],
    )];
    if r.warnings != 0 {
        lines.push(Message::new(
            "archive.extract_warning",
            [("code", Raw(format!("{:X}", r.warnings)))],
        ));
    }
    if let Some(comp) = &r.compression {
        lines.push(Message::value(Compression(Box::new(comp.clone()))))
    }
    if let Some(items) = &r.salvage {
        lines.push(Message::text("salvage.partial"));
        for verified in [false, true] {
            for item in items
                .iter()
                .filter(|i| (i.status == SalvageStatus::Verified) == verified)
            {
                lines.push(Message::new(
                    "salvage.row",
                    [
                        ("path", Raw(item.path.clone())),
                        ("reason", Text(item.reason)),
                    ],
                ));
            }
        }
        return lines;
    }
    // Exceptions must be visible before a potentially very long success list.
    lines.extend(issues);
    lines.extend(r.failed.iter().map(|s| Message::pair("phase.error", s)));
    lines.extend(r.skipped.iter().map(|s| Message::pair("form.skip", s)));
    lines.extend(
        r.renamed
            .iter()
            .map(|(a, b)| Message::pair("cli.renamed", format!("{a} → {b}"))),
    );
    lines.extend(
        r.created_parents
            .iter()
            .map(|s| Message::pair("task.created", s)),
    );
    lines.extend(r.completed.iter().map(|s| Message::raw(format!("✓  {s}"))));
    lines
}
fn status(action: &'static str, phase: &'static str) -> Message {
    Message::new(
        "display.status",
        [
            ("action", Argument::Text(action)),
            ("phase", Argument::Text(phase)),
        ],
    )
}

impl Ui {
    fn record(&mut self, control: &Control, title: Message, lines: &[Message]) {
        let p = control.snapshot();
        let mut history = Vec::with_capacity(1 + lines.len());
        history.push(Message::new(
            "task.history",
            [
                ("id", Argument::Raw(p.id.to_string())),
                ("title", Argument::Series(vec![title], "")),
                (
                    "seconds",
                    Argument::Raw(format!("{:.1}", p.elapsed.as_secs_f64())),
                ),
            ],
        ));
        history.extend_from_slice(lines);
        if self.history.len() >= 20 {
            self.history.remove(0);
        }
        self.history.push(history);
    }
    pub(super) fn cancel_form(
        &mut self,
        control: &Control,
        archive: &Archive,
        label: &'static str,
    ) {
        control.cancel();
        control.finish(Phase::Cancelled);
        self.record(
            control,
            status(label, "phase.stopped"),
            &[Message::raw(archive.logical_name())],
        );
    }
    /// After a failed or cancelled first open, the containing folder is a
    /// usable starting position. A later failed address edit must stay editable.
    fn recover_startup(&mut self, n: &Navigation) {
        if !self.browser.place().source.as_os_str().is_empty() || !self.dialogs.is_empty() {
            return;
        }
        if let OpenFrom::Recent { home } = &n.origin {
            // A saved mount and its parent can both be unavailable. Do not
            // issue another request to the same mount after the user cancels.
            self.load(Place::disk(home).into(), Travel::Visit, None, None, true);
            return;
        }
        let Ok(source) = std::path::absolute(&n.loc.place.source) else {
            return;
        };
        let Some(parent) = source.parent().filter(|p| !p.as_os_str().is_empty()) else {
            return;
        };
        let at = source.file_name().map(|s| s.to_string_lossy().into_owned());
        self.load(Place::disk(parent).into(), Travel::Visit, at, None, true);
    }
    pub(super) fn show_reader(&mut self) {
        if let Some(n) = self.nav.as_mut() {
            n.observed = true;
            let mut d = Dialog::named(
                Sheet::Reading(n.control.snapshot().id),
                "task.read_details",
                &[Button::Hide, Button::Cancel],
            );
            d.focus_button(Button::Hide);
            self.push(d);
        }
    }
    fn close_reader(&mut self, id: u64) -> bool {
        let was = self.dialogs.len();
        self.dialogs
            .retain(|d| !matches!(d.sheet,Sheet::Reading(task) if task==id));
        if self.dialogs.len() != was {
            self.invalidate_input();
            true
        } else {
            false
        }
    }
    pub(super) fn stop_navigation(&mut self, recover: bool) {
        self.readers.cancel_listing();
        if let Some(n) = self.nav.take() {
            let waiting = n.control.snapshot().phase == Phase::Password;
            self.close_reader(n.control.snapshot().id);
            n.control.cancel();
            n.control.finish(Phase::Cancelled);
            if waiting || n.loc.filter.is_some() || n.observed {
                self.record(
                    &n.control,
                    status(n.label_id(), "phase.stopped"),
                    &[n.object()],
                );
            }
            if recover {
                self.recover_startup(&n);
            }
        }
    }
    pub(super) fn cancel_job(&mut self) {
        if self.job.as_ref().is_some_and(|j| j.thread.is_none()) {
            // The previous worker has already joined when it asks for a
            // password. There will be no further message on its receiver.
            let j = self.job.take().unwrap();
            j.control.cancel();
            j.control.finish(Phase::Cancelled);
            self.record(
                &j.control,
                status(j.op.label_id(), "phase.stopped"),
                &[j.op.object()],
            );
            self.dialogs
                .retain(|d| !matches!(d.sheet, Sheet::Password { job: true }));
            self.invalidate_input();
            if self.pending_exit {
                self.exit_after_work();
            }
        } else if let Some(j) = &self.job {
            j.control.cancel()
        }
    }
    pub fn navigate(&mut self, loc: Location, travel: Travel, locate: Option<String>) {
        self.load(loc, travel, locate, None, false);
    }
    pub(super) fn load(
        &mut self,
        loc: Location,
        travel: Travel,
        locate: Option<String>,
        secret: Option<Secret>,
        fresh: bool,
    ) {
        let origin = if secret.is_some() {
            self.nav
                .as_ref()
                .map(|n| n.origin.clone())
                .unwrap_or_default()
        } else {
            OpenFrom::Direct
        };
        self.load_from(loc, travel, locate, secret, fresh, origin)
    }
    pub(super) fn load_from(
        &mut self,
        loc: Location,
        travel: Travel,
        locate: Option<String>,
        secret: Option<Secret>,
        fresh: bool,
        origin: OpenFrom,
    ) {
        self.stop_preflight();
        let retry = secret.is_some();
        let reuse = if retry {
            self.nav.take().map(|n| n.control)
        } else {
            None
        };
        self.stop_navigation(false);
        self.invalidate_input();
        let (tx, rx) = mpsc::channel();
        let control = reuse.unwrap_or_default();
        if retry {
            control.resume()
        }
        let cat = (!fresh && self.browser.place().source == loc.place.source)
            .then(|| self.browser.view.catalog.clone());
        let binding = if travel == Travel::Visit
            && !fresh
            && self.browser.archive().is_none()
            && self
                .browser
                .row()
                .is_some_and(|r| self.browser.place().source.join(&r.id) == loc.place.source)
        {
            self.browser.snapshot(true)
        } else {
            None
        };
        let sort = self.browser.sort_for(&loc.place, self.prefs.sort);
        // Only a refresh of an established disk directory may repair a
        // missing location. Never reinterpret a typed path or a failed
        // archive open as permission to operate in its parent.
        let repair_disk = travel == Travel::Refresh
            && self.browser.archive().is_none()
            && !loc.place.source.as_os_str().is_empty()
            && *self.browser.place() == loc.place;
        let plan = self.browser.encoding_plan(&loc.place);
        self.message = self.language().text("nav.read").into();
        self.nav = Some(Navigation {
            origin: origin.clone(),
            control: control.clone(),
            loc: loc.clone(),
            travel,
            locate,
            rx,
            observed: retry,
            restore_top: None,
            last_draw: Instant::now(),
        });
        let ready = self.navigation_ready.clone();
        let previous = cat.as_ref().map(|_| self.browser.view.clone());
        self.readers
            .latest(ReadKind::List(loc.place.source.clone()), move || {
                if control.check().is_err() {
                    return;
                }
                let result = (|| {
                    if let Some(source) = binding {
                        source.verify(&control)?;
                    }
                    let mut loc = loc;
                    match &origin {
                        OpenFrom::Incoming(input) => input.verify(&control)?,
                        OpenFrom::Recent { home } => {
                            // last is optional and never authorizes opening a file.
                            if !loc.place.source.is_dir() {
                                loc = Place::disk(home).into();
                            }
                            control.check()?;
                        }
                        OpenFrom::Direct => {}
                    }
                    if repair_disk {
                        while let Err(error) = std::fs::metadata(&loc.place.source) {
                            control.check()?;
                            if error.kind() != std::io::ErrorKind::NotFound {
                                return Err(Error::io(error, &loc.place.source));
                            }
                            let Some(parent) = loc.place.source.parent() else {
                                return Err(Error::io(error, &loc.place.source));
                            };
                            loc = Place::disk(parent).into();
                        }
                    }
                    let cat = Catalog::navigate_encoded(
                        &loc.place,
                        cat,
                        secret.as_ref().map(|p| p.as_str()),
                        &plan,
                        &control,
                    )?;
                    if let OpenFrom::Incoming(input) = &origin {
                        input.verify(&control)?;
                    }
                    let mut destination = loc;
                    if matches!(travel, Travel::Refresh | Travel::Back | Travel::Forward) {
                        cat.restore_location(&mut destination)
                    }
                    View::read_reusing(cat, destination, sort, &control, previous.as_ref())
                })();
                if tx.send(result).is_ok()
                    && let Some(wake) = ready
                {
                    wake();
                }
            });
    }
    pub(super) fn enqueue(&mut self, op: Operation, pass: Option<Secret>) {
        let sheet = self.pop().unwrap();
        let mut binding = sheet.binding.clone();
        if matches!(&op, Operation::Create(_, _, opts) if opts.format == Format::Rar) {
            binding.engine = self.rar_identity.clone();
        }
        if matches!(sheet.sheet, Sheet::Batch { .. }) {
            self.stop_batch();
        }
        self.start_bound(
            Operation::Enqueue(Box::new(op)),
            Control::default(),
            pass,
            binding,
        );
        self.job.as_mut().unwrap().retry_form = Some(sheet);
    }
    pub(super) fn run(&mut self, op: Operation) {
        let source = match op {
            Operation::Read(_, _) => self.browser.snapshot(false),
            _ => None,
        };
        self.start_bound(
            op,
            Control::default(),
            None,
            Binding {
                external: None,
                source,
                engine: None,
            },
        );
    }
    pub(super) fn start(
        &mut self,
        op: impl Into<Arc<Operation>>,
        control: Control,
        password: Option<Secret>,
    ) {
        self.start_bound(op, control, password, Binding::default())
    }
    pub(super) fn start_bound(
        &mut self,
        op: impl Into<Arc<Operation>>,
        control: Control,
        password: Option<Secret>,
        binding: Binding,
    ) {
        // Share immutable requests with the worker and any password retry.
        // A large explicit selection and its secret must not be duplicated here.
        let op = op.into();
        let (tx, rx) = mpsc::channel();
        let work = op.clone();
        let terminal = self.terminal;
        let c = control.clone();
        let check = binding.clone();
        let thread = std::thread::spawn(move || {
            let result = check.verify(&c).and_then(|_| {
                #[cfg(any(windows, target_os = "linux"))]
                let _activity = queue::foreground(&c)?;
                work.run(password.as_ref().map(|p| p.as_str()), &c, terminal, &check)
            });
            let _ = tx.send(result);
        });
        self.job = Some(Job {
            last_frame: None,
            origin: (self.tab_id(), self.browser.generation),
            binding,
            control,
            op,
            retry_form: None,
            rx,
            thread: Some(thread),
        });
        self.progress_dialog();
    }
    pub(super) fn progress_dialog(&mut self) {
        let mut d = Dialog::named(
            Sheet::Progress,
            "task.progress",
            &[Button::Pause, Button::Details, Button::Hide, Button::Cancel],
        );
        d.focus_button(Button::Hide);
        self.push(d);
    }
    pub(super) fn password_dialog(&mut self, err: Error, job: bool) {
        let mut d = Dialog::named(
            Sheet::Password { job },
            if err.code == Code::WrongPassword {
                "task.retry"
            } else {
                "task.input"
            },
            &[Button::Ok, Button::Close],
        );
        d.message(Message::error(err));
        d.fields = vec![
            Field::password("pass", "form.password"),
            Field::check("show", "form.temp", false),
        ];
        self.push(d)
    }
    pub(super) fn retry(&mut self, pass: Secret, job: bool) {
        if job {
            if let Some(j) = self.job.take() {
                j.control.resume();
                self.start_bound(j.op, j.control, Some(pass), j.binding);
            }
        } else if let Some(n) = self.nav.as_ref() {
            let reload = n.loc.place.chain.is_empty() || n.travel == Travel::Refresh;
            self.load(
                n.loc.clone(),
                n.travel,
                n.locate.clone(),
                Some(pass),
                reload,
            );
        }
    }
    fn finish_job(&mut self, res: Result<Outcome>) {
        let mut j = self.job.take().unwrap();
        if let Some(t) = j.thread.take() {
            let _ = t.join();
        }
        self.dialogs.retain(|d| {
            !matches!(
                d.sheet,
                Sheet::Progress | Sheet::Details | Sheet::Conflict | Sheet::Exit
            )
        });
        self.invalidate_input();
        // A cancelled preflight must never re-open a confirmation form, even
        // when the worker had already sent its answer before we polled it.
        let here = j.origin == (self.tab_id(), self.browser.generation)
            && self.nav.is_none()
            && match &*j.op {
                Operation::View(work) => work.owner == self.dialogs.last().map(|d| d.token),
                _ => true,
            };
        let res = j.final_result(res);
        if !here && j.op.page_read() && !self.pending_exit {
            j.control.finish(Phase::Cancelled);
            self.record(
                &j.control,
                status(j.op.label_id(), "phase.stopped"),
                &[j.op.object(), Message::text("error.context")],
            );
            self.dirty = true;
            return;
        }
        let phase = result_phase(&res);
        // Cancellation between two per-file commits can leave real output.
        // Let the user see and copy the inventory before destroying the view.
        let review = self.pending_exit
            && match &res {
                Err(e) => e.partial.as_deref().is_some_and(Report::has_output),
                Ok(Outcome::Written(r)) => r.is_partial() && r.has_output(),
                Ok(Outcome::Batch(batch)) => phase != Phase::Completed && batch.report.has_output(),
                _ => false,
            };
        if self.pending_exit && !review {
            j.control.finish(phase);
            self.exit_after_work();
            return;
        }
        if review {
            self.end_waits();
        }
        let mut delivery = None;
        let mut lines = vec![j.op.object()];
        match res {
            Ok(Outcome::Management(event)) => {
                j.control.finish(phase);
                self.record(
                    &j.control,
                    status(j.op.label_id(), phase.label_id()),
                    &lines,
                );
                self.management_event(*event);
                return;
            }
            Ok(Outcome::Transfer(event)) => {
                j.control.finish(phase);
                self.record(
                    &j.control,
                    status(j.op.label_id(), phase.label_id()),
                    &lines,
                );
                self.transfer_event(*event);
                return;
            }
            Ok(Outcome::Document(event)) => {
                j.control.finish(phase);
                self.record(
                    &j.control,
                    status(j.op.label_id(), phase.label_id()),
                    &lines,
                );
                self.document_event(*event);
                return;
            }
            #[cfg(any(windows, target_os = "linux"))]
            Ok(Outcome::Submitted(value)) => {
                j.control.finish(phase);
                if let Some((control, _)) = j.retry_form.take().and_then(|d| d.continuation) {
                    control.finish(Phase::Completed);
                }
                self.show_submitted(&value);
                return;
            }
            Ok(Outcome::Plan(mut d)) => {
                j.control.waiting_form();
                if d.continuation.is_none() {
                    d.continuation = Some((j.control, None));
                }
                self.push(*d);
                return;
            }
            Ok(Outcome::Viewed(v)) => {
                j.control.finish(phase);
                self.record(&j.control, status("cmd.Preview", "phase.done"), &lines);
                self.install_view(*v);
                return;
            }
            Ok(Outcome::Archive(a, cmd, special, pass)) => {
                self.archive_form(a, cmd, special);
                if cmd == Cmd::Extract
                    && let Some(d) = self.dialogs.last_mut()
                {
                    j.control.waiting_form();
                    d.continuation = Some((j.control, pass));
                } else {
                    j.control.finish(phase);
                    self.record(&j.control, status("cmd.Info", "phase.done"), &lines);
                }
                return;
            }
            Ok(Outcome::Summary(_, v)) => lines = v,
            Ok(Outcome::Batch(batch)) => {
                lines.extend(report_lines(&batch.report, batch.issues));
            }
            Ok(Outcome::Written(r)) => {
                delivery = match j.op.as_ref() {
                    Operation::Extract(_, req, _) if r.has_output() => Some(req.dest.clone()),
                    Operation::Packing(action) => match action.as_ref() {
                        packing::Action::Extract(_, _, _, plan) => Some(plan.target().to_owned()),
                        _ => None,
                    },
                    _ => None,
                };
                self.accept_publications(&r);
                if let Operation::Management(action) = j.op.as_ref() {
                    self.management_written(action, !r.is_partial());
                }
                if here
                    && let Operation::Salvage(_, path) | Operation::ExportFiles(_, path) =
                        j.op.as_ref()
                    && r.has_output()
                {
                    self.load(Place::disk(path).into(), Travel::Visit, None, None, true);
                }
                if here
                    && (matches!(j.op.as_ref(), Operation::Create(..) | Operation::Repair(..))
                        || matches!(j.op.as_ref(),Operation::Packing(a) if a.created()))
                    && let Some(path) = r.completed.first()
                {
                    let path = PathBuf::from(path);
                    if let Some(dir) = path.parent() {
                        self.browser.clear_marks();
                        self.load(
                            Place::disk(dir).into(),
                            Travel::Visit,
                            path.file_name().map(|s| s.to_string_lossy().into_owned()),
                            None,
                            true,
                        );
                    }
                }
                if here
                    && let Operation::Delete(archive, _) = j.op.as_ref()
                    && self.browser.place().source == archive.path
                {
                    self.browser.clear_marks();
                    self.load(
                        self.browser.view.location.clone(),
                        Travel::Refresh,
                        None,
                        None,
                        true,
                    )
                }
                lines.extend(report_lines(&r, Vec::new()));
            }
            Err(e)
                if matches!(e.code, Code::WrongPassword | Code::PasswordRequired)
                    && j.control.snapshot().phase != Phase::Cancelling =>
            {
                j.control.waiting_password();
                self.job = Some(j);
                self.password_dialog(e, true);
                return;
            }
            Err(mut e) => {
                if let Some(partial) = &e.partial {
                    self.accept_publications(partial);
                }
                if let Operation::Management(action) = j.op.as_ref()
                    && action.committing()
                    && e.partial.is_some()
                {
                    self.management_written(action, false);
                }
                if matches!(
                    j.op.as_ref(),
                    Operation::Repair(..)
                        | Operation::Salvage(..)
                        | Operation::Enqueue(_)
                        | Operation::ExportFiles(..)
                ) && e.code != Code::Cancelled
                    && e.exit_code() != 4
                    && let Some(mut form) = j.retry_form.take()
                {
                    j.control.finish(phase);
                    form.set_problem(self.language(), Message::error(e.clone()));
                    if let Sheet::Repair(source) = &form.sheet
                        && !source
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("rev"))
                        && matches!(
                            e.code,
                            Code::Corrupt | Code::Unsupported | Code::MissingVolume
                        )
                        && !form.buttons.contains(&Button::Rescue)
                    {
                        form.buttons.insert(1, Button::Rescue);
                    }
                    if e.code == Code::Changed {
                        self.reset_rar();
                    }
                    self.record(
                        &j.control,
                        status(j.op.label_id(), phase.label_id()),
                        &[Message::error(e)],
                    );
                    let batch = matches!(form.sheet, Sheet::Batch { .. });
                    self.push(form);
                    if batch {
                        self.refresh_batch();
                    }
                    return;
                }
                if e.code == Code::Conflict
                    && e.exit_code() == 3
                    && let Some(mut d) = j.retry_form.take()
                {
                    j.control.finish(Phase::Failed);
                    lines.push(Message::error(e));
                    self.record(
                        &j.control,
                        status("cmd.Add", "task.target_conflict"),
                        &lines,
                    );
                    self.message = self.language().format(
                        "display.status",
                        &[
                            ("action", Cmd::Add.localized(self.language())),
                            ("phase", self.language().text("task.target_conflict")),
                        ],
                    );
                    d.set_problem(self.language(), Message::text("form.filename_taken"));
                    d.invalid_field = Some("name");
                    d.focus = 0;
                    if let Some(ed) = d.edit() {
                        ed.select();
                    }
                    self.push(d);
                    return;
                }
                if let Some(path) = e.path.take() {
                    lines.insert(0, Message::raw(path.clone()));
                    if e.code == Code::MissingVolume
                        && let Some(part) = Path::new(&path).file_name()
                    {
                        lines.insert(0, Message::pair("task.parts", part.to_string_lossy()));
                    }
                }
                let pending = std::mem::take(&mut e.unprocessed);
                let partial = e.partial.take();
                lines.insert(0, Message::error(e));
                let mut issues = Vec::new();
                if !pending.is_empty() {
                    issues.push(Message::pair("task.unprocessed", pending.len()));
                    issues.extend(
                        pending
                            .into_vec()
                            .into_iter()
                            .map(|path| Message::raw(format!("…  {path}"))),
                    );
                }
                if partial.is_some() || !issues.is_empty() {
                    let mut report = report_lines(&partial.unwrap_or_default(), Vec::new());
                    report.splice(1..1, issues);
                    lines.extend(report);
                }
            }
        }
        j.control.finish(phase);
        let title = status(j.op.label_id(), phase.label_id());
        self.message = title.render(self.language());
        self.record(&j.control, title.clone(), &lines);
        // A cancelled native copy or drag has no delivered data to review.
        // Return control to the list, keeping the cancellation in F8.
        if phase == Phase::Cancelled && matches!(&*j.op, Operation::Transfer(_)) {
            self.dirty = true;
            return;
        }
        let mut d = if review {
            let mut d = Dialog::new(
                Sheet::ReviewExit,
                "",
                &[Button::Close, Button::Copy, Button::Quit],
            );
            d.title(Message::new(
                "task.failed_title",
                [("title", Argument::Series(vec![title], ""))],
            ));
            d.message(Message::text("task.partial_output"));
            d
        } else {
            let buttons: &[Button] = if phase == Phase::Completed {
                &[Button::Ok]
            } else {
                &[Button::Ok, Button::Copy]
            };
            let mut d = Dialog::new(Sheet::Message, "", buttons);
            if delivery.is_some() {
                d.buttons.push(Button::OpenFolder);
                d.delivery = delivery;
            }
            d.title(title);
            d
        };
        for line in lines {
            d.message(line);
        }
        self.push(d);
    }
    pub fn poll(&mut self) -> bool {
        self.poll_saves();
        self.poll_sidebar();
        self.poll_edits();
        if let Some(d) = self.dialogs.last_mut()
            && let Some((row, rx)) = &d.backend_lookup
            && let Ok((found, path)) = rx.try_recv()
        {
            let msg = Message::new(
                "help.engine",
                [
                    (
                        "status",
                        Argument::Text(if found { "help.found" } else { "help.missing" }),
                    ),
                    ("path", Argument::Raw(path.display().to_string())),
                ],
            );
            d.set_message(*row, msg);
            d.backend_lookup = None;
            self.dirty = true;
        }
        self.poll_rar();
        #[cfg(feature = "integration")]
        self.poll_integration();
        self.poll_preflight();
        if let Some(d) = self.dialogs.last_mut()
            && let Some(pending) = &d.suggestion
        {
            match pending.1.try_recv() {
                Err(mpsc::TryRecvError::Empty) => (),
                result => {
                    d.suggestion = None;
                    d.recovery_hint(
                        result.unwrap_or_else(|_| {
                            Err(Error::msg(Code::Internal, "task.worker_error"))
                        }),
                    );
                    self.invalidate_input();
                }
            }
        }
        self.readers.poll();
        // Exit owns the top layer. In-flight callbacks wait until the user
        // chooses to return or cancel instead of obscuring that decision.
        if self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Exit))
        {
            return std::mem::take(&mut self.dirty) || self.busy();
        }
        self.poll_picker();
        self.poll_destinations();
        self.poll_mapping();
        self.poll_space();
        self.poll_smart_target();
        self.poll_rename();
        self.poll_pack_preview();
        self.poll_batch();
        self.poll_queue();
        #[cfg(feature = "integration")]
        self.poll_shell();
        let receive_error = || Error::msg(Code::Internal, "task.worker_error");
        if let Some(n) = &mut self.nav
            && n.control.snapshot().phase != Phase::Password
        {
            if n.last_draw.elapsed() >= std::time::Duration::from_millis(90) {
                self.dirty = true;
                n.last_draw = Instant::now();
            }
            let result = match n.rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(receive_error())),
            };
            if let Some(result) = result {
                let n = self.nav.take().unwrap();
                // A fast listing can finish before the 90 ms progress tick.
                // Repaint behind a modal without clearing its pointer capture.
                self.dirty = true;
                let details = self.close_reader(n.control.snapshot().id);
                // A completed background refresh can replace list rows, but the
                // topmost sheet owns an independent press/release and edit state.
                if self.dialogs.is_empty() {
                    self.invalidate_input()
                }
                match result {
                    Ok(view) => {
                        n.control.finish(Phase::Completed);
                        let title = status(n.label_id(), "phase.done");
                        let object = if matches!(n.origin, OpenFrom::Recent { .. }) {
                            Message::raw(view.location.place.address(false))
                        } else {
                            n.object()
                        };
                        let summary = [
                            object,
                            Message::new(
                                "display.list",
                                [
                                    ("folders", Argument::Count("folders", view.dirs)),
                                    ("files", Argument::Count("files", view.files)),
                                ],
                            ),
                        ];
                        if n.loc.filter.is_some() || n.observed {
                            self.record(&n.control, title.clone(), &summary);
                        }
                        let fallback = view.location.place.base != n.loc.place.base
                            || n.travel == Travel::Refresh
                                && view.location.place.source != n.loc.place.source;
                        self.prefs.sort = view.sort;
                        self.browser.install(view, n.travel, n.locate);
                        if let Some(top) = n.restore_top {
                            self.browser.pos.top = top.min(self.browser.count());
                        }
                        if self.browser.archive().is_none()
                            && self
                                .browser
                                .view
                                .catalog
                                .rows
                                .iter()
                                .any(|r| matches!(r.archive, Some(Format::Rar | Format::Rar5)))
                        {
                            self.request_rar();
                        }
                        self.browser.ensure_visible(self.page);
                        self.address.set(self.browser.address());
                        self.focus = Focus::List;
                        if n.travel != Travel::Refresh {
                            self.horizontal = 0;
                        }
                        self.message = if fallback {
                            self.language().text("nav.missing").into()
                        } else {
                            String::new()
                        };
                        if let Some(why) = self.browser.view.catalog.unsafe_reason.as_ref().or(self
                            .browser
                            .view
                            .catalog
                            .staging_notice
                            .as_ref())
                        {
                            self.message = self.language().diagnostic(why);
                        } else if let Some(a) = self.browser.archive().filter(|a| a.warnings != 0) {
                            self.message = self.language().format(
                                "archive.delete_warning",
                                &[("code", &format!("{:X}", a.warnings))],
                            );
                        }
                        if self.browser.archive().is_none() {
                            // JSON 设置不能表示 Unix 原始字节，保留上次可恢复目录。
                            let dir = self.current_dir();
                            if dir.to_str().is_some() {
                                self.last_open = Some(dir);
                            }
                        }
                        if self
                            .dialogs
                            .last()
                            .is_some_and(|v| matches!(v.sheet, Sheet::Open))
                        {
                            self.pop();
                        }
                        if details {
                            let mut dialog = Dialog::new(Sheet::Message, "", &[Button::Ok]);
                            dialog.title(title);
                            for line in summary {
                                dialog.message(line);
                            }
                            self.push(dialog);
                        }
                    }
                    Err(e) if matches!(e.code, Code::PasswordRequired | Code::WrongPassword) => {
                        n.control.waiting_password();
                        self.nav = Some(n);
                        self.password_dialog(e, false)
                    }
                    Err(e) => {
                        n.control.finish(Phase::Failed);
                        if n.observed || n.loc.filter.is_some() {
                            self.record(
                                &n.control,
                                status(n.label_id(), "phase.error"),
                                &[n.object(), Message::error(e.clone())],
                            );
                        }
                        self.recover_startup(&n);
                        self.fail(e)
                    }
                }
            }
        }
        if let Some(j) = &self.job {
            let p = j.control.snapshot();
            if let Some(c) = p.collision
                && !self
                    .dialogs
                    .iter()
                    .any(|d| matches!(d.sheet, Sheet::Conflict))
            {
                let buttons = if c.type_mismatch {
                    vec![Button::Close, Button::Skip, Button::Rename]
                } else {
                    vec![
                        Button::Close,
                        Button::Skip,
                        Button::Rename,
                        Button::Overwrite,
                        Button::Newer,
                    ]
                };
                let mut d = Dialog::named(Sheet::Conflict, "form.collision", &buttons);
                d.allow_manual_name(&c.path);
                d.message(Message::new(
                    "task.existing",
                    [("path", Argument::Raw(c.path))],
                ));
                d.message(Message::new(
                    "task.file_info",
                    [("description", Argument::Collision(c.existing))],
                ));
                d.message(Message::new(
                    "task.incoming",
                    [("path", Argument::Raw(c.source))],
                ));
                d.message(Message::new(
                    "task.file_info",
                    [("description", Argument::Collision(c.incoming))],
                ));
                d.message(Message::text(if c.type_mismatch {
                    "form.replace_type"
                } else {
                    "form.replace_warning"
                }));
                d.fields.push(Field::check("all", "form.applyall", false));
                d.focus_button(Button::Close);
                self.push(d);
            } else if p.phase != Phase::Password {
                match j.rx.try_recv() {
                    Ok(v) => self.finish_job(v),
                    Err(mpsc::TryRecvError::Disconnected) => self.finish_job(Err(receive_error())),
                    _ => (),
                }
            }
            // Receive every result immediately. Only coalesce unchanged-phase redraws.
            if let Some(j) = &mut self.job {
                if j.last_frame.is_none_or(|(phase, last)| {
                    phase != p.phase || last.elapsed().as_millis() >= 80
                }) {
                    j.last_frame = Some((p.phase, Instant::now()));
                    self.dirty = true;
                }
            } else {
                self.dirty = true;
            }
        }
        if let Some(d) = self.dialogs.last_mut()
            && d.reveal_until.is_some_and(|t| Instant::now() >= t)
        {
            self.conceal();
        }
        self.poll_selection_stats();
        std::mem::take(&mut self.dirty)
    }
    pub(super) fn progress_details(&self) -> Vec<String> {
        let mut v = self.progress_lines();
        if let Some(j) = &self.job {
            v.extend(j.op.details(self.language()));
        }
        v
    }
    pub fn progress_lines(&self) -> Vec<String> {
        let lang = self.language();
        let (p, label, object) = if let Some(j) = &self.job {
            (
                j.control.snapshot(),
                j.op.label_id(),
                j.op.object().render(lang),
            )
        } else if let Some(n) = &self.nav {
            (n.control.snapshot(), n.label_id(), n.object().render(lang))
        } else {
            return vec![];
        };
        let time = p.elapsed.as_secs_f64();
        let pause_reason = match p.phase {
            Phase::Cancelling => Some("task.stopping"),
            Phase::Commit => Some("queue.pause_blocked"),
            _ => p.pause_reason(),
        };
        let rate = p
            .rate
            .map(|r| format!("{}/s", size(r)))
            .unwrap_or_else(|| lang.text("task.rate").into());
        let eta = p
            .remaining
            .map(|d| {
                lang.format(
                    "task.estimated",
                    &[("seconds", &d.as_secs().max(1).to_string())],
                )
            })
            .unwrap_or_else(|| "–".into());
        let bar = if let Some(n) = p.total.filter(|n| *n > 0 && p.done <= *n) {
            let f = p.done as f64 / n as f64;
            let fill = (f * 24.) as usize;
            format!(
                "[{}{}]  {:.1}%",
                "█".repeat(fill),
                "·".repeat(24 - fill),
                f * 100.
            )
        } else {
            format!(
                "{}  {}",
                lang.text("task.busy"),
                "·".repeat(1 + (time * 4.) as usize % 8)
            )
        };
        let mut lines = vec![
            format!(
                "#{}  {} · {}  {}",
                p.id,
                lang.text(label),
                p.localized_stage(lang),
                lang.text(p.phase.label_id())
            ),
            p.item,
            bar,
            lang.format(
                "task.info",
                &[
                    ("count", &p.items.to_string()),
                    ("bytes", &size(p.bytes)),
                    ("rate", &rate),
                    ("time", &format!("{time:.1}")),
                    ("eta", &eta),
                ],
            ),
        ];
        if let Some(reason) = pause_reason {
            lines.push(lang.text(reason).into());
        }
        lines.push(object);
        if let Some(done) = p.item_bytes {
            let progress = match p.item_total.filter(|total| *total >= done && *total > 0) {
                Some(total) => lang.format(
                    "queue.item_progress",
                    &[("done", &size(done)), ("total", &size(total))],
                ),
                None => lang.format("queue.item_unknown_total", &[("done", &size(done))]),
            };
            lines.push(lang.format("queue.item", &[("progress", &progress)]));
        }
        if let Some(ratio) = p.compression_ratio {
            lines.push(lang.format("queue.ratio", &[("ratio", &format!("{ratio:.1}%"))]));
        }
        lines
    }
}
