//! Additional review steps on the existing cancellable file worker.
//! The sheet retains the exact plan that produced its list of affected paths.
use crate::*;
use std::sync::Mutex;

pub struct Form {
    kind: Kind,
    preview: Option<TargetRead>,
}

struct TargetRead {
    input: String,
    since: Instant,
    control: Control,
    reply: Option<mpsc::Receiver<Result<Dialog>>>,
    failed: bool,
}
impl Drop for TargetRead {
    fn drop(&mut self) {
        self.control.cancel();
    }
}
enum Kind {
    Remove(Box<CreationWithRemoval>),
    Smart(
        Arc<Archive>,
        ExtractRequest,
        Option<MemberPolicy>,
        Arc<SmartPlan>,
    ),
}
pub(super) enum Action {
    Inspect(Arc<Operation>, bool),
    Publish(Mutex<Option<Box<CreationWithRemoval>>>, PathBuf),
    Adjust(
        Arc<Archive>,
        ExtractRequest,
        Option<MemberPolicy>,
        Arc<SmartPlan>,
        PathBuf,
        bool,
    ),
    Extract(
        Arc<Archive>,
        ExtractRequest,
        Option<MemberPolicy>,
        Arc<SmartPlan>,
    ),
}
pub(super) enum Event {
    Written(Box<Report>),
    Review(Box<Dialog>),
}
impl Action {
    pub fn read_only(&self) -> bool {
        matches!(self, Self::Inspect(..) | Self::Adjust(..))
    }
    pub fn created(&self) -> bool {
        matches!(self, Self::Publish(..))
    }
    pub fn label(&self) -> &'static str {
        if self.created()
            || matches!(self,Self::Inspect(op,_) if matches!(op.as_ref(),Operation::Create(..)))
        {
            "cmd.Add"
        } else {
            "cmd.Extract"
        }
    }
    pub fn object(&self) -> String {
        match self {
            Self::Inspect(op, _) => match op.as_ref() {
                Operation::Create(p, ..) => p.display().to_string(),
                Operation::Extract(a, ..) => a.logical_name(),
                _ => String::new(),
            },
            Self::Publish(_, path) => path.display().to_string(),
            Self::Adjust(a, ..) => a.logical_name(),
            Self::Extract(a, _, _, plan) => {
                format!("{} → {}", a.logical_name(), plan.target().display())
            }
        }
    }

    pub fn run(&self, c: &Control, pass: Option<&str>, binding: &Binding) -> Result<Event> {
        let invalid = || Error::option("task.stale");
        let mut dialog = match self {
            Self::Inspect(op, background) => match op.as_ref() {
                Operation::Create(output, sources, opts) => {
                    if binding
                        .external
                        .as_ref()
                        .is_some_and(|i| i.grouped() || i.paths() != sources)
                    {
                        return Err(Error::option("create.delete_group"));
                    }
                    let prepared = CreationWithRemoval::plan(output, sources, opts, c)?;
                    binding.verify(c)?;
                    let mut lines = vec![prepared.output().display().to_string()];
                    for item in prepared.items() {
                        c.check()?;
                        lines.push(format!("− {}  {}", item.source.display(), size(item.size)));
                    }
                    let mut d = Dialog::named(
                        Sheet::Packing(Box::new(Form {
                            kind: Kind::Remove(Box::new(prepared)),
                            preview: None,
                        })),
                        "form.delete_sources",
                        &[Button::Close, Button::Confirm],
                    );
                    d.lines = lines;
                    d.message(Message::text("create.delete_warning"));
                    d.fields
                        .push(Field::check("allow_delete", "form.confirm_sources", false));
                    d
                }
                Operation::Extract(a, req, policy) => {
                    let mut plan = SmartPlan::new(a, req, *policy, &[], c)?;
                    let suggested = plan.suggest_sibling(c)?;
                    let mut d = smart_dialog(a, req, *policy, plan, *background, c)?;
                    if suggested {
                        d.message(Message::text("extract.suggested"));
                    }
                    d
                }
                _ => return Err(invalid()),
            },
            Self::Adjust(a, req, policy, plan, target, background) => {
                let mut next = (**plan).clone();
                next.set_target(target, c)?;
                smart_dialog(a, req, *policy, next, *background, c)?
            }
            Self::Extract(a, req, policy, plan) => {
                return Ok(Event::Written(Box::new(
                    plan.execute(a, req, *policy, pass, c)?,
                )));
            }
            Self::Publish(lock, _) => {
                let plan = lock
                    .lock()
                    .map_err(|_| invalid())?
                    .take()
                    .ok_or_else(invalid)?;
                let report = plan.commit(
                    true,
                    binding.engine.as_ref().map(rar::ProbeIdentity::path),
                    c,
                    |control| binding.verify(control),
                )?;
                return Ok(Event::Written(Box::new(report)));
            }
        };
        dialog.binding = binding.clone();
        dialog.continuation = Some((c.clone(), pass.map(|v| Secret::new(v.into()))));
        Ok(Event::Review(Box::new(dialog)))
    }
}

fn smart_dialog(
    a: &Arc<Archive>,
    req: &ExtractRequest,
    policy: Option<MemberPolicy>,
    plan: SmartPlan,
    background: bool,
    c: &Control,
) -> Result<Dialog> {
    let target = plan.target().display().to_string();
    let required = plan.temp_required().map(size).unwrap_or_else(|| "–".into());
    let available = size(plan.temp_available());
    let mut lines = Vec::new();
    let count = plan.mappings().len();
    for skipped in plan.skipped().iter().take(3) {
        lines.push(format!("− {skipped}"));
    }
    for m in plan.mappings() {
        if lines.len() >= 3 {
            break;
        }
        c.check()?;
        let source = &a.entries[m.index as usize].path;
        if source != &m.output {
            lines.push(format!("{source} → {}", m.output));
        }
    }
    let skipped = plan.skipped().len();
    let collisions = !plan.collisions().is_empty();
    let kind = Kind::Smart(a.clone(), req.clone(), policy, Arc::new(plan));
    let mut d = Dialog::named(
        Sheet::Packing(Box::new(Form {
            kind,
            preview: None,
        })),
        "form.smart",
        &[
            Button::Close,
            Button::Details,
            Button::Refresh,
            Button::Apply,
        ],
    );
    d.message(Message::new(
        "extract.smart_space",
        [
            ("need", Argument::Raw(required)),
            ("free", Argument::Raw(available)),
        ],
    ));
    if collisions {
        d.message(Message::text("extract.smart_occupied"));
    }
    d.message(Message::new(
        "extract.smart_count",
        [
            ("count", Argument::Raw(count.to_string())),
            ("skip", Argument::Raw(skipped.to_string())),
        ],
    ));
    d.lines.extend(lines);
    d.fields.push(Field::text("path", "form.dest", target));
    if cfg!(any(windows, target_os = "linux"))
        && a.chain.is_empty()
        && !a.header_encrypted
        && policy.is_none()
    {
        d.fields
            .push(Field::check("background", "form.bg", background));
    }
    Ok(d)
}

impl Dialog {
    pub(super) fn can_apply_smart(&self) -> bool {
        let Sheet::Packing(form) = &self.sheet else {
            return true;
        };
        let Kind::Smart(_, _, _, plan) = &form.kind else {
            return true;
        };
        form.preview.is_none()
            && plan.collisions().is_empty()
            && resolve_input(&self.directory, self.get("path")) == plan.target()
    }
}
impl Ui {
    // Each edit owns a fresh receiver. Closing the sheet or typing A → B → A
    // drops the previous receiver even when the path happens to match again.
    pub(super) fn poll_smart_target(&mut self) {
        let lang = self.language();
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if !matches!(d.sheet, Sheet::Packing(_)) {
            return;
        }
        let input = d.get("path");
        let Sheet::Packing(form) = &d.sheet else {
            return;
        };
        let Kind::Smart(_, _, _, plan) = &form.kind else {
            return;
        };
        if form.preview.is_none() && resolve_input(&d.directory, input) == plan.target() {
            return;
        }
        if form.preview.as_ref().is_none_or(|r| r.input != input) {
            let input = input.to_owned();
            let Sheet::Packing(form) = &mut d.sheet else {
                return;
            };
            form.preview = Some(TargetRead {
                input,
                since: Instant::now(),
                control: Control::default(),
                reply: None,
                failed: false,
            });
            d.lines.clear();
            d.messages.clear();
            d.clear_problem();
            d.message(Message::text("hint.check"));
            self.dirty = true;
            return;
        }
        let Sheet::Packing(form) = &mut d.sheet else {
            return;
        };
        let read = form.preview.as_mut().unwrap();
        if read.failed || read.since.elapsed().as_millis() < 220 {
            return;
        }
        let Some(rx) = &read.reply else {
            let Kind::Smart(a, req, policy, plan) = &form.kind else {
                return;
            };
            let (a, req, policy, plan) = (a.clone(), req.clone(), *policy, plan.clone());
            let target = resolve_input(&d.directory, &read.input);
            let empty = read.input.trim().is_empty();
            let control = read.control.clone();
            let (tx, rx) = mpsc::channel();
            read.reply = Some(rx);
            self.readers.latest(ReadKind::SmartTarget, move || {
                let result = (|| {
                    control.check()?;
                    if empty {
                        return Err(Error::option("batch.goal"));
                    }
                    let mut next = (*plan).clone();
                    next.set_target(target, &control)?;
                    smart_dialog(&a, &req, policy, next, false, &control)
                })();
                let _ = tx.send(result);
            });
            return;
        };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(Ok(next)) => {
                d.sheet = next.sheet;
                d.lines = next.lines;
                d.messages = next.messages;
                d.clear_problem();
            }
            other => {
                read.failed = true;
                let error = match other {
                    Ok(Err(e)) => e,
                    _ => Error::msg(Code::Internal, "task.worker_error"),
                };
                d.lines.clear();
                d.messages.clear();
                d.set_problem(lang, Message::error(error));
            }
        }
        self.dirty = true;
    }

    pub(super) fn inspect_packing(&mut self, op: Operation) -> Result<bool> {
        let mut d = self.pop().ok_or_else(|| Error::option("task.stale"))?;
        if let Operation::Create(_, _, opts) = &op
            && opts.format == Format::Rar
        {
            d.binding.engine = self.rar_identity.clone();
        }
        let (c, pass) = d.continuation.take().unwrap_or_default();
        c.resume();
        self.start_bound(
            Operation::Packing(Box::new(Action::Inspect(
                Arc::new(op),
                d.index("background") == 1,
            ))),
            c,
            pass,
            d.binding,
        );
        Ok(true)
    }

    pub(super) fn packing_button(&mut self, button: Button) -> Result<bool> {
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        let Sheet::Packing(form) = &d.sheet else {
            return Ok(false);
        };
        let adjusted = match (&form.kind, button) {
            (Kind::Remove(_), Button::Confirm) => {
                if d.index("allow_delete") != 1 {
                    return Err(Error::option("form.confirm_sources"));
                }
                None
            }
            (Kind::Smart(archive, _, _, plan), Button::Details) => {
                let mut details = Dialog::named(Sheet::Message, "button.details", &[Button::Close]);
                details.mapping_detail = Some((archive.clone(), plan.clone()));
                self.push(details);
                return Ok(true);
            }
            (Kind::Smart(_, _, _, plan), Button::Refresh | Button::Apply | Button::Ok) => {
                if d.get("path").trim().is_empty() {
                    return Err(Error::option("batch.goal"));
                }
                let target = normal(&resolve_input(&d.directory, d.get("path")))?;
                if button != Button::Refresh && (target != plan.target() || form.preview.is_some())
                {
                    return Err(Error::option("hint.check"));
                }
                if button == Button::Refresh {
                    Some(target)
                } else if !plan.collisions().is_empty() {
                    return Err(Error::option("extract.smart_occupied"));
                } else {
                    None
                }
            }
            _ => return Ok(false),
        };
        let background = d.index("background") == 1;
        let d = self.pop().unwrap();
        let Sheet::Packing(form) = d.sheet else {
            unreachable!()
        };
        let action = match form.kind {
            Kind::Remove(plan) => {
                let target = plan.output().to_owned();
                Action::Publish(Mutex::new(Some(plan)), target)
            }
            Kind::Smart(a, req, policy, plan) => match adjusted {
                Some(path) => Action::Adjust(a, req, policy, plan, path, background),
                None => Action::Extract(a, req, policy, plan),
            },
        };
        let (control, pass) = d.continuation.ok_or_else(|| Error::option("task.stale"))?;
        control.resume();
        let submit = background && matches!(&action, Action::Extract(..));
        let mut op = Operation::Packing(Box::new(action));
        if submit {
            op = Operation::Enqueue(Box::new(op));
        }
        self.start_bound(op, control, pass, d.binding);
        Ok(true)
    }
}
